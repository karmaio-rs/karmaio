use std::{fmt, io, mem::MaybeUninit};

use crate::{
    buf::{BufResult, IoBufMut, IoVectoredBufMut},
    io::{AsyncBufRead, AsyncRead, buffer::Buffer, op_slot::OpSlot},
};

/// The default buffer capacity of a [`BufReader`].
const DEFAULT_CAPACITY: usize = 8 * 1024;

/// The reader and its buffer, owned together by a refill while one is in
/// flight.
struct Inner<R> {
    reader: R,
    buf: Buffer,
}

/// Adds buffering to an [`AsyncRead`] implementation.
///
/// `BufReader` performs large, infrequent reads and serves smaller reads from
/// an in-memory buffer. It is most useful for repeated small reads from files
/// and network streams, and offers little benefit for large or in-memory reads.
///
/// A refill of the buffer is kept inside the reader while it is in flight.
/// Dropping a `read` or `fill_buf` future part-way, as a `select!` or timeout
/// does, leaves the refill for the next call, so no received bytes are lost.
/// A read that bypasses the buffer (see [`read`](AsyncRead::read)) has the
/// inner reader's own cancellation behaviour instead.
///
/// The inner reader must be `'static` because the refill owns it. Wrap an
/// owned stream or an owned read half, not a borrow; use
/// [`into_split`](crate::io::IntoOwnedSplit) to buffer one direction of a
/// duplex stream.
///
/// Dropping a `BufReader` discards buffered contents; use
/// [`into_parts`](Self::into_parts) to keep them.
pub struct BufReader<R> {
    slot: OpSlot<Inner<R>, io::Result<usize>>,
}

impl<R> BufReader<R> {
    /// Creates a new `BufReader` with a default buffer capacity, currently
    /// 8 KiB.
    #[inline]
    pub fn new(reader: R) -> Self {
        Self::with_capacity(DEFAULT_CAPACITY, reader)
    }

    /// Creates a new `BufReader` with at least the specified buffer capacity.
    ///
    /// # Panics
    ///
    /// Panics if `capacity` is zero.
    pub fn with_capacity(capacity: usize, reader: R) -> Self {
        assert!(capacity > 0, "buffer capacity must be nonzero");
        Self {
            slot: OpSlot::new(Inner {
                reader,
                buf: Buffer::with_capacity(capacity),
            }),
        }
    }

    /// Returns `true` while a refill is in flight.
    #[inline]
    pub fn is_reading(&self) -> bool {
        self.slot.is_busy()
    }

    /// Returns the underlying reader, or `None` while a refill is in flight.
    ///
    /// Reading from it directly skips any buffered bytes.
    #[inline]
    pub fn get_ref(&self) -> Option<&R> {
        self.slot.idle().map(|inner| &inner.reader)
    }

    /// Returns the underlying reader mutably, or `None` while a refill is in
    /// flight.
    ///
    /// Reading from it directly skips any buffered bytes.
    #[inline]
    pub fn get_mut(&mut self) -> Option<&mut R> {
        self.slot.idle_mut().map(|inner| &mut inner.reader)
    }

    /// Returns the buffered bytes without reading more. Empty while a refill
    /// is in flight.
    #[inline]
    pub fn buffer(&self) -> &[u8] {
        self.slot.idle().map_or(&[], |inner| inner.buf.readable())
    }

    /// Decomposes the reader into the underlying reader and its unread
    /// bytes, if no refill is in flight.
    ///
    /// # Errors
    ///
    /// Returns the reader unchanged while a refill is in flight; use
    /// [`into_parts`](Self::into_parts) to wait for it.
    pub fn try_into_parts(self) -> Result<(R, Vec<u8>), Self> {
        match self.slot.into_idle() {
            Ok(inner) => Ok((inner.reader, inner.buf.into_vec())),
            Err(slot) => Err(Self { slot }),
        }
    }

    /// Waits for any in-flight refill, then decomposes the reader into the
    /// underlying reader and its unread bytes.
    ///
    /// A refill error is discarded; the bytes received before it are kept.
    pub async fn into_parts(mut self) -> (R, Vec<u8>) {
        let _ = self.slot.settle().await;
        self.try_into_parts().ok().expect("reader settled before decomposing")
    }

    fn inner_mut(&mut self) -> &mut Inner<R> {
        self.slot.idle_mut().expect("buffered reader settled")
    }
}

