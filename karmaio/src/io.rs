//! Completion-based asynchronous I/O traits and utilities.
//!
//! Operations take ownership of their buffers and return them on completion,
//! allowing platform drivers to retain stable memory across asynchronous I/O.
//! Ordinary I/O methods remain the only operation verbs. Opt into eager
//! cancellation by wrapping the future that submits the operation with
//! [`crate::runtime::FutureExt::with_cancellation`] and a token from
//! [`crate::runtime::CancellationSource`].
//! Wrap before the operation's first poll; cancellation scopes affect karmaio
//! I/O submissions, not arbitrary futures or independently spawned tasks.

mod buffer;
#[cfg(feature = "bytes")]
#[cfg_attr(docsrs, doc(cfg(feature = "bytes")))]
pub mod framed;
mod op_slot;
mod read;
mod sink;
mod split;
pub mod stream;
mod util;
mod write;

#[cfg(all(target_os = "linux", feature = "net"))]
#[cfg_attr(docsrs, doc(cfg(all(target_os = "linux", feature = "net"))))]
pub use read::ManagedReader;
pub use read::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadAt, AsyncReadAtExt, AsyncReadExt, AsyncReadManaged,
    AsyncReadMulti, BufReader,
};
pub use sink::{Sink, SinkExt};
pub use split::{IntoOwnedSplit, ReuniteError, ReuniteErrorKind, ReuniteOwned};
pub use stream::{Stream, StreamExt};
#[cfg(feature = "stream")]
#[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
pub use util::StreamReader;
pub use util::{
    Chain, Delimited, Empty, Lines, Repeat, Stderr, Stdin, Stdout, Take, copy, copy_bidirectional,
    copy_bidirectional_with_sizes, empty, repeat, stderr, stdin, stdout,
};
pub use write::{AsyncWrite, AsyncWriteAt, AsyncWriteAtExt, AsyncWriteExt, BufWriter};
