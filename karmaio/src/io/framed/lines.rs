//! Line framing and raw byte chunks.

use std::{fmt, io};

use bytes::{Buf, BufMut, Bytes, BytesMut};

use crate::io::framed::{Decoder, Encoder};

/// Newline-terminated UTF-8 lines
///
/// Decoding yields each line as a `String` without its `\n` or `\r\n`. A
/// final line with no terminator is yielded at end of stream. A line longer
/// than the maximum length produces one
/// [`LinesCodecError::MaxLineLengthExceeded`]; the rest of that line is then
/// discarded and decoding resumes with the next line.
///
/// Encoding writes the line followed by `\n`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LinesCodec {
    next_index: usize,
    max_length: usize,
    is_discarding: bool,
}

impl LinesCodec {
    /// Creates a codec with no line length limit.
    ///
    /// Prefer [`new_with_max_length`](Self::new_with_max_length) for input
    /// from untrusted peers: without a limit, a peer that never sends a
    /// newline makes the reader buffer up to its buffer limit.
    #[inline]
    pub fn new() -> Self {
        Self::new_with_max_length(usize::MAX)
    }

    /// Creates a codec accepting lines up to `max_length` bytes, excluding
    /// the terminator.
    #[inline]
    pub fn new_with_max_length(max_length: usize) -> Self {
        Self {
            next_index: 0,
            max_length,
            is_discarding: false,
        }
    }

    /// Returns the longest accepted line.
    #[inline]
    pub fn max_length(&self) -> usize {
        self.max_length
    }
}

impl Default for LinesCodec {
    fn default() -> Self {
        Self::new()
    }
}

fn without_carriage_return(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn utf8(line: &[u8]) -> io::Result<String> {
    std::str::from_utf8(line)
        .map(str::to_owned)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "line is not valid UTF-8"))
}

impl Decoder for LinesCodec {
    type Item = String;
    type Error = LinesCodecError;

    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<String>, LinesCodecError> {
        loop {
            // Never scan further than one byte past the longest valid line.
            let read_to = self.max_length.saturating_add(1).min(src.len());
            let newline = src[self.next_index..read_to].iter().position(|&byte| byte == b'\n');
            match (self.is_discarding, newline) {
                (true, Some(offset)) => {
                    // The oversized line ends here; resume with the next one.
                    src.advance(self.next_index + offset + 1);
                    self.is_discarding = false;
                    self.next_index = 0;
                }
                (true, None) => {
                    src.advance(read_to);
                    self.next_index = 0;
                    if src.is_empty() {
                        return Ok(None);
                    }
                }
                (false, Some(offset)) => {
                    let newline = self.next_index + offset;
                    self.next_index = 0;
                    let line = src.split_to(newline + 1);
                    let line = without_carriage_return(&line[..newline]);
                    return Ok(Some(utf8(line)?));
                }
                (false, None) if src.len() > self.max_length => {
                    self.is_discarding = true;
                    return Err(LinesCodecError::MaxLineLengthExceeded);
                }
                (false, None) => {
                    // Resume the scan where this one stopped.
                    self.next_index = read_to;
                    return Ok(None);
                }
            }
        }
    }

    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<String>, LinesCodecError> {
        if let Some(line) = self.decode(src)? {
            return Ok(Some(line));
        }
        if src.is_empty() || &src[..] == b"\r" {
            return Ok(None);
        }
        let line = src.split_to(src.len());
        self.next_index = 0;
        Ok(Some(utf8(without_carriage_return(&line))?))
    }
}

impl<T: AsRef<str>> Encoder<T> for LinesCodec {
    type Error = LinesCodecError;

    fn encode(&mut self, line: T, dst: &mut BytesMut) -> Result<(), LinesCodecError> {
        let line = line.as_ref();
        dst.reserve(line.len() + 1);
        dst.put_slice(line.as_bytes());
        dst.put_u8(b'\n');
        Ok(())
    }
}

/// An error from [`LinesCodec`].
#[derive(Debug)]
pub enum LinesCodecError {
    /// A line exceeded the maximum length. The rest of it is discarded.
    MaxLineLengthExceeded,
    /// The transport failed, or a line was not valid UTF-8.
    Io(io::Error),
}

impl fmt::Display for LinesCodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MaxLineLengthExceeded => f.write_str("max line length exceeded"),
            Self::Io(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl std::error::Error for LinesCodecError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::MaxLineLengthExceeded => None,
            Self::Io(error) => Some(error),
        }
    }
}

