use std::io;

use super::async_read_at_ext::string_from_bytes;
use crate::{
    buf::BufResult,
    io::{AsyncBufRead, Delimited, Lines},
};

/// Convenience methods for all [`AsyncBufRead`] implementations.
///
/// These copy out of the reader's internal buffer into owned buffers that
/// are returned with the result, like every other karmaio read. Dropping one
/// of the read futures before it completes loses its buffer along with the
/// bytes it had already taken from the reader.
///
/// Futures are `!Send` by design in this share-nothing runtime.
#[allow(async_fn_in_trait)]
pub trait AsyncBufReadExt: AsyncBufRead {
    /// Reads bytes up to and including `delimiter`, appending them to `buf`.
    ///
    /// Stops after the delimiter or at EOF. On success, returns the number of
    /// bytes appended, which is zero only at EOF. On error, `buf` keeps the
    /// bytes appended before the failure. Ordinary `Interrupted` errors are
    /// retried.
    async fn read_until(&mut self, delimiter: u8, mut buf: Vec<u8>) -> BufResult<usize, Vec<u8>> {
        let mut read = 0usize;

        loop {
            let (found, used) = match self.fill_buf().await {
                Ok(available) => match available.iter().position(|&byte| byte == delimiter) {
                    Some(index) => {
                        buf.extend_from_slice(&available[..=index]);
                        (true, index + 1)
                    }
                    None => {
                        buf.extend_from_slice(available);
                        (false, available.len())
                    }
                },
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return BufResult(Err(error), buf),
            };
            self.consume(used);
            read += used;

            if found || used == 0 {
                return BufResult(Ok(read), buf);
            }
        }
    }

    /// Reads one line, including its `\n` terminator, appending it to `buf`.
    ///
    /// Stops after `\n` or at EOF. On success, returns the number of bytes
    /// appended, which is zero only at EOF. If the line is not valid UTF-8,
    /// an [`io::ErrorKind::InvalidData`] error is returned and `buf` is
    /// restored to its original contents; the line's bytes are still consumed.
    async fn read_line(&mut self, buf: String) -> BufResult<usize, String> {
        let original_len = buf.len();
        let (result, bytes) = self.read_until(b'\n', buf.into_bytes()).await.into_parts();
        string_from_bytes(result, bytes, original_len)
    }

    /// Returns a stream of the lines in this reader.
    ///
    /// See [`Lines`] for how lines are split.
    #[inline]
    fn lines(self) -> Lines<Self>
    where
        Self: Sized,
    {
        Lines::new(self)
    }

    /// Returns a stream of the segments in this reader separated by
    /// `delimiter`.
    ///
    /// See [`Delimited`] for how segments are split.
    #[inline]
    fn delimited(self, delimiter: u8) -> Delimited<Self>
    where
        Self: Sized,
    {
        Delimited::new(self, delimiter)
    }
}

impl<T: AsyncBufRead + ?Sized> AsyncBufReadExt for T {}
