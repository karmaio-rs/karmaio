//! Thread-safe (`Send + Sync`) synchronization primitives.
//!
//! These types can be shared across threads and across runtimes. A task
//! waiting on a shared primitive is woken on the runtime that owns it, so a
//! channel can carry messages from one runtime's tasks to another's.
//!
//! The implementations are adapted from Tokio's `tokio::sync`. For tasks that
//! only coordinate with each other on one runtime, prefer the cheaper
//! [`local`](super::local) primitives, which have the same API.
//!
//! Only this flavour has `blocking_*` methods, which let synchronous code on
//! other threads wait for a primitive. Calling them on a runtime thread
//! panics.

/// The flavour name used in documentation examples.
macro_rules! flavor_name {
    () => {
        "shared"
    };
}

/// The shared pointer type used in documentation examples.
macro_rules! doc_ptr {
    () => {
        "Arc"
    };
}

/// The path of [`doc_ptr`] used in documentation examples.
macro_rules! doc_ptr_path {
    () => {
        "std::sync::Arc"
    };
}

/// Where a value built by a `const` constructor can live, for documentation.
macro_rules! doc_static_where {
    () => {
        "a `static`"
    };
}

/// A documentation example line that declares `$name: $ty` from the `const`
/// expression `$init` with static storage.
macro_rules! doc_static {
    ($name:literal, $ty:literal, $init:literal) => {
        concat!(" static ", $name, ": ", $ty, " = ", $init, ";")
    };
}

/// Items that only exist in the thread-safe flavour: `Send`/`Sync` impls and
/// `blocking_*` methods.
macro_rules! shared_only {
    ($($item:item)*) => { $($item)* };
}

/// Thread-safe building blocks the primitives are written against.
mod flavor {
    pub(crate) use std::sync::{
        Arc as Shared, MutexGuard, RwLockReadGuard,
        atomic::{AtomicBool, AtomicPtr, AtomicUsize},
    };

    pub(crate) use crate::sync::util::{AtomicWaker, CachePadded, Mutex, RwLock};
}

include!("primitives/modules.rs");
