//! General-purpose readers, writers and copy helpers.

mod chain;
mod copy;
mod empty;
mod lines;
mod repeat;
mod stdio;
#[cfg(feature = "stream")]
mod stream_reader;
mod take;

pub use chain::Chain;
pub use copy::{copy, copy_bidirectional, copy_bidirectional_with_sizes};
pub use empty::{Empty, empty};
pub use lines::{Delimited, Lines};
pub use repeat::{Repeat, repeat};
pub use stdio::{Stderr, Stdin, Stdout, stderr, stdin, stdout};
#[cfg(feature = "stream")]
pub use stream_reader::StreamReader;
pub use take::Take;

/// Buffer size used by the copy helpers when none is given.
const DEFAULT_BUF_SIZE: usize = 8 * 1024;
