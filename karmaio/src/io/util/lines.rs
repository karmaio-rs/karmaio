use std::{io, mem};

use crate::io::{AsyncBufRead, AsyncBufReadExt};
use crate::stream::Stream;

/// A stream of the lines in a buffered reader.
///
/// Created by [`AsyncBufReadExt::lines`]. Each item is one line without its
/// `\n` or `\r\n` terminator. A final line without a terminator is still
/// yielded, and the stream ends at EOF.
///
/// The part of a line read so far is kept in the stream, so dropping a
/// [`next`](Stream::next) call before it completes, or an error part-way
/// through a line, loses nothing; the next call continues the line.
#[derive(Debug)]
pub struct Lines<R> {
    reader: R,
    partial: Vec<u8>,
}

impl<R> Lines<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self {
            reader,
            partial: Vec::new(),
        }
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

    /// Consumes the stream and returns the underlying reader. The part of a
    /// line read so far is discarded.
    #[inline]
    pub fn into_inner(self) -> R {
        self.reader
    }
}

impl<R: AsyncBufRead> Stream for Lines<R> {
    type Item = io::Result<String>;

    /// Returns the next line. A line that is not valid UTF-8 yields an
    /// [`io::ErrorKind::InvalidData`] error and is skipped.
    async fn next(&mut self) -> Option<Self::Item> {
        if let Err(error) = self.reader.read_until(b'\n', &mut self.partial).await {
            return Some(Err(error));
        }
        if self.partial.is_empty() {
            return None;
        }
        let mut line = mem::take(&mut self.partial);
        if line.last() == Some(&b'\n') {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
        }
        Some(String::from_utf8(line).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)))
    }
}

/// A stream of the byte-delimited segments in a buffered reader.
///
/// Created by [`AsyncBufReadExt::delimited`]. Each item is one segment
/// without its delimiter. A final segment without a delimiter is still
/// yielded, and the stream ends at EOF.
///
/// The part of a segment read so far is kept in the stream, so dropping a
/// [`next`](Stream::next) call before it completes, or an error part-way
/// through a segment, loses nothing; the next call continues the segment.
#[derive(Debug)]
pub struct Delimited<R> {
    reader: R,
    delimiter: u8,
    partial: Vec<u8>,
}

impl<R> Delimited<R> {
    pub(crate) fn new(reader: R, delimiter: u8) -> Self {
        Self {
            reader,
            delimiter,
            partial: Vec::new(),
        }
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

    /// Consumes the stream and returns the underlying reader. The part of a
    /// segment read so far is discarded.
    #[inline]
    pub fn into_inner(self) -> R {
        self.reader
    }
}

impl<R: AsyncBufRead> Stream for Delimited<R> {
    type Item = io::Result<Vec<u8>>;

    async fn next(&mut self) -> Option<Self::Item> {
        if let Err(error) = self.reader.read_until(self.delimiter, &mut self.partial).await {
            return Some(Err(error));
        }
        if self.partial.is_empty() {
            return None;
        }
        let mut segment = mem::take(&mut self.partial);
        if segment.last() == Some(&self.delimiter) {
            segment.pop();
        }
        Some(Ok(segment))
    }
}
