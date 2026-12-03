//! Length-prefixed framing.

use std::io;

use bytes::{Buf, BufMut, Bytes, BytesMut};

use crate::io::framed::{Decoder, Encoder};

const DEFAULT_MAX_FRAME_LENGTH: usize = 8 * 1024 * 1024;
const MAX_FIELD_LENGTH: usize = 8;

/// Frames whose header carries their length.
///
/// The length field sits `length_field_offset` bytes into the frame and is
/// `length_field_length` bytes long. After the first `num_skip` bytes (by
/// default, everything up to and including the length field), the frame has
/// `field value + length_adjustment` more bytes, and those bytes are the
/// decoded item.
///
/// | Protocol | Builder settings |
/// | --- | --- |
/// | 4-byte big-endian prefix (default) | none |
/// | Postgres backend message, tag kept | offset 1, adjustment +1, skip 0 |
/// | MySQL packet, header kept | length 3, little-endian, adjustment +4, skip 0 |
/// | HTTP/2 frame, header kept | length 3, adjustment +9, skip 0 |
/// | AMQP 0-9-1 frame, header kept | offset 3, adjustment +8, skip 0 |
///
/// Decoded frames are split from the read buffer without copying. Frames
/// longer than `max_frame_length` (8 MiB by default) are rejected.
///
/// Encoding writes the length field followed by the payload, so it supports
/// only layouts whose header is the length field (`length_field_offset` 0
/// and the default `num_skip`).
#[derive(Debug, Clone)]
pub struct LengthDelimitedCodec {
    builder: Builder,
    state: DecodeState,
}

#[derive(Debug, Clone, Copy)]
enum DecodeState {
    Head,
    Data(usize),
}

impl LengthDelimitedCodec {
    /// Creates a codec for a 4-byte big-endian length prefix.
    #[inline]
    pub fn new() -> Self {
        Builder::new().new_codec()
    }

    /// Returns a builder for other layouts.
    #[inline]
    pub fn builder() -> Builder {
        Builder::new()
    }

    /// Returns the longest frame accepted from or written to the wire.
    #[inline]
    pub fn max_frame_length(&self) -> usize {
        self.builder.max_frame_length
    }

    /// Sets the longest frame accepted from or written to the wire.
    #[inline]
    pub fn set_max_frame_length(&mut self, max: usize) {
        self.builder.max_frame_length = max;
    }

    /// Parses the header once enough bytes are present, consumes the skipped
    /// prefix, and returns the length of the rest of the frame.
    fn decode_head(&mut self, src: &mut BytesMut) -> io::Result<Option<usize>> {
        let builder = &self.builder;
        let head_len = builder.head_len();
        let skip = builder.skip_len();
        if src.len() < head_len.max(skip) {
            src.reserve(head_len.max(skip) - src.len());
            return Ok(None);
        }

        let field = &src[builder.length_field_offset..head_len];
        let mut raw = [0u8; MAX_FIELD_LENGTH];
        let value = if builder.big_endian {
            raw[MAX_FIELD_LENGTH - field.len()..].copy_from_slice(field);
            u64::from_be_bytes(raw)
        } else {
            raw[..field.len()].copy_from_slice(field);
            u64::from_le_bytes(raw)
        };
        let length = i128::from(value) + builder.length_adjustment as i128;
        let length = usize::try_from(length).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "frame length is negative or overflows after adjustment",
            )
        })?;
        if length > builder.max_frame_length {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "frame size too big"));
        }

        src.advance(skip);
        src.reserve(length.saturating_sub(src.len()));
        Ok(Some(length))
    }
}

impl Default for LengthDelimitedCodec {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder for LengthDelimitedCodec {
    type Item = BytesMut;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> io::Result<Option<BytesMut>> {
        let length = match self.state {
            DecodeState::Head => match self.decode_head(src)? {
                Some(length) => {
                    self.state = DecodeState::Data(length);
                    length
                }
                None => return Ok(None),
            },
            DecodeState::Data(length) => length,
        };
        if src.len() < length {
            return Ok(None);
        }
        self.state = DecodeState::Head;
        let frame = src.split_to(length);
        // Make room for the next header.
        src.reserve(self.builder.head_len().saturating_sub(src.len()));
        Ok(Some(frame))
    }
}

impl Encoder<Bytes> for LengthDelimitedCodec {
    type Error = io::Error;

    fn encode(&mut self, data: Bytes, dst: &mut BytesMut) -> io::Result<()> {
        let builder = &self.builder;
        if builder.length_field_offset != 0 || builder.skip_len() != builder.length_field_length {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "only frames whose header is just the length field can be encoded",
            ));
        }
        if data.len() > builder.max_frame_length {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame size too big"));
        }
        let value = data.len() as i128 - builder.length_adjustment as i128;
        let fits = u64::try_from(value).ok().filter(|&value| {
            builder.length_field_length == MAX_FIELD_LENGTH || value >> (builder.length_field_length * 8) == 0
        });
        let Some(value) = fits else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "frame length does not fit the length field",
            ));
        };

        let len = builder.length_field_length;
        dst.reserve(len + data.len());
        if builder.big_endian {
            dst.put_slice(&value.to_be_bytes()[MAX_FIELD_LENGTH - len..]);
        } else {
            dst.put_slice(&value.to_le_bytes()[..len]);
        }
        dst.put_slice(&data);
        Ok(())
    }
}

/// Configures a [`LengthDelimitedCodec`]
#[derive(Debug, Clone, Copy)]
pub struct Builder {
    length_field_offset: usize,
    length_field_length: usize,
    length_adjustment: isize,
    num_skip: Option<usize>,
    max_frame_length: usize,
    big_endian: bool,
}

