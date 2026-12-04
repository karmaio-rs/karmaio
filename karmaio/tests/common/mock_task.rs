// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

//! A future polled by hand with a waker that records wake-ups, for tests that
//! check exactly when a primitive wakes its waiters.

#![allow(dead_code, reason = "each test file uses a different part of this helper")]

use std::{
    future::Future,
    ops::{Deref, DerefMut},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

/// Wraps `future` so a test can poll it by hand.
pub fn spawn<T>(future: T) -> Spawn<T> {
    Spawn {
        future: Box::pin(future),
        waker: Arc::new(Flag::default()),
    }
}

/// A future polled by hand.
pub struct Spawn<T> {
    future: Pin<Box<T>>,
    waker: Arc<Flag>,
}

#[derive(Default)]
struct Flag(AtomicBool);

impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl<T> Spawn<T> {
    /// Calls `f` with a fresh context and the pinned future, clearing the wake flag first.
    pub fn enter<R>(&mut self, f: impl FnOnce(&mut Context<'_>, Pin<&mut T>) -> R) -> R {
        self.waker.0.store(false, Ordering::SeqCst);
        let waker = Waker::from(Arc::clone(&self.waker));
        let mut cx = Context::from_waker(&waker);
        f(&mut cx, self.future.as_mut())
    }

    /// Returns `true` if the future was woken since it was last polled or entered.
    pub fn is_woken(&self) -> bool {
        self.waker.0.load(Ordering::SeqCst)
    }

    /// Returns how many wakers for this task are alive, the test's own one included.
    pub fn waker_ref_count(&self) -> usize {
        Arc::strong_count(&self.waker)
    }
}

impl<T: Future> Spawn<T> {
    /// Polls the future once.
    pub fn poll(&mut self) -> Poll<T::Output> {
        self.enter(|cx, future| future.poll(cx))
    }
}

impl<T: Unpin> Deref for Spawn<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.future
    }
}

impl<T: Unpin> DerefMut for Spawn<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.future
    }
}

/// Asserts that a poll result is `Ready` and returns its value.
#[macro_export]
macro_rules! assert_ready {
    ($e:expr) => {
        match $e {
            std::task::Poll::Ready(value) => value,
            std::task::Poll::Pending => panic!("expected `Ready`, got `Pending`"),
        }
    };
}

/// Asserts that a poll result is `Ready(Ok(_))` and returns the value.
#[macro_export]
macro_rules! assert_ready_ok {
    ($e:expr) => {
        $crate::assert_ready!($e).expect("expected `Ok`")
    };
}

/// Asserts that a poll result is `Ready(Err(_))` and returns the error.
#[macro_export]
macro_rules! assert_ready_err {
    ($e:expr) => {
        match $crate::assert_ready!($e) {
            Ok(_) => panic!("expected `Err`, got `Ok`"),
            Err(error) => error,
        }
    };
}

/// Asserts that a poll result is `Pending`.
#[macro_export]
macro_rules! assert_pending {
    ($e:expr) => {
        if let std::task::Poll::Ready(_) = $e {
            panic!("expected `Pending`, got `Ready`");
        }
    };
}

/// Expands the test items once per sync flavour: in a `shared` module with
/// `sync` = `karmaio::sync::shared` and `Ptr` = `Arc`, and in a `local` module
/// with `sync` = `karmaio::sync::local` and `Ptr` = `Rc`.
#[macro_export]
macro_rules! flavor_tests {
    ($($item:item)*) => {
        mod shared {
            #![allow(unused_imports, reason = "not every test uses every import")]
            use super::*;
            use karmaio::sync::shared as sync;
            use std::sync::Arc as Ptr;
            $($item)*
        }

        mod local {
            #![allow(unused_imports, reason = "not every test uses every import")]
            use super::*;
            use karmaio::sync::local as sync;
            use std::rc::Rc as Ptr;
            $($item)*
        }
    };
}

/// Polls `future` once with a no-op waker, returning its output if it is ready.
pub fn now_or_never<F: Future>(future: F) -> Option<F::Output> {
    let mut cx = Context::from_waker(Waker::noop());
    match std::pin::pin!(future).poll(&mut cx) {
        Poll::Ready(output) => Some(output),
        Poll::Pending => None,
    }
}
