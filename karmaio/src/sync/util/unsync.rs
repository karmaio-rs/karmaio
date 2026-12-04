// Compiling one primitive against thread-safe and `Cell`-based building blocks
// follows the sync/unsync split of the `synchrony` crate used by compio
// (https://github.com/compio-rs/synchrony). No code is copied from it.

//! Single-threaded stand-ins for the thread-safe building blocks.
//!
//! Every primitive in [`sync::shared`](crate::sync::shared) is written against
//! a small set of thread-safe types: atomics, a lock, `Arc`, `AtomicWaker` and
//! cache padding. The [`sync::local`](crate::sync::local) flavour compiles the
//! same source against the types in this module instead. Each one has the API
//! of its thread-safe counterpart but uses `Cell`/`RefCell`, so it costs a
//! plain load or store and is `!Sync`.
//!
//! Memory orderings are accepted and ignored: with a single thread every
//! operation is trivially sequentially consistent.

use std::{
    cell::{Cell, Ref, RefCell, RefMut},
    fmt,
    ops::{Deref, DerefMut},
    sync::atomic::Ordering,
    task::Waker,
};

macro_rules! atomic_int {
    ($name:ident, $int:ty) => {
        #[doc = concat!("A `Cell`-based stand-in for [`std::sync::atomic::", stringify!($name), "`].")]
        #[derive(Default)]
        #[repr(transparent)]
        pub(crate) struct $name(Cell<$int>);

        #[allow(
            dead_code,
            reason = "mirrors the std atomic API; not every method is used by every primitive"
        )]
        impl $name {
            #[inline]
            pub(crate) const fn new(value: $int) -> Self {
                Self(Cell::new(value))
            }

            #[inline]
            pub(crate) fn load(&self, _: Ordering) -> $int {
                self.0.get()
            }

            #[inline]
            pub(crate) fn store(&self, value: $int, _: Ordering) {
                self.0.set(value);
            }

            #[inline]
            pub(crate) fn swap(&self, value: $int, _: Ordering) -> $int {
                self.0.replace(value)
            }

            #[inline]
            pub(crate) fn compare_exchange(
                &self,
                current: $int,
                new: $int,
                _: Ordering,
                _: Ordering,
            ) -> Result<$int, $int> {
                let actual = self.0.get();
                if actual == current {
                    self.0.set(new);
                    Ok(actual)
                } else {
                    Err(actual)
                }
            }

            #[inline]
            pub(crate) fn compare_exchange_weak(
                &self,
                current: $int,
                new: $int,
                success: Ordering,
                failure: Ordering,
            ) -> Result<$int, $int> {
                self.compare_exchange(current, new, success, failure)
            }

            #[inline]
            pub(crate) fn fetch_add(&self, value: $int, _: Ordering) -> $int {
                let old = self.0.get();
                self.0.set(old.wrapping_add(value));
                old
            }

            #[inline]
            pub(crate) fn fetch_sub(&self, value: $int, _: Ordering) -> $int {
                let old = self.0.get();
                self.0.set(old.wrapping_sub(value));
                old
            }

            #[inline]
            pub(crate) fn fetch_or(&self, value: $int, _: Ordering) -> $int {
                let old = self.0.get();
                self.0.set(old | value);
                old
            }

            #[inline]
            pub(crate) fn fetch_and(&self, value: $int, _: Ordering) -> $int {
                let old = self.0.get();
                self.0.set(old & value);
                old
            }

            #[inline]
            pub(crate) fn fetch_xor(&self, value: $int, _: Ordering) -> $int {
                let old = self.0.get();
                self.0.set(old ^ value);
                old
            }

            #[inline]
            pub(crate) fn get_mut(&mut self) -> &mut $int {
                self.0.get_mut()
            }

            #[inline]
            pub(crate) fn into_inner(self) -> $int {
                self.0.into_inner()
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(&self.0.get(), f)
            }
        }
    };
}

atomic_int!(AtomicUsize, usize);

/// A `Cell`-based stand-in for [`std::sync::atomic::AtomicBool`].
#[derive(Default)]
#[repr(transparent)]
pub(crate) struct AtomicBool(Cell<bool>);

