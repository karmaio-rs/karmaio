// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

use super::Notify;

use super::flavor::AtomicBool;
use std::cell::UnsafeCell;

use std::error::Error;
use std::fmt;
use std::future::{Future, poll_fn};
use std::mem::MaybeUninit;
use std::ops::Drop;
use std::ptr;
use std::sync::atomic::Ordering;
use std::task::Poll;

// This file contains an implementation of an SetOnce. The value of SetOnce
// can only be modified once during initialization.
//
//  1. When `value_set` is false, the `value` is not initialized and wait()
//      future will keep on waiting.
//  2. When `value_set` is true, the wait() future completes, get() will return
//      Some(&T)
//
// Through shared access (`&SetOnce`), the value can only be set once, via
// set(); subsequent calls to set() will return a `SetOnceError`. As with any
// type, a caller with exclusive access (`&mut SetOnce`) can still mutate or
// replace the value directly, e.g. via get_mut().

/// A cell that can be written to only once, and that tasks can wait on until
/// it is.
///
/// A `SetOnce` is inspired by Python's [`asyncio.Event`] type: tasks can
/// `wait` until another task `set`s the value.
///
/// # Example
///
/// ```
#[doc = concat!(" use karmaio::sync::", flavor_name!(), "::SetOnce;")]
#[doc = concat!(" use ", doc_ptr_path!(), ";")]
///
/// # karmaio::Runtime::new().unwrap().block_on(async {
#[doc = concat!(" let once = ", doc_ptr!(), "::new(SetOnce::new());")]
///
/// // Wait inside a task until the value is set.
#[doc = concat!(" let waiter = ", doc_ptr!(), "::clone(&once);")]
/// let handle = karmaio::runtime::spawn_local(async move {
///     assert_eq!(*waiter.wait().await, 20);
/// });
///
/// once.set(20).unwrap();
/// handle.await.unwrap();
///
/// // Later calls to `set` fail.
/// assert!(once.set(30).is_err());
/// assert_eq!(once.get(), Some(&20));
/// # });
/// ```
///
/// [`asyncio.Event`]: https://docs.python.org/3/library/asyncio-sync.html#asyncio.Event
pub struct SetOnce<T> {
    value_set: AtomicBool,
    value: UnsafeCell<MaybeUninit<T>>,
    notify: Notify,
}

impl<T> Default for SetOnce<T> {
    fn default() -> SetOnce<T> {
        SetOnce::new()
    }
}

impl<T: fmt::Debug> fmt::Debug for SetOnce<T> {
    fn fmt(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt.debug_struct("SetOnce").field("value", &self.get()).finish()
    }
}

impl<T: Clone> Clone for SetOnce<T> {
    fn clone(&self) -> SetOnce<T> {
        self.get().cloned().map_or_else(SetOnce::new, SetOnce::from)
    }
}

impl<T: PartialEq> PartialEq for SetOnce<T> {
    fn eq(&self, other: &SetOnce<T>) -> bool {
        self.get() == other.get()
    }
}

impl<T: Eq> Eq for SetOnce<T> {}

impl<T> Drop for SetOnce<T> {
    fn drop(&mut self) {
        // TODO: Use get_mut()
        if self.value_set.load(Ordering::Relaxed) {
            // SAFETY: If the value_set is true, then the value is initialized
            // then there is a value to be dropped and this is safe
            unsafe { ptr::drop_in_place(self.value.get() as *mut T) }
        }
    }
}

impl<T> From<T> for SetOnce<T> {
    fn from(value: T) -> Self {
        SetOnce {
            value_set: AtomicBool::new(true),
            value: UnsafeCell::new(MaybeUninit::new(value)),
            notify: Notify::new(),
        }
    }
}

