//! Asynchronous networking primitives.
//!
//! This module contains [TCP](tcp), [UDP](udp) and, on Unix,
//! [Unix domain socket](unix) types, plus the [`split`] helpers that divide a
//! stream into independently usable read and write halves.

/// Borrowed and owned read and write halves of a stream.
pub mod split;
/// TCP listeners, sockets and streams.
pub mod tcp;
/// UDP sockets.
pub mod udp;
/// Unix domain socket listeners, sockets and streams.
#[cfg(unix)]
pub mod unix;
