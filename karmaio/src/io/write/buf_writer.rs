use std::{fmt, io, mem};

use crate::{
    buf::{BufResult, IoBuf, IoVectoredBuf},
    io::{AsyncWrite, buffer::Buffer, op_slot::OpSlot},
};

/// The default buffer capacity of a [`BufWriter`].
const DEFAULT_CAPACITY: usize = 8 * 1024;

/// What a buffer drain does once the buffered bytes are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drain {
    /// Nothing more: make room for new data.
    WriteOut,
    /// Flush the inner writer.
    Flush,
    /// Shut the inner writer down.
    Shutdown,
}

impl Drain {
    /// Returns `true` if a successful drain of kind `self` already did
    /// everything a drain of kind `other` would.
    fn covers(self, other: Self) -> bool {
        self == other || other == Self::WriteOut
    }
}

/// The writer and its buffer, owned together by a drain while one is in
/// flight.
struct Inner<W> {
    writer: W,
    buf: Buffer,
}

impl<W: AsyncWrite> Inner<W> {
    /// Writes the buffered bytes, advancing past each partial write so an
    /// error leaves only the unwritten bytes for a retry.
    async fn write_out(&mut self) -> io::Result<()> {
        while !self.buf.is_empty() {
            let pending = self.buf.readable().len();
            let buf = mem::take(&mut self.buf);
            let (result, lent) = self.writer.write(buf.lend_pending()).await.into_parts();
            self.buf = Buffer::from_pending(lent);
            match result? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                written if written > pending => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "writer reported more bytes than it was given",
                    ));
                }
                written => self.buf.consume(written),
            }
        }
        Ok(())
    }

    async fn drain(&mut self, kind: Drain) -> io::Result<()> {
        self.write_out().await?;
        match kind {
            Drain::WriteOut => Ok(()),
            Drain::Flush => self.writer.flush().await,
            Drain::Shutdown => self.writer.shutdown().await,
        }
    }
}

/// Buffers output before writing it to an [`AsyncWrite`] implementation.
///
/// `BufWriter` combines repeated small writes into larger, less frequent
/// writes. It offers little benefit for large writes or in-memory destinations.
///
/// Writing the buffer out, and the flush or shutdown that follows, is kept
/// inside the writer while it is in flight. Dropping a `write`, `flush` or
/// `shutdown` future part-way, as a `select!` or timeout does, leaves that
/// work for the next call; a failed write-out keeps the unwritten bytes for a
/// retry, so nothing is written twice. A write that bypasses the buffer (see
/// [`write`](AsyncWrite::write)) has the inner writer's own cancellation
/// behaviour instead.
///
/// The inner writer must be `'static` because the drain owns it. Wrap an
/// owned stream or an owned write half, not a borrow; use
/// [`into_split`](crate::io::IntoOwnedSplit) to buffer one direction of a
/// duplex stream.
///
/// Dropping a `BufWriter` discards buffered output. Call
/// [`AsyncWrite::flush`] first, or use [`into_parts`](Self::into_parts) to
/// take the unwritten bytes.
pub struct BufWriter<W> {
    slot: OpSlot<Inner<W>, (Drain, io::Result<()>)>,
}

impl<W> BufWriter<W> {
    /// Creates a new `BufWriter` with a default buffer capacity, currently
    /// 8 KiB.
    #[inline]
    pub fn new(writer: W) -> Self {
        Self::with_capacity(DEFAULT_CAPACITY, writer)
    }

    /// Creates a new `BufWriter` with at least the specified buffer capacity.
    ///
    /// # Panics
    ///
    /// Panics if `capacity` is zero.
    pub fn with_capacity(capacity: usize, writer: W) -> Self {
        assert!(capacity > 0, "buffer capacity must be nonzero");
        Self {
            slot: OpSlot::new(Inner {
                writer,
                buf: Buffer::with_capacity(capacity),
            }),
        }
    }

    /// Returns `true` while a write-out, flush or shutdown is in flight.
    #[inline]
    pub fn is_writing(&self) -> bool {
        self.slot.is_busy()
    }

    /// Returns the underlying writer, or `None` while an operation is in
    /// flight.
    ///
    /// Writing to it directly puts data ahead of any buffered bytes.
    #[inline]
    pub fn get_ref(&self) -> Option<&W> {
        self.slot.idle().map(|inner| &inner.writer)
    }

    /// Returns the underlying writer mutably, or `None` while an operation is
    /// in flight.
    ///
    /// Writing to it directly puts data ahead of any buffered bytes.
    #[inline]
    pub fn get_mut(&mut self) -> Option<&mut W> {
        self.slot.idle_mut().map(|inner| &mut inner.writer)
    }

    /// Returns the bytes buffered but not yet written. Empty while an
    /// operation is in flight.
    #[inline]
    pub fn buffer(&self) -> &[u8] {
        self.slot.idle().map_or(&[], |inner| inner.buf.readable())
    }

