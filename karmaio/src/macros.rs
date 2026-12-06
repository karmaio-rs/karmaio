#[macro_use]
pub(crate) mod scoped_thread_local;

// Syscall helpers for the driver's operations. As with the driver, builds without every I/O feature leave some of
// them unused.
#[macro_use]
#[cfg_attr(not(all(feature = "fs", feature = "net", feature = "process")), allow(unused_macros))]
pub(crate) mod syscall;

#[cfg(feature = "macros")]
mod join;
#[cfg(feature = "macros")]
mod select;
#[cfg(feature = "macros")]
pub(crate) mod support;
