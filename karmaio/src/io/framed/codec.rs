//! Decoder and encoder traits.

use std::io;

use bytes::BytesMut;

/// Turns received bytes into items.
///
/// A framed reader calls [`decode`](Self::decode) whenever it holds unread bytes,
/// and again after each item even if none are left,
/// so a decoder may buffer items of its own (for example, several
/// messages inflated from one compressed frame) and hand them out without further input:
///
/// - Return `Ok(Some(item))` after removing the item's bytes from `src`,
///   typically with [`BytesMut::split_to`], which hands the payload out
///   without copying.
/// - Return `Ok(None)` when more input is needed. Calling
///   [`BytesMut::reserve`] first tells the reader how much to read next.
/// - An item need not be a whole message: a decoder may return a head, then
///   body chunks, so large bodies never have to fit in memory.
///
/// A decoder may also consume bytes without producing an item (skipped
/// padding, a discarded oversized line) and still return `Ok(None)`.
pub trait Decoder {
    /// Items produced by this decoder.
    type Item;

    /// Errors produced by this decoder. I/O errors from the transport are
    /// converted into it.
    type Error: From<io::Error>;

    /// Attempts to decode one item from `src`.
    fn decode(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error>;

    /// Decodes after the transport has reached end of stream.
    ///
    /// Readers call this repeatedly until it returns `Ok(None)`. The default
    /// calls [`decode`](Self::decode) and reports bytes left over as an
    /// `UnexpectedEof` error.
    fn decode_eof(&mut self, src: &mut BytesMut) -> Result<Option<Self::Item>, Self::Error> {
        match self.decode(src)? {
            Some(item) => Ok(Some(item)),
            None if src.is_empty() => Ok(None),
            None => Err(io::Error::new(io::ErrorKind::UnexpectedEof, "bytes remaining on stream").into()),
        }
    }
}

/// Writes items into an output buffer.
///
///  A framed writer calls [`encode`](Self::encode) to append each item to its write buffer
/// and writes the buffer out in batches. If `encode` fails, the writer
/// discards whatever it appended, so a failed item never reaches the wire.
pub trait Encoder<Item> {
    /// Errors produced by this encoder. I/O errors from the transport are
    /// converted into it.
    type Error: From<io::Error>;

    /// Appends `item` to `dst`.
    fn encode(&mut self, item: Item, dst: &mut BytesMut) -> Result<(), Self::Error>;
}