impl Builder {
    /// Creates a builder for a 4-byte big-endian length prefix.
    pub fn new() -> Self {
        Self {
            length_field_offset: 0,
            length_field_length: 4,
            length_adjustment: 0,
            num_skip: None,
            max_frame_length: DEFAULT_MAX_FRAME_LENGTH,
            big_endian: true,
        }
    }

    /// Reads and writes the length field as big-endian (the default).
    pub fn big_endian(&mut self) -> &mut Self {
        self.big_endian = true;
        self
    }

    /// Reads and writes the length field as little-endian.
    pub fn little_endian(&mut self) -> &mut Self {
        self.big_endian = false;
        self
    }

    /// Sets how many bytes precede the length field.
    pub fn length_field_offset(&mut self, offset: usize) -> &mut Self {
        self.length_field_offset = offset;
        self
    }

    /// Sets the length field's size in bytes.
    ///
    /// # Panics
    ///
    /// Panics unless `length` is between 1 and 8.
    pub fn length_field_length(&mut self, length: usize) -> &mut Self {
        assert!(
            (1..=MAX_FIELD_LENGTH).contains(&length),
            "length field must be 1 to 8 bytes"
        );
        self.length_field_length = length;
        self
    }

    /// Sets the value added to the length field to get the number of bytes
    /// that follow the skipped header.
    pub fn length_adjustment(&mut self, adjustment: isize) -> &mut Self {
        self.length_adjustment = adjustment;
        self
    }

    /// Sets how many leading bytes are dropped from each decoded frame.
    pub fn num_skip(&mut self, num_skip: usize) -> &mut Self {
        self.num_skip = Some(num_skip);
        self
    }

    /// Sets the longest frame accepted from or written to the wire.
    pub fn max_frame_length(&mut self, max: usize) -> &mut Self {
        self.max_frame_length = max;
        self
    }

    /// Creates a codec with this configuration.
    pub fn new_codec(&self) -> LengthDelimitedCodec {
        LengthDelimitedCodec {
            builder: *self,
            state: DecodeState::Head,
        }
    }

    fn head_len(&self) -> usize {
        self.length_field_offset + self.length_field_length
    }

    fn skip_len(&self) -> usize {
        self.num_skip.unwrap_or_else(|| self.head_len())
    }
}

impl Default for Builder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_all(codec: &mut LengthDelimitedCodec, wire: &[u8]) -> (Vec<BytesMut>, BytesMut) {
        let mut src = BytesMut::from(wire);
        let mut frames = Vec::new();
        while let Some(frame) = codec.decode(&mut src).unwrap() {
            frames.push(frame);
        }
        (frames, src)
    }

    #[test]
    fn default_prefix_round_trips() {
        let mut codec = LengthDelimitedCodec::new();
        let mut wire = BytesMut::new();
        codec.encode(Bytes::from_static(b"hello"), &mut wire).unwrap();
        codec.encode(Bytes::new(), &mut wire).unwrap();
        assert_eq!(&wire[..], b"\0\0\0\x05hello\0\0\0\0");
        let (frames, rest) = decode_all(&mut codec, &wire);
        assert_eq!(frames, [&b"hello"[..], b""]);
        assert!(rest.is_empty());
    }

    #[test]
    fn partial_frames_wait_and_reserve_room() {
        let mut codec = LengthDelimitedCodec::new();
        let mut src = BytesMut::from(&b"\0\0\0\x05he"[..]);
        assert!(codec.decode(&mut src).unwrap().is_none());
        assert!(
            src.capacity() >= 5,
            "the decoder reserves room for the rest of the frame"
        );
        src.extend_from_slice(b"llo");
        assert_eq!(codec.decode(&mut src).unwrap().unwrap(), &b"hello"[..]);
    }

    #[test]
    fn postgres_layout_keeps_the_tag() {
        let mut codec = LengthDelimitedCodec::builder()
            .length_field_offset(1)
            .length_adjustment(1)
            .num_skip(0)
            .new_codec();
        let (frames, rest) = decode_all(&mut codec, b"Z\0\0\0\x05Inext");
        assert_eq!(frames, [&b"Z\0\0\0\x05I"[..]]);
        assert_eq!(&rest[..], b"next");
    }

    #[test]
    fn http2_layout_keeps_the_header() {
        let mut codec = LengthDelimitedCodec::builder()
            .length_field_length(3)
            .length_adjustment(9)
            .num_skip(0)
            .new_codec();
        let frame = b"\0\0\x02\x00\x01\0\0\0\x01hi";
        let (frames, _) = decode_all(&mut codec, frame);
        assert_eq!(frames, [&frame[..]]);
    }

    #[test]
    fn little_endian_fields_and_limits() {
        let mut codec = LengthDelimitedCodec::builder()
            .length_field_length(3)
            .little_endian()
            .new_codec();
        let (frames, _) = decode_all(&mut codec, b"\x02\0\0ok");
        assert_eq!(frames, [&b"ok"[..]]);

        let mut small = LengthDelimitedCodec::builder().max_frame_length(3).new_codec();
        let mut src = BytesMut::from(&b"\0\0\0\x04four"[..]);
        assert_eq!(small.decode(&mut src).unwrap_err().kind(), io::ErrorKind::InvalidData);
        let mut dst = BytesMut::new();
        let error = small.encode(Bytes::from_static(b"four"), &mut dst).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn encoding_rejects_lengths_and_layouts_it_cannot_write() {
        let mut one_byte = LengthDelimitedCodec::builder().length_field_length(1).new_codec();
        let mut dst = BytesMut::new();
        let error = one_byte.encode(Bytes::from(vec![0; 256]), &mut dst).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);

        let mut offset = LengthDelimitedCodec::builder().length_field_offset(1).new_codec();
        let error = offset.encode(Bytes::from_static(b"x"), &mut dst).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }
}
