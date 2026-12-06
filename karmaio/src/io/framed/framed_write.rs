//! Framed writer: an encoder feeding a buffer written in batches.

use std::{
    fmt,
    future::poll_fn,
    io,
    task::{Context, Poll, ready},
};

use bytes::{Buf, Bytes, BytesMut};

use crate::io::{AsyncWrite, framed::Encoder, op_slot::OpSlot, write::write_all_tracked};
use crate::stream::Sink;

/// Default buffered bytes at which `feed` writes before accepting more.
const DEFAULT_BACKPRESSURE_BOUNDARY: usize = 8 * 1024;

/// Which transport operation settled, so its result can update the writer's
/// bookkeeping.
#[derive(Debug)]
enum OpKind {
    /// A write, with the bytes it did not write if it failed.
    Write(Option<Bytes>),
    Flush,
    Close,
}

/// The transport, or the write, flush or close that owns it.
type WriteSlot<W> = OpSlot<W, (OpKind, io::Result<()>)>;

/// Components of a settled [`FramedWrite`].
#[derive(Debug)]
pub struct FramedWriteParts<W, E> {
    /// Underlying transport.
    pub io: W,
    /// The encoder.
    pub encoder: E,
    /// Encoded bytes not yet written.
    pub write_buf: BytesMut,
}

/// A [`Sink`] that encodes items into a buffer and writes it to a
/// completion-based transport.
///
/// [`Sink::feed`] only encodes, and the buffer is written once it reaches the backpressure boundary
/// (`feed` waits for that write) or when the writer is flushed. [`Sink::send`] feeds and
/// then flushes. A failed encode is truncated away, so it never reaches the wire.
///
/// Each write moves the encoded bytes into the operation as one owned buffer,
/// and later items are encoded into a fresh one, so a write in flight never
/// shares memory with the encoder. The operation is kept inside the writer:
/// dropping a `feed()`, `send()` or `flush()` future pauses the write instead
/// of losing it.
pub struct FramedWrite<W, E> {
    slot: WriteSlot<W>,
    encoder: E,
    /// The unwritten tail of a failed write, written before `buffer`.
    unwritten: Option<Bytes>,
    buffer: BytesMut,
    backpressure_boundary: usize,
    unflushed: bool,
    closed: bool,
}

impl<W, E> FramedWrite<W, E> {
    /// Creates a writer with an 8 KiB backpressure boundary.
    pub fn new(io: W, encoder: E) -> Self {
        Self {
            slot: OpSlot::new(io),
            encoder,
            unwritten: None,
            buffer: BytesMut::new(),
            backpressure_boundary: DEFAULT_BACKPRESSURE_BOUNDARY,
            unflushed: false,
            closed: false,
        }
    }

    /// Rebuilds a writer from parts, keeping their unwritten bytes.
    pub fn from_parts(parts: FramedWriteParts<W, E>) -> Self {
        let mut writer = Self::new(parts.io, parts.encoder);
        writer.buffer = parts.write_buf;
        writer
    }

    /// Returns the buffered bytes at which `feed` writes before
    /// accepting more.
    #[inline]
    pub fn backpressure_boundary(&self) -> usize {
        self.backpressure_boundary
    }

    /// Sets the buffered bytes at which `feed` writes before accepting
    /// more.
    #[inline]
    pub fn set_backpressure_boundary(&mut self, boundary: usize) {
        self.backpressure_boundary = boundary;
    }

    /// Returns the encoder.
    #[inline]
    pub fn encoder(&self) -> &E {
        &self.encoder
    }

    /// Returns the encoder mutably.
    #[inline]
    pub fn encoder_mut(&mut self) -> &mut E {
        &mut self.encoder
    }

    /// Returns the encoded bytes not yet handed to a write.
    ///
    /// Bytes left over from a failed write are kept apart and written first;
    /// they are not included here, but are included in
    /// [`FramedWriteParts::write_buf`].
    #[inline]
    pub fn write_buffer(&self) -> &BytesMut {
        &self.buffer
    }

    /// Returns the encoded bytes not yet handed to a write, mutably.
    #[inline]
    pub fn write_buffer_mut(&mut self) -> &mut BytesMut {
        &mut self.buffer
    }

    /// Returns `true` while a write, flush or close is in flight.
    #[inline]
    pub fn is_writing(&self) -> bool {
        self.slot.is_busy()
    }

    /// Returns the transport, or `None` while an operation is in flight.
    pub fn get_ref(&self) -> Option<&W> {
        self.slot.idle()
    }

    /// Returns the transport mutably, or `None` while an operation is in
    /// flight.
    pub fn get_mut(&mut self) -> Option<&mut W> {
        self.slot.idle_mut()
    }