#[allow(
    dead_code,
    reason = "mirrors the std atomic API; not every method is used by every primitive"
)]
impl AtomicBool {
    #[inline]
    pub(crate) const fn new(value: bool) -> Self {
        Self(Cell::new(value))
    }

    #[inline]
    pub(crate) fn load(&self, _: Ordering) -> bool {
        self.0.get()
    }

    #[inline]
    pub(crate) fn store(&self, value: bool, _: Ordering) {
        self.0.set(value);
    }

    #[inline]
    pub(crate) fn swap(&self, value: bool, _: Ordering) -> bool {
        self.0.replace(value)
    }

    #[inline]
    pub(crate) fn compare_exchange(&self, current: bool, new: bool, _: Ordering, _: Ordering) -> Result<bool, bool> {
        let actual = self.0.get();
        if actual == current {
            self.0.set(new);
            Ok(actual)
        } else {
            Err(actual)
        }
    }

    #[inline]
    pub(crate) fn fetch_or(&self, value: bool, _: Ordering) -> bool {
        self.0.replace(self.0.get() | value)
    }

    #[inline]
    pub(crate) fn fetch_and(&self, value: bool, _: Ordering) -> bool {
        self.0.replace(self.0.get() & value)
    }

    #[inline]
    pub(crate) fn get_mut(&mut self) -> &mut bool {
        self.0.get_mut()
    }
}

impl fmt::Debug for AtomicBool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0.get(), f)
    }
}

/// A `Cell`-based stand-in for [`std::sync::atomic::AtomicPtr`].
#[repr(transparent)]
pub(crate) struct AtomicPtr<T>(Cell<*mut T>);

#[allow(
    dead_code,
    reason = "mirrors the std atomic API; not every method is used by every primitive"
)]
impl<T> AtomicPtr<T> {
    #[inline]
    pub(crate) const fn new(value: *mut T) -> Self {
        Self(Cell::new(value))
    }

    #[inline]
    pub(crate) fn load(&self, _: Ordering) -> *mut T {
        self.0.get()
    }

    #[inline]
    pub(crate) fn store(&self, value: *mut T, _: Ordering) {
        self.0.set(value);
    }

    #[inline]
    pub(crate) fn swap(&self, value: *mut T, _: Ordering) -> *mut T {
        self.0.replace(value)
    }

    #[inline]
    pub(crate) fn compare_exchange(
        &self,
        current: *mut T,
        new: *mut T,
        _: Ordering,
        _: Ordering,
    ) -> Result<*mut T, *mut T> {
        let actual = self.0.get();
        if std::ptr::eq(actual, current) {
            self.0.set(new);
            Ok(actual)
        } else {
            Err(actual)
        }
    }

    #[inline]
    pub(crate) fn compare_exchange_weak(
        &self,
        current: *mut T,
        new: *mut T,
        success: Ordering,
        failure: Ordering,
    ) -> Result<*mut T, *mut T> {
        self.compare_exchange(current, new, success, failure)
    }

    #[inline]
    pub(crate) fn get_mut(&mut self) -> &mut *mut T {
        self.0.get_mut()
    }
}

impl<T> fmt::Debug for AtomicPtr<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Pointer::fmt(&self.0.get(), f)
    }
}

/// A `RefCell`-based stand-in for the poison-free [`Mutex`](super::Mutex).
///
/// The primitives never hold the lock across a call that can re-enter them
/// (wakers run after it is released), so a borrow conflict is a bug and
/// panics.
#[derive(Debug, Default)]
pub(crate) struct Mutex<T: ?Sized>(RefCell<T>);

/// Guard returned by [`Mutex::lock`].
pub(crate) type MutexGuard<'a, T> = RefMut<'a, T>;

impl<T> Mutex<T> {
    #[inline]
    pub(crate) const fn new(value: T) -> Self {
        Self(RefCell::new(value))
    }
}

impl<T: ?Sized> Mutex<T> {
    #[inline]
    #[track_caller]
    pub(crate) fn lock(&self) -> MutexGuard<'_, T> {
        self.0.borrow_mut()
    }
}

