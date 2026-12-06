//! Framed protocols over completion-based transports.
//!
//! - [`Decoder`] turns bytes in a [`bytes::BytesMut`] into items, splitting
//!   payloads off without copying. Items may be parts of a message, so large
//!   bodies can be streamed as chunks.
//! - [`Encoder`] appends items to a [`bytes::BytesMut`].
//! - [`FramedRead`] is a [`Stream`] of decoded items, [`FramedWrite`] is a
//!   [`Sink`] of items to encode, and [`Framed`] is both over one connection.
//!
//! Underneath, the adapters are completion-native. Buffers move into each
//! operation and come back with its result, and every in-flight operation is
//! kept inside its adapter, so a dropped `next()` or `send()` loses nothing
//! and a pending read never blocks a write. Readers cap retained bytes and,
//! on Linux, wait through managed receives when idle.
//!
//! Provided codecs: [`LengthDelimitedCodec`], [`LinesCodec`] and
//! [`BytesCodec`].
//!
//! # Example
//!
//! ```
//! use bytes::Bytes;
//! use karmaio::stream::{Sink, Stream};
//! use karmaio::io::framed::{FramedRead, FramedWrite, LengthDelimitedCodec};
//!
//! karmaio::Runtime::new().unwrap().block_on(async {
//!     let mut writer = FramedWrite::new(Vec::new(), LengthDelimitedCodec::new());
//!     writer.feed(Bytes::from_static(b"hello")).await.unwrap();
//!     writer.send(Bytes::from_static(b"world")).await.unwrap();
//!     let wire = writer.try_into_parts().unwrap().io;
//!
//!     let wire: &'static [u8] = Box::leak(wire.into_boxed_slice());
//!     let mut reader = FramedRead::new(wire, LengthDelimitedCodec::new());
//!     assert_eq!(reader.next().await.unwrap().unwrap(), "hello");
//!     assert_eq!(reader.next().await.unwrap().unwrap(), "world");
//!     assert!(reader.next().await.is_none());
//! });
//! ```
//!
//! [`Stream`]: crate::stream::Stream
//! [`Sink`]: crate::stream::Sink

mod codec;
mod framed_read;
mod framed_rw;
mod framed_write;
mod length_delimited;
mod lines;
mod read_buf;

pub use codec::{Decoder, Encoder};
pub use framed_read::{FramedRead, FramedReadParts};
pub use framed_rw::Framed;
pub use framed_write::{FramedWrite, FramedWriteParts};
pub use length_delimited::{Builder as LengthDelimitedCodecBuilder, LengthDelimitedCodec};
pub use lines::{BytesCodec, LinesCodec, LinesCodecError};