    /// Decomposes the writer if no operation is in flight.
    ///
    /// # Errors
    ///
    /// Returns the writer unchanged while an operation is in flight; use
    /// [`into_parts`](Self::into_parts) to wait for it.
    // The error is the writer itself, handed back so nothing is lost; boxing
    // it would only add an allocation to the failure path.
    #[allow(clippy::result_large_err)]
    pub fn try_into_parts(self) -> Result<FramedWriteParts<W, E>, Self> {
        match self.slot.into_idle() {
            Ok(io) => Ok(FramedWriteParts {
                io,
                encoder: self.encoder,
                write_buf: match self.unwritten {
                    Some(unwritten) => {
                        let mut write_buf = BytesMut::from(unwritten);
                        write_buf.extend_from_slice(&self.buffer);
                        write_buf
                    }
                    None => self.buffer,
                },
            }),
            Err(slot) => Err(Self { slot, ..self }),
        }
    }

    /// Updates the flush and close bookkeeping for a settled operation and
    /// returns its result.
    fn record(&mut self, (kind, result): (OpKind, io::Result<()>)) -> io::Result<()> {
        match kind {
            OpKind::Write(unwritten) => self.unwritten = unwritten.filter(|bytes| !bytes.is_empty()),
            OpKind::Flush => self.unflushed &= result.is_err(),
            OpKind::Close => self.closed = result.is_ok(),
        }
        result
    }

    /// Waits for any in-flight operation to finish, then decomposes the
    /// writer.
    ///
    /// The second value is the settled operation's result, or `Ok(())` when
    /// none was in flight.
    pub async fn into_parts(mut self) -> (FramedWriteParts<W, E>, io::Result<()>) {
        let result = match self.slot.settle().await {
            Some(settled) => self.record(settled),
            None => Ok(()),
        };
        let parts = self.try_into_parts().ok().expect("writer settled before decomposing");
        (parts, result)
    }
}

impl<W: AsyncWrite + 'static, E> FramedWrite<W, E> {
    /// Drives the in-flight operation, if any, to completion.
    fn poll_settle(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match ready!(self.slot.poll_settle(cx)) {
            Some(settled) => Poll::Ready(self.record(settled)),
            None => Poll::Ready(Ok(())),
        }
    }

    /// Hands the bytes left by a failed write, or else the buffered bytes, to
    /// a write. Later items go into a new buffer.
    fn start_write(&mut self) {
        let bytes = self.unwritten.take().unwrap_or_else(|| self.buffer.split().freeze());
        self.unflushed = true;
        self.slot.start(|mut io| async move {
            let mut written = 0;
            let (result, mut bytes) = write_all_tracked(&mut io, bytes, &mut written).await.into_parts();
            let unwritten = result.is_err().then(|| {
                bytes.advance(written);
                bytes
            });
            (io, (OpKind::Write(unwritten), result))
        });
    }

    /// Returns the bytes waiting to be written.
    fn pending_len(&self) -> usize {
        self.unwritten.as_ref().map_or(0, Bytes::len) + self.buffer.len()
    }

    fn start_flush(&mut self) {
        self.slot.start(|mut io| async move {
            let result = io.flush().await;
            (io, (OpKind::Flush, result))
        });
    }

    fn start_close(&mut self) {
        self.slot.start(|mut io| async move {
            let result = io.shutdown().await;
            (io, (OpKind::Close, result))
        });
    }

    fn poll_capacity(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            ready!(self.poll_settle(cx))?;
            if self.pending_len() < self.backpressure_boundary {
                return Poll::Ready(Ok(()));
            }
            self.start_write();
        }
    }

    fn poll_write_out(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            ready!(self.poll_settle(cx))?;
            if self.pending_len() > 0 {
                self.start_write();
            } else if self.unflushed {
                self.start_flush();
            } else {
                return Poll::Ready(Ok(()));
            }
        }
    }

    fn poll_shutdown(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            ready!(self.poll_write_out(cx))?;
            if self.closed {
                return Poll::Ready(Ok(()));
            }
            self.start_close();
            ready!(self.poll_settle(cx))?;
        }
    }
}

impl<W, E, I> Sink<I> for FramedWrite<W, E>
where
    W: AsyncWrite + 'static,
    E: Encoder<I>,
{
    type Error = E::Error;

    /// Encodes `item`, then writes and flushes everything buffered.
    async fn send(&mut self, item: I) -> Result<(), Self::Error> {
        self.feed(item).await?;
        self.flush().await
    }

    /// Encodes `item` into the buffer. If the buffer is at the backpressure
    /// boundary, earlier output is written first.
    async fn feed(&mut self, item: I) -> Result<(), Self::Error> {
        poll_fn(|cx| self.poll_capacity(cx)).await?;
        let len = self.buffer.len();
        self.encoder
            .encode(item, &mut self.buffer)
            .inspect_err(|_| self.buffer.truncate(len))
    }

    async fn flush(&mut self) -> Result<(), Self::Error> {
        Ok(poll_fn(|cx| self.poll_write_out(cx)).await?)
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        Ok(poll_fn(|cx| self.poll_shutdown(cx)).await?)
    }
}

impl<W, E: fmt::Debug> fmt::Debug for FramedWrite<W, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FramedWrite")
            .field("encoder", &self.encoder)
            .field(
                "buffered",
                &(self.unwritten.as_ref().map_or(0, Bytes::len) + self.buffer.len()),
            )
            .field("writing", &self.is_writing())
            .finish_non_exhaustive()
    }
}