/// A `RefCell`-based stand-in for the poison-free [`RwLock`](super::RwLock).
///
/// Where the shared lock would deadlock (a write while a read guard is held
/// on the same thread), this one panics.
#[derive(Debug, Default)]
pub(crate) struct RwLock<T: ?Sized>(RefCell<T>);

/// Read guard returned by [`RwLock::read`].
pub(crate) type RwLockReadGuard<'a, T> = Ref<'a, T>;

impl<T> RwLock<T> {
    #[inline]
    pub(crate) const fn new(value: T) -> Self {
        Self(RefCell::new(value))
    }
}

impl<T: ?Sized> RwLock<T> {
    #[inline]
    #[track_caller]
    pub(crate) fn read(&self) -> RwLockReadGuard<'_, T> {
        self.0.borrow()
    }

    #[inline]
    #[track_caller]
    pub(crate) fn write(&self) -> RefMut<'_, T> {
        self.0.borrow_mut()
    }
}

/// A `Cell`-based stand-in for [`AtomicWaker`](super::AtomicWaker).
#[derive(Default)]
pub(crate) struct AtomicWaker(Cell<Option<Waker>>);

#[allow(
    dead_code,
    reason = "mirrors the shared AtomicWaker API; not every method is used by every primitive"
)]
impl AtomicWaker {
    #[inline]
    pub(crate) const fn new() -> Self {
        Self(Cell::new(None))
    }

    /// Stores a clone of `waker`, unless the stored waker already wakes the
    /// same task.
    pub(crate) fn register_by_ref(&self, waker: &Waker) {
        let current = self.0.take();
        let next = match current {
            Some(current) if current.will_wake(waker) => current,
            _ => waker.clone(),
        };
        self.0.set(Some(next));
    }

    /// Wakes and removes the stored waker, if any.
    pub(crate) fn wake(&self) {
        if let Some(waker) = self.take_waker() {
            waker.wake();
        }
    }

    /// Removes and returns the stored waker, if any.
    pub(crate) fn take_waker(&self) -> Option<Waker> {
        self.0.take()
    }
}

impl fmt::Debug for AtomicWaker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AtomicWaker")
    }
}

/// Stand-in for [`CachePadded`](super::CachePadded). Padding only prevents
/// false sharing between threads, so the local flavour adds none.
#[derive(Clone, Copy, Default, Debug, Hash, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct CachePadded<T>(T);

impl<T> CachePadded<T> {
    #[inline]
    pub(crate) const fn new(value: T) -> Self {
        Self(value)
    }
}

impl<T> Deref for CachePadded<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for CachePadded<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering::SeqCst;

    use super::*;

    #[test]
    fn atomics_follow_the_std_contract() {
        let n = AtomicUsize::new(5);
        assert_eq!(n.fetch_add(2, SeqCst), 5);
        assert_eq!(n.fetch_sub(1, SeqCst), 7);
        assert_eq!(n.compare_exchange(6, 9, SeqCst, SeqCst), Ok(6));
        assert_eq!(n.compare_exchange(6, 1, SeqCst, SeqCst), Err(9));
        assert_eq!(n.fetch_or(0b110, SeqCst), 9);
        assert_eq!(n.fetch_and(0b1, SeqCst), 0b1111);
        assert_eq!(n.swap(3, SeqCst), 1);
        assert_eq!(n.load(SeqCst), 3);

        let flag = AtomicBool::new(false);
        assert!(!flag.swap(true, SeqCst));
        assert_eq!(flag.compare_exchange(true, false, SeqCst, SeqCst), Ok(true));
    }

    #[test]
    #[should_panic]
    fn mutex_panics_instead_of_deadlocking_on_reentry() {
        let lock = Mutex::new(1);
        let _guard = lock.lock();
        let _second = lock.lock();
    }

    #[test]
    fn atomic_waker_keeps_an_equivalent_waker() {
        let waker = AtomicWaker::new();
        waker.register_by_ref(Waker::noop());
        waker.register_by_ref(Waker::noop());
        assert!(waker.take_waker().is_some());
        assert!(waker.take_waker().is_none());
        waker.wake();
    }
}
