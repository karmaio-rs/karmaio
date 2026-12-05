//! General-purpose readers, writers and copy helpers.

mod copy;
mod empty;
mod repeat;
mod stdio;
mod take;

pub use copy::{copy, copy_bidirectional, copy_bidirectional_with_sizes};
pub use empty::{Empty, empty};
pub use repeat::{Repeat, repeat};
pub use stdio::{Stderr, Stdin, Stdout, stderr, stdin, stdout};
pub use take::Take;

/// Buffer size used by the copy helpers when none is given.
const DEFAULT_BUF_SIZE: usize = 8 * 1024;
