//! An [`AsyncRead`] over a stream of byte chunks.

use std::io;

use crate::{
    buf::{BufResult, IoBuf, IoBufExt, IoBufMut, Slice},
    io::{AsyncBufRead, AsyncRead},
    stream::Stream,
};

/// An [`AsyncRead`] and [`AsyncBufRead`] over a [`Stream`] of byte chunks.
///
/// This turns chunks that arrive as stream items, such as buffers from a
/// channel or a decoder's output, into a reader for [`copy`](crate::io::copy),
/// [`lines`](crate::io::AsyncBufReadExt::lines),
/// [`FramedRead`](crate::io::framed::FramedRead) and the other reader APIs.
/// Any [`IoBuf`] works as a chunk: `Vec<u8>`, `String`, a
/// `PooledBuf` from a managed receive on Linux, or `Bytes`
/// with the `bytes` feature.
///
/// Reads copy out of the current chunk and pull the next one when it is used
/// up. An error item fails the read that pulls it, and the end of the stream
/// reads as end of input. The current chunk is kept in the reader, so a
/// dropped read loses nothing.
///
/// ```
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// use karmaio::io::{AsyncBufReadExt, StreamReader};
/// use karmaio::stream;
///
/// let chunks = stream::iter([Ok::<_, std::io::Error>("one\ntw"), Ok("o\n")]);
/// let mut reader = StreamReader::new(chunks);
/// let mut line = String::new();
/// reader.read_line(&mut line).await.unwrap();
/// assert_eq!(line, "one\n");
/// # });
/// ```
#[derive(Debug)]
pub struct StreamReader<S, B> {
    stream: S,
    chunk: Option<B>,
    /// Bytes of `chunk` already read.
    pos: usize,
    done: bool,
}

impl<S, B> StreamReader<S, B> {
    /// Creates a reader over `stream`.
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            chunk: None,
            pos: 0,
            done: false,
        }
    }

    /// Returns the stream.
    pub fn get_ref(&self) -> &S {
        &self.stream
    }

    /// Returns the stream mutably. Items taken from it directly skip the
    /// reader.
    pub fn get_mut(&mut self) -> &mut S {
        &mut self.stream
    }
}

impl<S, B: IoBuf> StreamReader<S, B> {
    /// Returns the stream and the unread rest of the current chunk.
    pub fn into_inner(self) -> (S, Option<Slice<B>>) {
        let pos = self.pos;
        (self.stream, self.chunk.map(|chunk| chunk.slice(pos..)))
    }

    /// Returns the unread rest of the current chunk.
    fn unread(&self) -> &[u8] {
        self.chunk.as_ref().map_or(&[], |chunk| &chunk.as_init()[self.pos..])
    }
}

impl<S, B, E> StreamReader<S, B>
where
    S: Stream<Item = Result<B, E>>,
    B: IoBuf,
    E: Into<io::Error>,
{
    /// Makes sure the current chunk has unread bytes. Returns `false` at the
    /// end of the stream.
    async fn fill(&mut self) -> io::Result<bool> {
        loop {
            if !self.unread().is_empty() {
                return Ok(true);
            }
            self.chunk = None;
            self.pos = 0;
            if self.done {
                return Ok(false);
            }
            match self.stream.next().await {
                Some(Ok(chunk)) => self.chunk = Some(chunk),
                Some(Err(error)) => return Err(error.into()),
                None => self.done = true,
            }
        }
    }
}

impl<S, B, E> AsyncRead for StreamReader<S, B>
where
    S: Stream<Item = Result<B, E>>,
    B: IoBuf,
    E: Into<io::Error>,
{
    async fn read<T: IoBufMut>(&mut self, mut buf: T) -> BufResult<usize, T> {
        if buf.as_uninit().is_empty() {
            // Safety: reporting zero bytes initializes nothing.
            unsafe { buf.set_len(0) };
            return BufResult(Ok(0), buf);
        }
        let n = match self.fill().await {
            Ok(true) => {
                let src = self.unread();
                let n = src.len().min(buf.as_uninit().len());
                // Safety: `n` fits in both the source and the buffer, and the
                // copy initializes exactly the first `n` bytes.
                unsafe {
                    buf.as_uninit()
                        .as_mut_ptr()
                        .cast::<u8>()
                        .copy_from_nonoverlapping(src.as_ptr(), n);
                }
                self.pos += n;
                n
            }
            Ok(false) => 0,
            Err(error) => return BufResult(Err(error), buf),
        };
        // Safety: the first `n` bytes were initialized above.
        unsafe { buf.set_len(n) };
        BufResult(Ok(n), buf)
    }
}

impl<S, B, E> AsyncBufRead for StreamReader<S, B>
where
    S: Stream<Item = Result<B, E>>,
    B: IoBuf,
    E: Into<io::Error>,
{
    async fn fill_buf(&mut self) -> io::Result<&'_ [u8]> {
        self.fill().await?;
        Ok(StreamReader::unread(self))
    }

    fn consume(&mut self, amount: usize) {
        self.pos += amount.min(self.unread().len());
    }

    fn buffer(&self) -> &[u8] {
        self.unread()
    }
}