    /// Decomposes the writer into the underlying writer and its unwritten
    /// bytes, if no operation is in flight.
    ///
    /// # Errors
    ///
    /// Returns the writer unchanged while an operation is in flight; use
    /// [`into_parts`](Self::into_parts) to wait for it.
    pub fn try_into_parts(self) -> Result<(W, Vec<u8>), Self> {
        match self.slot.into_idle() {
            Ok(inner) => Ok((inner.writer, inner.buf.into_vec())),
            Err(slot) => Err(Self { slot }),
        }
    }

    /// Waits for any in-flight operation, then decomposes the writer into the
    /// underlying writer and the bytes it has not written.
    ///
    /// An error from the settled operation is discarded; the bytes it did not
    /// write are returned.
    pub async fn into_parts(mut self) -> (W, Vec<u8>) {
        let _ = self.slot.settle().await;
        self.try_into_parts().ok().expect("writer settled before decomposing")
    }

    fn inner_mut(&mut self) -> &mut Inner<W> {
        self.slot.idle_mut().expect("buffered writer settled")
    }
}

impl<W: AsyncWrite + 'static> BufWriter<W> {
    /// Settles any operation left in flight by a dropped call, returning its
    /// error. Returns the kind of a drain that succeeded.
    async fn settle(&mut self) -> io::Result<Option<Drain>> {
        match self.slot.settle().await {
            Some((kind, result)) => result.map(|()| Some(kind)),
            None => Ok(None),
        }
    }

    /// Runs a drain of `kind` to completion, unless a settled drain already
    /// covered it.
    async fn drain(&mut self, kind: Drain) -> io::Result<()> {
        if let Some(settled) = self.settle().await?
            && settled.covers(kind)
        {
            return Ok(());
        }
        self.slot.start(move |mut inner| async move {
            let result = inner.drain(kind).await;
            (inner, (kind, result))
        });
        self.settle().await.map(drop)
    }
}

impl<W: AsyncWrite + 'static> AsyncWrite for BufWriter<W> {
    /// Copies `buf` into the buffer, writing the buffer out first if `buf`
    /// does not fit.
    ///
    /// When the buffer is empty after that and `buf` is at least the buffer's
    /// capacity, `buf` is written straight to the inner writer instead. That
    /// write has the inner writer's cancellation behaviour.
    ///
    /// If an earlier write-out failed, its error is returned and `buf` is not
    /// accepted.
    async fn write<B: IoBuf>(&mut self, buf: B) -> BufResult<usize, B> {
        if let Err(error) = self.settle().await {
            return BufResult(Err(error), buf);
        }
        let len = buf.as_init().len();
        if len > self.inner_mut().buf.spare() {
            if let Err(error) = self.drain(Drain::WriteOut).await {
                return BufResult(Err(error), buf);
            }
            let inner = self.inner_mut();
            if len >= inner.buf.capacity() {
                return inner.writer.write(buf).await;
            }
        }
        self.inner_mut().buf.push(buf.as_init());
        BufResult(Ok(len), buf)
    }

    /// Copies every component into the buffer, writing the buffer out first
    /// if they do not all fit.
    ///
    /// When the buffer is empty after that and the components total at least
    /// the buffer's capacity, they are written straight to the inner writer.
    async fn write_vectored<V: IoVectoredBuf>(&mut self, bufs: V) -> BufResult<usize, V> {
        if let Err(error) = self.settle().await {
            return BufResult(Err(error), bufs);
        }
        let len = bufs.total_len();
        if len > self.inner_mut().buf.spare() {
            if let Err(error) = self.drain(Drain::WriteOut).await {
                return BufResult(Err(error), bufs);
            }
            let inner = self.inner_mut();
            if len >= inner.buf.capacity() {
                return inner.writer.write_vectored(bufs).await;
            }
        }
        let inner = self.inner_mut();
        for component in bufs.iter_slice() {
            inner.buf.push(component);
        }
        BufResult(Ok(len), bufs)
    }

    /// Writes out the buffer, then flushes the inner writer.
    ///
    /// Dropping this future part-way keeps the work for the next call.
    async fn flush(&mut self) -> io::Result<()> {
        self.drain(Drain::Flush).await
    }

    /// Writes out the buffer, then shuts the inner writer down.
    ///
    /// Dropping this future part-way keeps the work for the next call.
    async fn shutdown(&mut self) -> io::Result<()> {
        self.drain(Drain::Shutdown).await
    }
}

impl<W: fmt::Debug> fmt::Debug for BufWriter<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BufWriter")
            .field("writer", &self.get_ref())
            .field("buffered", &self.buffer().len())
            .field("writing", &self.is_writing())
            .finish()
    }
}
