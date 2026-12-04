//! Asynchronous synchronization primitives.
//!
//! Karmaio ships every primitive in two flavours with the same module names
//! and the same API:
//!
//! | Module | Thread safety | Use it for |
//! |--------|---------------|------------|
//! | [`shared`] | `Send + Sync`, built on atomics | Talking between runtimes, `spawn_blocking` work and plain threads |
//! | [`local`] | `!Send`, built on `Cell`/`RefCell` | Coordinating tasks on the same runtime |
//!
//! Karmaio runs one runtime per thread and shares nothing between them, so
//! most coordination happens between tasks on the same runtime. The
//! [`local`] primitives cover that case without paying for atomic operations.
//! Reach for [`shared`] when a value really has to cross threads: a waker
//! registered with a shared primitive wakes its task on whichever runtime owns
//! it.
//!
//! Switching flavours only changes the import path:
//!
//! ```ignore
//! use karmaio::sync::shared::{mpsc, Mutex};
//! // or
//! use karmaio::sync::local::{mpsc, Mutex};
//! ```
//!
//! Only the shared flavour has `blocking_*` methods, which let synchronous
//! code on other threads wait for a primitive.
//!
//! All primitives take part in [cooperative scheduling](crate::runtime::coop):
//! a task that keeps finding a channel or lock ready is periodically forced to
//! yield so its siblings can run.
//!
//! Waiting on a primitive is cancelled by dropping the future. Each method
//! documents whether it is cancel safe, meaning whether dropping it before
//! completion can lose a message or a place in a queue.
#![warn(clippy::undocumented_unsafe_blocks)]
#![allow(
    clippy::duplicate_mod,
    reason = "each primitive file is compiled once per flavour, see `primitives/modules.rs`"
)]

pub mod error;
pub mod local;
pub mod shared;

mod util;
