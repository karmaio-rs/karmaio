use crate::{
    buf::{BufResult, IoBufMut, Slice},
    io::{AsyncBufRead, AsyncRead},
};

/// A reader adapter that reports EOF after a fixed number of bytes.
///
/// Created by [`AsyncReadExt::take`](crate::io::AsyncReadExt::take).
#[derive(Debug)]
pub struct Take<R> {
    inner: R,
    limit: u64,
}

impl<R> Take<R> {
    pub(crate) fn new(inner: R, limit: u64) -> Self {
        Self { inner, limit }
    }

    /// Returns the number of bytes that can still be read before EOF.
    #[inline]
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Sets the number of bytes that can be read before EOF.
    ///
    /// This replaces the remaining limit; it does not add to it.
    #[inline]
    pub fn set_limit(&mut self, limit: u64) {
        self.limit = limit;
    }

    /// Returns a reference to the underlying reader.
    #[inline]
    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    /// Returns a mutable reference to the underlying reader.
    ///
    /// Reading through this reference bypasses the limit.
    #[inline]
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Consumes the adapter and returns the underlying reader.
    #[inline]
    pub fn into_inner(self) -> R {
        self.inner
    }

    /// Returns how many of `available` bytes fit within the remaining limit.
    fn clamp(&self, available: usize) -> usize {
        usize::try_from(self.limit).map_or(available, |limit| available.min(limit))
    }
}

impl<R: AsyncRead> AsyncRead for Take<R> {
    async fn read<B: IoBufMut>(&mut self, mut buf: B) -> BufResult<usize, B> {
        if self.limit == 0 {
            // Safety: reporting zero bytes initializes nothing.
            unsafe { buf.set_len(0) };
            return BufResult(Ok(0), buf);
        }

        let end = self.clamp(buf.as_uninit().len());
        let (result, view) = self.inner.read(Slice::new(buf, 0, end)).await.into_parts();
        if let Ok(read) = result {
            // The view caps the read at `end`, which never exceeds the limit.
            self.limit -= read as u64;
        }
        BufResult(result, view.into_inner())
    }
}

impl<R: AsyncBufRead> AsyncBufRead for Take<R> {
    async fn fill_buf(&mut self) -> std::io::Result<&'_ [u8]> {
        if self.limit == 0 {
            return Ok(&[]);
        }
        let limit = self.limit;
        let available = self.inner.fill_buf().await?;
        let len = usize::try_from(limit).map_or(available.len(), |limit| available.len().min(limit));
        Ok(&available[..len])
    }

    fn consume(&mut self, amount: usize) {
        let amount = self.clamp(amount);
        self.limit -= amount as u64;
        self.inner.consume(amount);
    }

    fn buffer(&self) -> &[u8] {
        let available = self.inner.buffer();
        &available[..self.clamp(available.len())]
    }
}