impl From<io::Error> for LinesCodecError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Whatever bytes arrive, as owned chunks; encoding writes each buffer as-is.
///
/// With [`FramedRead`](crate::io::framed::FramedRead), this turns any
/// [`AsyncRead`](crate::io::AsyncRead) into a stream of the chunks it reads.
/// Call `freeze` on a chunk for an immutable `Bytes`.
///
/// ```
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// use karmaio::{
///     io::framed::{BytesCodec, FramedRead},
///     stream::Stream,
/// };
///
/// let mut chunks = FramedRead::new(&b"hello"[..], BytesCodec::new());
/// let chunk = chunks.next().await.unwrap().unwrap().freeze();
/// assert_eq!(chunk, "hello");
/// assert!(chunks.next().await.is_none());
/// # });
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BytesCodec;

impl BytesCodec {
    /// Creates a bytes codec.
    #[inline]
    pub fn new() -> Self {
        Self
    }
}

impl Decoder for BytesCodec {
    type Item = BytesMut;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> io::Result<Option<BytesMut>> {
        if src.is_empty() {
            return Ok(None);
        }
        let len = src.len();
        Ok(Some(src.split_to(len)))
    }
}

impl Encoder<Bytes> for BytesCodec {
    type Error = io::Error;

    fn encode(&mut self, data: Bytes, dst: &mut BytesMut) -> io::Result<()> {
        dst.extend_from_slice(&data);
        Ok(())
    }
}

impl Encoder<BytesMut> for BytesCodec {
    type Error = io::Error;

    fn encode(&mut self, data: BytesMut, dst: &mut BytesMut) -> io::Result<()> {
        dst.extend_from_slice(&data);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_strip_terminators_and_resume_partial_scans() {
        let mut codec = LinesCodec::new_with_max_length(16);
        let mut src = BytesMut::from(&b"EHLO a\r\nQUIT\npart"[..]);
        assert_eq!(codec.decode(&mut src).unwrap().as_deref(), Some("EHLO a"));
        assert_eq!(codec.decode(&mut src).unwrap().as_deref(), Some("QUIT"));
        assert_eq!(codec.decode(&mut src).unwrap(), None);
        assert_eq!(codec.next_index, 4);
        src.extend_from_slice(b"ial\n");
        assert_eq!(codec.decode(&mut src).unwrap().as_deref(), Some("partial"));
    }

    #[test]
    fn oversized_lines_error_once_then_decoding_resumes() {
        let mut codec = LinesCodec::new_with_max_length(3);
        let mut src = BytesMut::from(&b"toolong\nok\n"[..]);
        assert!(matches!(
            codec.decode(&mut src),
            Err(LinesCodecError::MaxLineLengthExceeded)
        ));
        assert_eq!(codec.decode(&mut src).unwrap().as_deref(), Some("ok"));
    }

    #[test]
    fn final_line_without_terminator_is_yielded_at_eof() {
        let mut codec = LinesCodec::new();
        let mut src = BytesMut::from(&b"last\r"[..]);
        assert_eq!(codec.decode_eof(&mut src).unwrap().as_deref(), Some("last"));
        assert_eq!(codec.decode_eof(&mut src).unwrap(), None);
    }

    #[test]
    fn invalid_utf8_is_an_io_error() {
        let mut codec = LinesCodec::new();
        let mut src = BytesMut::from(&b"\xff\n"[..]);
        assert!(
            matches!(codec.decode(&mut src), Err(LinesCodecError::Io(error)) if error.kind() == io::ErrorKind::InvalidData)
        );
    }

    #[test]
    fn lines_encode_with_a_newline() {
        let mut dst = BytesMut::new();
        LinesCodec::new().encode("QUIT", &mut dst).unwrap();
        assert_eq!(&dst[..], b"QUIT\n");
    }

    #[test]
    fn bytes_codec_passes_chunks_through() {
        let mut codec = BytesCodec::new();
        let mut src = BytesMut::from(&b"abc"[..]);
        assert_eq!(codec.decode(&mut src).unwrap().unwrap(), &b"abc"[..]);
        assert_eq!(codec.decode(&mut src).unwrap(), None);
        let mut dst = BytesMut::new();
        codec.encode(Bytes::from_static(b"xyz"), &mut dst).unwrap();
        assert_eq!(&dst[..], b"xyz");
    }
}