impl<R: AsyncRead + 'static> BufReader<R> {
    /// Starts a refill of the buffer's spare capacity and waits for it.
    async fn refill(&mut self) -> io::Result<usize> {
        self.slot.start(|Inner { mut reader, buf }| async move {
            let (result, lent) = reader.read(buf.lend_spare()).await.into_parts();
            (
                Inner {
                    reader,
                    buf: Buffer::from_spare(lent),
                },
                result,
            )
        });
        self.slot.settle().await.expect("refill was just started")
    }

    /// Settles a refill left in flight by a dropped call.
    ///
    /// Returns `Ok(true)` if one settled, so its bytes (or its end of stream)
    /// are served before reading again.
    async fn settle(&mut self) -> io::Result<bool> {
        match self.slot.settle().await {
            Some(result) => result.map(|_| true),
            None => Ok(false),
        }
    }
}

impl<R: AsyncRead + 'static> AsyncRead for BufReader<R> {
    /// Reads from the buffer, refilling it first when empty.
    ///
    /// When the buffer is empty and `buf` can hold at least the buffer's
    /// capacity, the read goes straight to the inner reader instead. That
    /// read has the inner reader's cancellation behaviour.
    async fn read<B: IoBufMut>(&mut self, mut buf: B) -> BufResult<usize, B> {
        match self.settle().await {
            Err(error) => return BufResult(Err(error), buf),
            Ok(true) => {}
            Ok(false) => {
                let inner = self.inner_mut();
                if inner.buf.is_empty() {
                    if buf.as_uninit().len() >= inner.buf.capacity() {
                        return inner.reader.read(buf).await;
                    }
                    if let Err(error) = self.refill().await {
                        return BufResult(Err(error), buf);
                    }
                }
            }
        }

        let inner = self.inner_mut();
        let available = inner.buf.readable();
        let target = buf.as_uninit();
        let len = available.len().min(target.len());
        copy_into(&mut target[..len], &available[..len]);
        // Safety: the first `len` bytes were copied in above.
        unsafe { buf.set_len(len) };
        inner.buf.consume(len);
        BufResult(Ok(len), buf)
    }

    /// Reads from the buffer into the regions in order, refilling it first
    /// when empty.
    ///
    /// When the buffer is empty and the regions can hold at least the
    /// buffer's capacity, the read goes straight to the inner reader instead.
    async fn read_vectored<V: IoVectoredBufMut>(&mut self, mut bufs: V) -> BufResult<usize, V> {
        match self.settle().await {
            Err(error) => return BufResult(Err(error), bufs),
            Ok(true) => {}
            Ok(false) => {
                let inner = self.inner_mut();
                if inner.buf.is_empty() {
                    if bufs.total_capacity() >= inner.buf.capacity() {
                        return inner.reader.read_vectored(bufs).await;
                    }
                    if let Err(error) = self.refill().await {
                        return BufResult(Err(error), bufs);
                    }
                }
            }
        }

        let inner = self.inner_mut();
        let mut available = inner.buf.readable();
        let mut copied = 0;
        for region in bufs.iter_uninit_slice() {
            if available.is_empty() {
                break;
            }
            let len = available.len().min(region.len());
            copy_into(&mut region[..len], &available[..len]);
            available = &available[len..];
            copied += len;
        }
        // Safety: the regions were filled in order with `copied` bytes above.
        unsafe { bufs.set_init(copied) };
        inner.buf.consume(copied);
        BufResult(Ok(copied), bufs)
    }
}

impl<R: AsyncRead + 'static> AsyncBufRead for BufReader<R> {
    /// Returns the buffered bytes, refilling the buffer first when empty.
    /// An empty slice means end of stream.
    ///
    /// Dropping this future part-way keeps the refill for the next call.
    async fn fill_buf(&mut self) -> io::Result<&'_ [u8]> {
        if !self.settle().await? && self.inner_mut().buf.is_empty() {
            self.refill().await?;
        }
        Ok(self.inner_mut().buf.readable())
    }

    #[inline]
    fn consume(&mut self, amount: usize) {
        if let Some(inner) = self.slot.idle_mut() {
            inner.buf.consume(amount);
        }
    }

    #[inline]
    fn buffer(&self) -> &[u8] {
        BufReader::buffer(self)
    }
}

impl<R: fmt::Debug> fmt::Debug for BufReader<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BufReader")
            .field("reader", &self.get_ref())
            .field("buffered", &self.buffer().len())
            .field("reading", &self.is_reading())
            .finish()
    }
}

/// Copies `src` into the uninitialized `dst` of the same length.
#[inline]
fn copy_into(dst: &mut [MaybeUninit<u8>], src: &[u8]) {
    dst.write_copy_of_slice(src);
}
