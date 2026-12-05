use std::io;

use crate::io::{AsyncBufRead, AsyncBufReadExt, Stream};

/// A stream of the lines in a buffered reader.
///
/// Created by [`AsyncBufReadExt::lines`]. Each item is one line without its
/// `\n` or `\r\n` terminator. A final line without a terminator is still
/// yielded, and the stream ends at EOF.
///
/// Dropping a [`next`](Stream::next) call before it completes loses the part
/// of the line it had already read.
#[derive(Debug)]
pub struct Lines<R> {
    reader: R,
}

impl<R> Lines<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self { reader }
    }

    /// Returns a reference to the underlying reader.
    #[inline]
    pub fn get_ref(&self) -> &R {
        &self.reader
    }

    /// Returns a mutable reference to the underlying reader.
    #[inline]
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.reader
    }

    /// Consumes the stream and returns the underlying reader.
    #[inline]
    pub fn into_inner(self) -> R {
        self.reader
    }
}

impl<R: AsyncBufRead> Stream for Lines<R> {
    type Item = io::Result<String>;

    async fn next(&mut self) -> Option<Self::Item> {
        let (result, mut line) = self.reader.read_line(String::new()).await.into_parts();
        match result {
            Ok(0) => None,
            Ok(_) => {
                if line.ends_with('\n') {
                    line.pop();
                    if line.ends_with('\r') {
                        line.pop();
                    }
                }
                Some(Ok(line))
            }
            Err(error) => Some(Err(error)),
        }
    }
}

/// A stream of the byte-delimited segments in a buffered reader.
///
/// Created by [`AsyncBufReadExt::delimited`]. Each item is one segment
/// without its delimiter. A final segment without a delimiter is still
/// yielded, and the stream ends at EOF.
///
/// Dropping a [`next`](Stream::next) call before it completes loses the part
/// of the segment it had already read.
#[derive(Debug)]
pub struct Delimited<R> {
    reader: R,
    delimiter: u8,
}

impl<R> Delimited<R> {
    pub(crate) fn new(reader: R, delimiter: u8) -> Self {
        Self { reader, delimiter }
    }

    /// Returns a reference to the underlying reader.
    #[inline]
    pub fn get_ref(&self) -> &R {
        &self.reader
    }

    /// Returns a mutable reference to the underlying reader.
    #[inline]
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.reader
    }

    /// Consumes the stream and returns the underlying reader.
    #[inline]
    pub fn into_inner(self) -> R {
        self.reader
    }
}

impl<R: AsyncBufRead> Stream for Delimited<R> {
    type Item = io::Result<Vec<u8>>;

    async fn next(&mut self) -> Option<Self::Item> {
        let (result, mut segment) = self.reader.read_until(self.delimiter, Vec::new()).await.into_parts();
        match result {
            Ok(0) => None,
            Ok(_) => {
                if segment.last() == Some(&self.delimiter) {
                    segment.pop();
                }
                Some(Ok(segment))
            }
            Err(error) => Some(Err(error)),
        }
    }
}
