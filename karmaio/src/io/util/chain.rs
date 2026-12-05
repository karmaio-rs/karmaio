use std::io;

use crate::{
    buf::{BufResult, IoBufMut},
    io::{AsyncBufRead, AsyncRead},
};

/// A reader that reads one reader to EOF, then continues with another.
///
/// Created by [`AsyncReadExt::chain`](crate::io::AsyncReadExt::chain).
#[derive(Debug)]
pub struct Chain<A, B> {
    first: A,
    second: B,
    first_done: bool,
}

impl<A, B> Chain<A, B> {
    pub(crate) fn new(first: A, second: B) -> Self {
        Self {
            first,
            second,
            first_done: false,
        }
    }

    /// Returns references to both underlying readers.
    #[inline]
    pub fn get_ref(&self) -> (&A, &B) {
        (&self.first, &self.second)
    }

    /// Returns mutable references to both underlying readers.
    ///
    /// Reading through these references can confuse the adapter about which
    /// reader it is on.
    #[inline]
    pub fn get_mut(&mut self) -> (&mut A, &mut B) {
        (&mut self.first, &mut self.second)
    }

    /// Consumes the adapter and returns both underlying readers.
    #[inline]
    pub fn into_inner(self) -> (A, B) {
        (self.first, self.second)
    }
}

impl<A: AsyncRead, B: AsyncRead> AsyncRead for Chain<A, B> {
    async fn read<T: IoBufMut>(&mut self, mut buf: T) -> BufResult<usize, T> {
        if !self.first_done {
            // An empty buffer reads zero bytes, which must not be mistaken
            // for the first reader's EOF.
            if buf.as_uninit().is_empty() {
                // Safety: reporting zero bytes initializes nothing.
                unsafe { buf.set_len(0) };
                return BufResult(Ok(0), buf);
            }
            let (result, returned) = self.first.read(buf).await.into_parts();
            match result {
                Ok(0) => {
                    self.first_done = true;
                    buf = returned;
                }
                result => return BufResult(result, returned),
            }
        }
        self.second.read(buf).await
    }
}

impl<A: AsyncBufRead, B: AsyncBufRead> AsyncBufRead for Chain<A, B> {
    async fn fill_buf(&mut self) -> io::Result<&'_ [u8]> {
        if !self.first_done {
            // Filling again is cheap once data is buffered, and checking
            // first lets the returned borrow come from a single branch.
            if self.first.fill_buf().await?.is_empty() {
                self.first_done = true;
            } else {
                return self.first.fill_buf().await;
            }
        }
        self.second.fill_buf().await
    }

    fn consume(&mut self, amount: usize) {
        if self.first_done {
            self.second.consume(amount);
        } else {
            self.first.consume(amount);
        }
    }

    fn buffer(&self) -> &[u8] {
        if self.first_done {
            self.second.buffer()
        } else {
            self.first.buffer()
        }
    }
}
