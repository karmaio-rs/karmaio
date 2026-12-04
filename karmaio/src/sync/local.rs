//! Single-threaded synchronization primitives.
//!
//! These types coordinate tasks running on the same runtime. They use `Cell`,
//! `RefCell` and `Rc` instead of atomics, locks and `Arc`, so they are cheaper
//! than their [`shared`](super::shared) counterparts. Each type is compiled
//! from the same source as its shared counterpart, so the two have the same
//! API and behaviour, except that only the shared flavour has `blocking_*`
//! methods.
//!
//! None of these types are `Sync`, and channel handles, owned permits and
//! owned guards hold an `Rc`, so they are not `Send` either. The compiler
//! rejects any attempt to share them with another thread.
//!
//! ```compile_fail
//! fn assert_sync<T: Sync>() {}
//! assert_sync::<karmaio::sync::local::Mutex<i32>>();
//! ```
//!
//! ```compile_fail
//! fn assert_send<T: Send>() {}
//! assert_send::<karmaio::sync::local::mpsc::Sender<i32>>();
//! ```

/// The flavour name used in documentation examples.
macro_rules! flavor_name {
    () => {
        "local"
    };
}

/// The shared pointer type used in documentation examples.
macro_rules! doc_ptr {
    () => {
        "Rc"
    };
}

/// The path of [`doc_ptr`] used in documentation examples.
macro_rules! doc_ptr_path {
    () => {
        "std::rc::Rc"
    };
}

/// Items that only exist in the thread-safe flavour: `Send`/`Sync` impls and
/// `blocking_*` methods.
macro_rules! doc_static_where {
    () => {
        "a `thread_local!` with a `const` initializer (local types are not `Sync`, so not in a `static`)"
    };
}

/// A documentation example line that declares `$name: $ty` from the `const`
/// expression `$init` with static storage.
macro_rules! doc_static {
    ($name:literal, $ty:literal, $init:literal) => {
        concat!(" thread_local!(static ", $name, ": ", $ty, " = const { ", $init, " });")
    };
}

/// Items that only exist in the thread-safe flavour: `Send`/`Sync` impls and
/// `blocking_*` methods. They expand to nothing here.
macro_rules! shared_only {
    ($($item:item)*) => {};
}

/// `Cell`-based building blocks the primitives are written against.
mod flavor {
    pub(crate) use std::rc::Rc as Shared;

    pub(crate) use crate::sync::util::unsync::{
        AtomicBool, AtomicPtr, AtomicUsize, AtomicWaker, CachePadded, Mutex, MutexGuard, RwLock, RwLockReadGuard,
    };
}

include!("primitives/modules.rs");
