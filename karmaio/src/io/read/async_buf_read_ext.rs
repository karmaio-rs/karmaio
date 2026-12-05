use std::{io, str};

use crate::io::{AsyncBufRead, Delimited, Lines};

/// Convenience methods for all [`AsyncBufRead`] implementations.
///
/// These copy out of the reader's internal buffer into a buffer the caller
/// keeps, so they borrow it instead of taking ownership. Each copied byte is
/// consumed from the reader in the same step, so dropping one of these
/// futures part-way leaves every byte it took in the caller's buffer.
///
/// Futures are `!Send` by design in this share-nothing runtime.
#[allow(async_fn_in_trait)]
pub trait AsyncBufReadExt: AsyncBufRead {
    /// Reads bytes up to and including `delimiter`, appending them to `buf`.
    ///
    /// Stops after the delimiter or at EOF. On success, returns the number of
    /// bytes appended, which is zero only at EOF. On error, or if the future
    /// is dropped, `buf` keeps the bytes appended so far. Ordinary
    /// `Interrupted` errors are retried.
    async fn read_until(&mut self, delimiter: u8, buf: &mut Vec<u8>) -> io::Result<usize> {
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
                Err(error) => return Err(error),
            };
            self.consume(used);
            read += used;

            if found || used == 0 {
                return Ok(read);
            }
        }
    }

    /// Reads one line, including its `\n` terminator, appending it to `buf`.
    ///
    /// Stops after `\n` or at EOF. On success, returns the number of bytes
    /// appended, which is zero only at EOF.
    ///
    /// # Errors
    ///
    /// If the line is not valid UTF-8, an [`io::ErrorKind::InvalidData`]
    /// error is returned and `buf` is restored to its original contents; the
    /// line's bytes are still consumed. On a read error, `buf` keeps the
    /// bytes appended so far if they are valid UTF-8.
    ///
    /// If the future is dropped part-way, `buf` keeps the longest valid UTF-8
    /// prefix of the bytes appended, so a character split across reads can
    /// be lost. [`Lines`] keeps every byte across dropped calls.
    async fn read_line(&mut self, buf: &mut String) -> io::Result<usize> {
        let original_len = buf.len();
        // Safety: `Utf8Guard` restores UTF-8 validity before the borrow of
        // `buf` ends, on every path: return, panic and a dropped future.
        let guard = Utf8Guard {
            bytes: unsafe { buf.as_mut_vec() },
            original_len,
        };
        let result = self.read_until(b'\n', &mut *guard.bytes).await;
        if str::from_utf8(&guard.bytes[original_len..]).is_err() {
            guard.bytes.truncate(original_len);
            return Err(result
                .err()
                .unwrap_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "stream did not contain valid UTF-8")));
        }
        result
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

/// Keeps a `String`'s bytes valid UTF-8 while [`AsyncBufReadExt::read_line`]
/// appends to them as raw bytes.
struct Utf8Guard<'a> {
    bytes: &'a mut Vec<u8>,
    original_len: usize,
}

impl Drop for Utf8Guard<'_> {
    fn drop(&mut self) {
        if let Err(error) = str::from_utf8(&self.bytes[self.original_len..]) {
            self.bytes.truncate(self.original_len + error.valid_up_to());
        }
    }
}