impl<T> SetOnce<T> {
    /// Creates a new empty `SetOnce` instance.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            value_set: AtomicBool::new(false),
            value: UnsafeCell::new(MaybeUninit::uninit()),
            notify: Notify::new(),
        }
    }

    /// Creates a new `SetOnce` that contains the provided value.
    ///
    #[doc = concat!(" The constructor is `const`, so the cell can live in ", doc_static_where!(), ":")]
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::SetOnce;")]
    ///
    #[doc = doc_static!("ONCE", "SetOnce<u32>", "SetOnce::new_with(1)")]
    /// ```
    #[must_use]
    pub const fn new_with(value: T) -> Self {
        Self {
            value_set: AtomicBool::new(true),
            value: UnsafeCell::new(MaybeUninit::new(value)),
            notify: Notify::new(),
        }
    }

    /// Returns `true` if the `SetOnce` currently contains a value, and `false`
    /// otherwise.
    pub fn initialized(&self) -> bool {
        // Using acquire ordering so we're able to read/catch any writes that
        // are done with `Ordering::Release`
        self.value_set.load(Ordering::Acquire)
    }

    /// # Safety
    ///
    /// The cell must not be empty.
    unsafe fn get_unchecked(&self) -> &T {
        // SAFETY: The caller guarantees the cell is initialized, and the value is never written again through
        // `&self`.
        unsafe { &*(*self.value.get()).as_ptr() }
    }

    /// # Safety
    ///
    /// The cell must not be empty.
    unsafe fn get_unchecked_mut(&mut self) -> &mut T {
        // SAFETY:
        //
        // 1. The caller guarantees that the SetOnce is initialized.
        // 2. The `&mut self` guarantees that there are no other references to the value.
        unsafe { &mut *(*self.value.get()).as_mut_ptr() }
    }

    /// Returns a reference to the value currently stored in the `SetOnce`, or
    /// `None` if the `SetOnce` is empty.
    pub fn get(&self) -> Option<&T> {
        if self.initialized() {
            // SAFETY: the SetOnce is initialized, so we can safely
            // call get_unchecked and return the value
            Some(unsafe { self.get_unchecked() })
        } else {
            None
        }
    }

    /// Returns a mutable reference to the value currently stored in the
    /// `SetOnce`, or `None` if the `SetOnce` is empty.
    ///
    /// Since this call borrows the `SetOnce` mutably, it is safe to mutate the
    /// value inside the `SetOnce` — the mutable borrow statically guarantees
    /// no other references exist.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::SetOnce;")]
    ///
    /// let mut cell: SetOnce<u32> = SetOnce::new();
    /// assert_eq!(cell.get_mut(), None);
    ///
    /// cell.set(5).unwrap();
    /// *cell.get_mut().unwrap() += 1;
    ///
    /// assert_eq!(cell.get(), Some(&6));
    /// ```
    pub fn get_mut(&mut self) -> Option<&mut T> {
        // Exclusive access makes a relaxed load sufficient.
        if self.value_set.load(Ordering::Relaxed) {
            // SAFETY: we just checked that the SetOnce is initialized.
            Some(unsafe { self.get_unchecked_mut() })
        } else {
            None
        }
    }

    /// Sets the value of the `SetOnce` to the given value if the `SetOnce` is
    /// empty.
    ///
    /// If the `SetOnce` already has a value, this call will fail with an
    /// [`SetOnceError`].
    ///
    /// [`SetOnceError`]: super::SetOnceError
    pub fn set(&self, value: T) -> Result<(), SetOnceError<T>> {
        if self.initialized() {
            return Err(SetOnceError(value));
        }

        // SAFETY: lock notify to ensure only one caller of set
        // can run at a time.
        let guard = self.notify.lock_waiter_list();

        if self.initialized() {
            return Err(SetOnceError(value));
        }

        // SAFETY: We have locked the mutex and checked if the value is
        // initialized or not, so we can safely write to the value
        unsafe {
            (*self.value.get()).as_mut_ptr().write(value);
        }

        // Using release ordering so any threads that read a true from this
        // atomic is able to read the value we just stored.
        self.value_set.store(true, Ordering::Release);

        // notify the waiting wakers that the value is set
        guard.notify_waiters();

        Ok(())
    }

    /// Takes the value from the cell, destroying the cell in the process.
    /// Returns `None` if the cell is empty.
    pub fn into_inner(self) -> Option<T> {
        // TODO: Use get_mut()
        let value_set = self.value_set.load(Ordering::Relaxed);

        if value_set {
            // Since we have taken ownership of self, its drop implementation
            // will be called by the end of this function, to prevent a double
            // free we will set the value_set to false so that the drop
            // implementation does not try to drop the value again.
            self.value_set.store(false, Ordering::Relaxed);

            // SAFETY: The SetOnce is currently initialized, we can assume the
            // value is initialized and return that, when we return the value
            // we give the drop handler to the return scope.
            Some(unsafe { ptr::read(self.value.get()).assume_init() })
        } else {
            None
        }
    }

    /// Waits until the value is set.
    ///
    /// If the `SetOnce` is already initialized, it will return the value
    /// immediately.
    ///
    /// # Cancel safety
    ///
    /// This method is cancel safe.
    pub async fn wait(&self) -> &T {
        loop {
            if let Some(val) = self.get() {
                return val;
            }

            let mut notify_fut = std::pin::pin!(self.notify.notified());

            poll_fn(|cx| {
                // Register under the notify's internal lock.
                let ret = notify_fut.as_mut().poll(cx);
                if self.value_set.load(Ordering::Relaxed) {
                    return Poll::Ready(());
                }
                ret
            })
            .await;
        }
    }
}

shared_only! {
    // SAFETY: Since `get` gives us access to immutable references of the SetOnce, SetOnce
    // can only be Sync if T is Sync, otherwise SetOnce would allow sharing
    // references of !Sync values across threads. We need T to be Send in order for
    // SetOnce to by Sync because we can use `set` on `&SetOnce<T>` to send values
    // (of type T) across threads.
    unsafe impl<T: Sync + Send> Sync for SetOnce<T> {}
}

shared_only! {
    // SAFETY: Access to SetOnce's value is guarded by the Atomic boolean flag
    // and atomic operations on `value_set`, so as long as T itself is Send
    // it's safe to send it to another thread
    unsafe impl<T: Send> Send for SetOnce<T> {}
}

/// Error that can be returned from [`SetOnce::set`].
///
/// This error means that the `SetOnce` was already initialized when
/// set was called
///
/// [`SetOnce::set`]: super::SetOnce::set
#[derive(Debug, PartialEq, Eq)]
pub struct SetOnceError<T>(pub T);

impl<T> fmt::Display for SetOnceError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SetOnceError")
    }
}

impl<T: fmt::Debug> Error for SetOnceError<T> {}
