// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

use std::{cell::UnsafeCell, marker, marker::PhantomData};

use super::{TryLockError, batch_semaphore::Semaphore, flavor, flavor::Shared};
use crate::sync::error::TryAcquireError;

#[path = "rwlock/owned_read_guard.rs"]
mod owned_read_guard;
#[path = "rwlock/owned_write_guard.rs"]
mod owned_write_guard;
#[path = "rwlock/owned_write_guard_mapped.rs"]
mod owned_write_guard_mapped;
#[path = "rwlock/read_guard.rs"]
mod read_guard;
#[path = "rwlock/write_guard.rs"]
mod write_guard;
#[path = "rwlock/write_guard_mapped.rs"]
mod write_guard_mapped;

pub use self::{
    owned_read_guard::OwnedRwLockReadGuard, owned_write_guard::OwnedRwLockWriteGuard,
    owned_write_guard_mapped::OwnedRwLockMappedWriteGuard, read_guard::RwLockReadGuard, write_guard::RwLockWriteGuard,
    write_guard_mapped::RwLockMappedWriteGuard,
};

const MAX_READS: u32 = u32::MAX >> 3;

/// An asynchronous reader-writer lock.
///
/// This type of lock allows a number of readers or at most one writer at any
/// point in time. The write portion of this lock typically allows modification
/// of the underlying data (exclusive access) and the read portion of this lock
/// typically allows for read-only access (shared access).
///
/// In comparison, a [`Mutex`] does not distinguish between readers or writers
/// that acquire the lock, therefore causing any tasks waiting for the lock to
/// become available to yield. An `RwLock` will allow any number of readers to
/// acquire the lock as long as a writer is not holding the lock.
///
/// The priority policy of this read-write lock is _fair_ (or
/// [_write-preferring_]), in order to ensure that readers cannot starve
/// writers. Fairness is ensured using a first-in, first-out queue for the tasks
/// awaiting the lock; a read lock will not be given out until all write lock
/// requests that were queued before it have been acquired and released. This is
/// in contrast to the Rust standard library's `std::sync::RwLock`, where the
/// priority policy is dependent on the operating system's implementation.
///
/// The type parameter `T` represents the data that this lock protects. It is
/// required that `T` satisfies [`Send`] to be shared across threads. The RAII guards
/// returned from the locking methods implement [`Deref`](trait@std::ops::Deref)
/// (and [`DerefMut`](trait@std::ops::DerefMut)
/// for the `write` methods) to allow access to the content of the lock.
///
/// # Examples
///
/// ```
#[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
///
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// let lock = RwLock::new(5);
///
/// // many reader locks can be held at once
/// {
///     let r1 = lock.read().await;
///     let r2 = lock.read().await;
///     assert_eq!(*r1, 5);
///     assert_eq!(*r2, 5);
/// } // read locks are dropped at this point
///
/// // only one write lock may be held, however
/// {
///     let mut w = lock.write().await;
///     *w += 1;
///     assert_eq!(*w, 6);
/// } // write lock is dropped here
/// # });
/// ```
///
/// [`Mutex`]: struct@super::Mutex
/// [`RwLock`]: struct@RwLock
/// [`RwLockReadGuard`]: struct@RwLockReadGuard
/// [`RwLockWriteGuard`]: struct@RwLockWriteGuard
/// [`Send`]: trait@std::marker::Send
/// [_write-preferring_]: https://en.wikipedia.org/wiki/Readers%E2%80%93writer_lock#Priority_policies
pub struct RwLock<T: ?Sized> {
    // maximum number of concurrent readers
    mr: u32,

    //semaphore to coordinate read and write access to T
    s: Semaphore,

    //inner data T
    c: UnsafeCell<T>,
}

shared_only! {
    // SAFETY: As long as T: Send + Sync, it's fine to send and share RwLock<T> between threads.
    // If T were not Send, sending and sharing a RwLock<T> would be bad, since you can access T through
    // RwLock<T>.
    unsafe impl<T> Send for RwLock<T> where T: ?Sized + Send {}
    // SAFETY: Same reader and writer rules as `std::sync::RwLock`, so the same bounds as its std type.
    unsafe impl<T> Sync for RwLock<T> where T: ?Sized + Send + Sync {}
    // SAFETY: These impls need to be explicit since we're storing a raw pointer. Stores a raw pointer to `T`, so if `T` is `Sync`, the lock guard over
    // `T` is `Send`.
    unsafe impl<T> Send for RwLockReadGuard<'_, T> where T: ?Sized + Sync {}
    // SAFETY: Same reader and writer rules as `std::sync::RwLock`, so the same bounds as its std type.
    unsafe impl<T> Sync for RwLockReadGuard<'_, T> where T: ?Sized + Send + Sync {}
    // SAFETY: T is required to be `Send` because an OwnedRwLockReadGuard can be used to drop the value held in
    // the RwLock, unlike RwLockReadGuard.
    unsafe impl<T, U> Send for OwnedRwLockReadGuard<T, U>
    where
        T: ?Sized + Send + Sync,
        U: ?Sized + Sync,
    {
    }
    // SAFETY: Same reader and writer rules as `std::sync::RwLock`, so the same bounds as its std type.
    unsafe impl<T, U> Sync for OwnedRwLockReadGuard<T, U>
    where
        T: ?Sized + Send + Sync,
        U: ?Sized + Send + Sync,
    {
    }
    // SAFETY: Same reader and writer rules as `std::sync::RwLock`, so the same bounds as its std type.
    unsafe impl<T> Sync for RwLockWriteGuard<'_, T> where T: ?Sized + Send + Sync {}
    // SAFETY: Same reader and writer rules as `std::sync::RwLock`, so the same bounds as its std type.
    unsafe impl<T> Sync for OwnedRwLockWriteGuard<T> where T: ?Sized + Send + Sync {}
    // SAFETY: Same reader and writer rules as `std::sync::RwLock`, so the same bounds as its std type.
    unsafe impl<T> Sync for RwLockMappedWriteGuard<'_, T> where T: ?Sized + Send + Sync {}
    // SAFETY: Same reader and writer rules as `std::sync::RwLock`, so the same bounds as its std type.
    unsafe impl<T, U> Sync for OwnedRwLockMappedWriteGuard<T, U>
    where
        T: ?Sized + Send + Sync,
        U: ?Sized + Send + Sync,
    {
    }
    // SAFETY: Stores a raw pointer to `T`, so if `T` is `Sync`, the lock guard over
    // `T` is `Send` - but since this is also provides mutable access, we need to
    // make sure that `T` is `Send` since its value can be sent across thread
    // boundaries.
    unsafe impl<T> Send for RwLockWriteGuard<'_, T> where T: ?Sized + Send + Sync {}
    // SAFETY: Same reader and writer rules as `std::sync::RwLock`, so the same bounds as its std type.
    unsafe impl<T> Send for OwnedRwLockWriteGuard<T> where T: ?Sized + Send + Sync {}
    // SAFETY: Same reader and writer rules as `std::sync::RwLock`, so the same bounds as its std type.
    unsafe impl<T> Send for RwLockMappedWriteGuard<'_, T> where T: ?Sized + Send + Sync {}
    // SAFETY: Same reader and writer rules as `std::sync::RwLock`, so the same bounds as its std type.
    unsafe impl<T, U> Send for OwnedRwLockMappedWriteGuard<T, U>
    where
        T: ?Sized + Send + Sync,
        U: ?Sized + Send + Sync,
    {
    }
}

impl<T: ?Sized> RwLock<T> {
    /// Creates a new instance of an `RwLock<T>` which is unlocked.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
    ///
    /// let lock = RwLock::new(5);
    /// ```
    #[must_use]
    pub const fn new(value: T) -> RwLock<T>
    where
        T: Sized,
    {
        RwLock {
            mr: MAX_READS,
            c: UnsafeCell::new(value),
            s: Semaphore::new(MAX_READS as usize),
        }
    }

    /// Creates a new instance of an `RwLock<T>` which is unlocked
    /// and allows a maximum of `max_reads` concurrent readers.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
    ///
    /// let lock = RwLock::with_max_readers(5, 1024);
    /// ```
    ///
    /// # Panics
    ///
    /// Panics if `max_reads` is `0` or is bigger than `u32::MAX >> 3`.
    #[track_caller]
    #[must_use]
    pub const fn with_max_readers(value: T, max_reads: u32) -> RwLock<T>
    where
        T: Sized,
    {
        assert!(max_reads != 0, "a RwLock may not be created with 0 readers");
        assert!(
            max_reads <= MAX_READS,
            "a RwLock may not be created with more than `MAX_READS` readers"
        );

        RwLock {
            mr: max_reads,
            c: UnsafeCell::new(value),
            s: Semaphore::new(max_reads as usize),
        }
    }

    /// Locks this `RwLock` with shared read access, causing the current task
    /// to yield until the lock has been acquired.
    ///
    /// The calling task will yield until there are no writers which hold the
    /// lock. There may be other readers inside the lock when the task resumes.
    ///
    /// Note that under the priority policy of [`RwLock`], read locks are not
    /// granted until prior write locks, to prevent starvation. Therefore
    /// deadlock may occur if a read lock is held by the current task, a write
    /// lock attempt is made, and then a subsequent read lock attempt is made
    /// by the current task.
    ///
    /// Returns an RAII guard which will drop this read access of the `RwLock`
    /// when dropped.
    ///
    /// # Cancel safety
    ///
    /// This method uses a queue to fairly distribute locks in the order they
    /// were requested. Cancelling a call to `read` makes you lose your place in
    /// the queue.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let lock = ", doc_ptr!(), "::new(RwLock::new(1));")]
    /// let c_lock = lock.clone();
    ///
    /// let n = lock.read().await;
    /// assert_eq!(*n, 1);
    ///
    /// karmaio::runtime::spawn_local(async move {
    ///     // While main has an active read lock, we acquire one too.
    ///     let r = c_lock.read().await;
    ///     assert_eq!(*r, 1);
    /// }).await.expect("The spawned task has panicked");
    ///
    /// // Drop the guard after the spawned task finishes.
    /// drop(n);
    /// # });
    /// ```
    pub async fn read(&self) -> RwLockReadGuard<'_, T> {
        let acquire_fut = async {
            self.s.acquire(1).await.unwrap_or_else(|_| {
                // The semaphore was closed. but, we never explicitly close it, and we have a
                // handle to it through the Arc, which means that this can never happen.
                unreachable!()
            });

            RwLockReadGuard {
                s: &self.s,
                data: self.c.get(),
                marker: PhantomData,
            }
        };

        #[allow(clippy::let_and_return)] // this lint triggers when disabling tracing
        let guard = acquire_fut.await;

        guard
    }

    /// Locks this `RwLock` with shared read access, causing the current task
    /// to yield until the lock has been acquired.
    ///
    /// The calling task will yield until there are no writers which hold the
    /// lock. There may be other readers inside the lock when the task resumes.
    ///
    /// This method is identical to [`RwLock::read`], except that the returned
    #[doc = concat!(" guard references the `RwLock` with an `", doc_ptr!(), "` rather than by borrowing")]
    #[doc = concat!(" it. Therefore, the `RwLock` must be wrapped in an `", doc_ptr!(), "` to call this")]
    /// method, and the guard will live for the `'static` lifetime, as it keeps
    #[doc = concat!(" the `RwLock` alive by holding an `", doc_ptr!(), "`.")]
    ///
    /// Note that under the priority policy of [`RwLock`], read locks are not
    /// granted until prior write locks, to prevent starvation. Therefore
    /// deadlock may occur if a read lock is held by the current task, a write
    /// lock attempt is made, and then a subsequent read lock attempt is made
    /// by the current task.
    ///
    /// Returns an RAII guard which will drop this read access of the `RwLock`
    /// when dropped.
    ///
    /// # Cancel safety
    ///
    /// This method uses a queue to fairly distribute locks in the order they
    /// were requested. Cancelling a call to `read_owned` makes you lose your
    /// place in the queue.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let lock = ", doc_ptr!(), "::new(RwLock::new(1));")]
    /// let c_lock = lock.clone();
    ///
    /// let n = lock.read_owned().await;
    /// assert_eq!(*n, 1);
    ///
    /// karmaio::runtime::spawn_local(async move {
    ///     // While main has an active read lock, we acquire one too.
    ///     let r = c_lock.read_owned().await;
    ///     assert_eq!(*r, 1);
    /// }).await.expect("The spawned task has panicked");
    ///
    /// // Drop the guard after the spawned task finishes.
    /// drop(n);
    /// # });
    /// ```
    pub async fn read_owned(self: Shared<Self>) -> OwnedRwLockReadGuard<T> {
        let acquire_fut = async {
            self.s.acquire(1).await.unwrap_or_else(|_| {
                // The semaphore was closed. but, we never explicitly close it, and we have a
                // handle to it through the Arc, which means that this can never happen.
                unreachable!()
            });

            OwnedRwLockReadGuard {
                data: self.c.get(),
                lock: self,
                _p: PhantomData,
            }
        };

        #[allow(clippy::let_and_return)] // this lint triggers when disabling tracing
        let guard = acquire_fut.await;

        guard
    }

    /// Attempts to acquire this `RwLock` with shared read access.
    ///
    /// If the access couldn't be acquired immediately, returns [`TryLockError`].
    /// Otherwise, an RAII guard is returned which will release read access
    /// when dropped.
    ///
    /// [`TryLockError`]: TryLockError
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let lock = ", doc_ptr!(), "::new(RwLock::new(1));")]
    /// let c_lock = lock.clone();
    ///
    /// let v = lock.try_read().unwrap();
    /// assert_eq!(*v, 1);
    ///
    /// karmaio::runtime::spawn_local(async move {
    ///     // While main has an active read lock, we acquire one too.
    ///     let n = c_lock.read().await;
    ///     assert_eq!(*n, 1);
    /// }).await.expect("The spawned task has panicked");
    ///
    /// // Drop the guard when spawned task finishes.
    /// drop(v);
    /// # });
    /// ```
    pub fn try_read(&self) -> Result<RwLockReadGuard<'_, T>, TryLockError> {
        match self.s.try_acquire(1) {
            Ok(permit) => permit,
            Err(TryAcquireError::NoPermits) => return Err(TryLockError::new()),
            Err(TryAcquireError::Closed) => unreachable!(),
        }

        let guard = RwLockReadGuard {
            s: &self.s,
            data: self.c.get(),
            marker: marker::PhantomData,
        };

        Ok(guard)
    }

    /// Attempts to acquire this `RwLock` with shared read access.
    ///
    /// If the access couldn't be acquired immediately, returns [`TryLockError`].
    /// Otherwise, an RAII guard is returned which will release read access
    /// when dropped.
    ///
    /// This method is identical to [`RwLock::try_read`], except that the
    #[doc = concat!(" returned guard references the `RwLock` with an `", doc_ptr!(), "` rather than by")]
    #[doc = concat!(" borrowing it. Therefore, the `RwLock` must be wrapped in an `", doc_ptr!(), "` to")]
    /// call this method, and the guard will live for the `'static` lifetime,
    #[doc = concat!(" as it keeps the `RwLock` alive by holding an `", doc_ptr!(), "`.")]
    ///
    /// [`TryLockError`]: TryLockError
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let lock = ", doc_ptr!(), "::new(RwLock::new(1));")]
    /// let c_lock = lock.clone();
    ///
    /// let v = lock.try_read_owned().unwrap();
    /// assert_eq!(*v, 1);
    ///
    /// karmaio::runtime::spawn_local(async move {
    ///     // While main has an active read lock, we acquire one too.
    ///     let n = c_lock.read_owned().await;
    ///     assert_eq!(*n, 1);
    /// }).await.expect("The spawned task has panicked");
    ///
    /// // Drop the guard when spawned task finishes.
    /// drop(v);
    /// # });
    /// ```
    pub fn try_read_owned(self: Shared<Self>) -> Result<OwnedRwLockReadGuard<T>, TryLockError> {
        match self.s.try_acquire(1) {
            Ok(permit) => permit,
            Err(TryAcquireError::NoPermits) => return Err(TryLockError::new()),
            Err(TryAcquireError::Closed) => unreachable!(),
        }

        let guard = OwnedRwLockReadGuard {
            data: self.c.get(),
            lock: self,
            _p: PhantomData,
        };

        Ok(guard)
    }

    /// Locks this `RwLock` with exclusive write access, causing the current
    /// task to yield until the lock has been acquired.
    ///
    /// The calling task will yield while other writers or readers currently
    /// have access to the lock.
    ///
    /// Returns an RAII guard which will drop the write access of this `RwLock`
    /// when dropped.
    ///
    /// # Cancel safety
    ///
    /// This method uses a queue to fairly distribute locks in the order they
    /// were requested. Cancelling a call to `write` makes you lose your place
    /// in the queue.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    /// let lock = RwLock::new(1);
    ///
    /// let mut n = lock.write().await;
    /// *n = 2;
    /// # });
    /// ```
    pub async fn write(&self) -> RwLockWriteGuard<'_, T> {
        let acquire_fut = async {
            debug_assert_ne!(self.mr, 0);
            self.s.acquire(self.mr as usize).await.unwrap_or_else(|_| {
                // The semaphore was closed. but, we never explicitly close it, and we have a
                // handle to it through the Arc, which means that this can never happen.
                unreachable!()
            });

            RwLockWriteGuard {
                permits_acquired: self.mr,
                s: &self.s,
                data: self.c.get(),
                marker: marker::PhantomData,
            }
        };

        #[allow(clippy::let_and_return)] // this lint triggers when disabling tracing
        let guard = acquire_fut.await;

        guard
    }

    /// Locks this `RwLock` with exclusive write access, causing the current
    /// task to yield until the lock has been acquired.
    ///
    /// The calling task will yield while other writers or readers currently
    /// have access to the lock.
    ///
    /// This method is identical to [`RwLock::write`], except that the returned
    #[doc = concat!(" guard references the `RwLock` with an `", doc_ptr!(), "` rather than by borrowing")]
    #[doc = concat!(" it. Therefore, the `RwLock` must be wrapped in an `", doc_ptr!(), "` to call this")]
    /// method, and the guard will live for the `'static` lifetime, as it keeps
    #[doc = concat!(" the `RwLock` alive by holding an `", doc_ptr!(), "`.")]
    ///
    /// Returns an RAII guard which will drop the write access of this `RwLock`
    /// when dropped.
    ///
    /// # Cancel safety
    ///
    /// This method uses a queue to fairly distribute locks in the order they
    /// were requested. Cancelling a call to `write_owned` makes you lose your
    /// place in the queue.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let lock = ", doc_ptr!(), "::new(RwLock::new(1));")]
    ///
    /// let mut n = lock.write_owned().await;
    /// *n = 2;
    /// # });
    /// ```
    pub async fn write_owned(self: Shared<Self>) -> OwnedRwLockWriteGuard<T> {
        let acquire_fut = async {
            debug_assert_ne!(self.mr, 0);
            self.s.acquire(self.mr as usize).await.unwrap_or_else(|_| {
                // The semaphore was closed. but, we never explicitly close it, and we have a
                // handle to it through the Arc, which means that this can never happen.
                unreachable!()
            });

            OwnedRwLockWriteGuard {
                permits_acquired: self.mr,
                data: self.c.get(),
                lock: self,
                _p: PhantomData,
            }
        };

        #[allow(clippy::let_and_return)] // this lint triggers when disabling tracing
        let guard = acquire_fut.await;

        guard
    }

    /// Attempts to acquire this `RwLock` with exclusive write access.
    ///
    /// If the access couldn't be acquired immediately, returns [`TryLockError`].
    /// Otherwise, an RAII guard is returned which will release write access
    /// when dropped.
    ///
    /// [`TryLockError`]: TryLockError
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    /// let rw = RwLock::new(1);
    ///
    /// let v = rw.read().await;
    /// assert_eq!(*v, 1);
    ///
    /// assert!(rw.try_write().is_err());
    /// # });
    /// ```
    pub fn try_write(&self) -> Result<RwLockWriteGuard<'_, T>, TryLockError> {
        debug_assert_ne!(self.mr, 0);
        match self.s.try_acquire(self.mr as usize) {
            Ok(permit) => permit,
            Err(TryAcquireError::NoPermits) => return Err(TryLockError::new()),
            Err(TryAcquireError::Closed) => unreachable!(),
        }

        let guard = RwLockWriteGuard {
            permits_acquired: self.mr,
            s: &self.s,
            data: self.c.get(),
            marker: marker::PhantomData,
        };

        Ok(guard)
    }

    /// Attempts to acquire this `RwLock` with exclusive write access.
    ///
    /// If the access couldn't be acquired immediately, returns [`TryLockError`].
    /// Otherwise, an RAII guard is returned which will release write access
    /// when dropped.
    ///
    /// This method is identical to [`RwLock::try_write`], except that the
    #[doc = concat!(" returned guard references the `RwLock` with an `", doc_ptr!(), "` rather than by")]
    #[doc = concat!(" borrowing it. Therefore, the `RwLock` must be wrapped in an `", doc_ptr!(), "` to")]
    /// call this method, and the guard will live for the `'static` lifetime,
    #[doc = concat!(" as it keeps the `RwLock` alive by holding an `", doc_ptr!(), "`.")]
    ///
    /// [`TryLockError`]: TryLockError
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let rw = ", doc_ptr!(), "::new(RwLock::new(1));")]
    ///
    #[doc = concat!(" let v = ", doc_ptr!(), "::clone(&rw).read_owned().await;")]
    /// assert_eq!(*v, 1);
    ///
    /// assert!(rw.try_write_owned().is_err());
    /// # });
    /// ```
    pub fn try_write_owned(self: Shared<Self>) -> Result<OwnedRwLockWriteGuard<T>, TryLockError> {
        debug_assert_ne!(self.mr, 0);
        match self.s.try_acquire(self.mr as usize) {
            Ok(permit) => permit,
            Err(TryAcquireError::NoPermits) => return Err(TryLockError::new()),
            Err(TryAcquireError::Closed) => unreachable!(),
        }

        let guard = OwnedRwLockWriteGuard {
            permits_acquired: self.mr,
            data: self.c.get(),
            lock: self,
            _p: PhantomData,
        };

        Ok(guard)
    }

    /// Returns a mutable reference to the underlying data.
    ///
    /// Since this call borrows the `RwLock` mutably, no actual locking needs to
    /// take place -- the mutable borrow statically guarantees no locks exist.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
    ///
    /// fn main() {
    ///     let mut lock = RwLock::new(1);
    ///
    ///     let n = lock.get_mut();
    ///     *n = 2;
    /// }
    /// ```
    pub fn get_mut(&mut self) -> &mut T {
        self.c.get_mut()
    }

    /// Consumes the lock, returning the underlying data.
    pub fn into_inner(self) -> T
    where
        T: Sized,
    {
        self.c.into_inner()
    }
}

shared_only! {
    impl<T: ?Sized> RwLock<T>  {
        /// Blockingly locks this `RwLock` with shared read access.
        ///
        /// This method is intended for use cases where you
        /// need to use this rwlock in asynchronous code as well as in synchronous code.
        ///
        /// Returns an RAII guard which will drop the read access of this `RwLock` when dropped.
        ///
        /// # Panics
        ///
        /// This function panics if called within an asynchronous execution context.
        ///
        ///   - If you find yourself in an asynchronous execution context and needing
        ///     to call some (synchronous) function which performs one of these
        ///     `blocking_` operations, then consider wrapping that call inside
        ///     [`spawn_blocking()`][crate::runtime::spawn_blocking].
        ///
        /// # Examples
        ///
        /// ```
        #[doc = concat!(" use ", doc_ptr_path!(), ";")]
        #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
        ///
        /// # karmaio::Runtime::new().unwrap().block_on(async {
        #[doc = concat!("     let rwlock = ", doc_ptr!(), "::new(RwLock::new(1));")]
        ///     let mut write_lock = rwlock.write().await;
        ///
        ///     let blocking_task = karmaio::runtime::spawn_blocking({
        #[doc = concat!("         let rwlock = ", doc_ptr!(), "::clone(&rwlock);")]
        ///         move || {
        ///             // This shall block until the `write_lock` is released.
        ///             let read_lock = rwlock.blocking_read();
        ///             assert_eq!(*read_lock, 0);
        ///         }
        ///     });
        ///
        ///     *write_lock -= 1;
        ///     drop(write_lock); // release the lock.
        ///
        ///     // Await the completion of the blocking task.
        ///     blocking_task.await.unwrap();
        ///
        ///     // Assert uncontended.
        ///     assert!(rwlock.try_write().is_ok());
        /// # });
        /// ```
        #[track_caller]
        pub fn blocking_read(&self) -> RwLockReadGuard<'_, T> {
            crate::sync::util::park::block_on("RwLock::blocking_read", self.read())
        }

        #[doc = concat!(" Like [`RwLock::blocking_read`], but takes an [`", doc_ptr!(), "`] and returns a guard")]
        /// that keeps the lock alive instead of borrowing it.
        ///
        /// # Panics
        ///
        /// Panics if called within an asynchronous execution context.
        /// Use [`spawn_blocking`](crate::runtime::spawn_blocking) when calling from async code.
        ///
        /// # Examples
        ///
        /// ```
        #[doc = concat!(" use ", doc_ptr_path!(), ";")]
        #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
        ///
        /// # karmaio::Runtime::new().unwrap().block_on(async {
        #[doc = concat!(" let rwlock = ", doc_ptr!(), "::new(RwLock::new(1));")]
        ///
        /// let read_lock = karmaio::runtime::spawn_blocking(move || rwlock.blocking_read_owned())
        ///     .await
        ///     .unwrap();
        ///
        /// assert_eq!(*read_lock, 1);
        /// # });
        /// ```
        ///
        #[doc = concat!(" [`", doc_ptr!(), "`]: ", doc_ptr_path!())]
        #[track_caller]
        pub fn blocking_read_owned(self: Shared<Self>) -> OwnedRwLockReadGuard<T> {
            crate::sync::util::park::block_on("RwLock::blocking_read_owned", self.read_owned())
        }

        /// Blockingly locks this `RwLock` with exclusive write access.
        ///
        /// This method is intended for use cases where you
        /// need to use this rwlock in asynchronous code as well as in synchronous code.
        ///
        /// Returns an RAII guard which will drop the write access of this `RwLock` when dropped.
        ///
        /// # Panics
        ///
        /// This function panics if called within an asynchronous execution context.
        ///
        ///   - If you find yourself in an asynchronous execution context and needing
        ///     to call some (synchronous) function which performs one of these
        ///     `blocking_` operations, then consider wrapping that call inside
        ///     [`spawn_blocking()`][crate::runtime::spawn_blocking].
        ///
        /// # Examples
        ///
        /// ```
        #[doc = concat!(" use ", doc_ptr_path!(), ";")]
        #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::RwLock;")]
        ///
        /// # karmaio::Runtime::new().unwrap().block_on(async {
        #[doc = concat!("     let rwlock =  ", doc_ptr!(), "::new(RwLock::new(1));")]
        ///     let read_lock = rwlock.read().await;
        ///
        ///     let blocking_task = karmaio::runtime::spawn_blocking({
        #[doc = concat!("         let rwlock = ", doc_ptr!(), "::clone(&rwlock);")]
        ///         move || {
        ///             // This shall block until the `read_lock` is released.
        ///             let mut write_lock = rwlock.blocking_write();
        ///             *write_lock = 2;
        ///         }
        ///     });
        ///
        ///     assert_eq!(*read_lock, 1);
        ///     // Release the last outstanding read lock.
        ///     drop(read_lock);
        ///
        ///     // Await the completion of the blocking task.
        ///     blocking_task.await.unwrap();
        ///
        ///     // Assert uncontended.
        ///     let read_lock = rwlock.try_read().unwrap();
        ///     assert_eq!(*read_lock, 2);
        /// # });
        /// ```
        #[track_caller]
        pub fn blocking_write(&self) -> RwLockWriteGuard<'_, T> {
            crate::sync::util::park::block_on("RwLock::blocking_write", self.write())
        }

        #[doc = concat!(" Like [`RwLock::blocking_write`], but takes an [`", doc_ptr!(), "`] and returns a guard")]
        /// that keeps the lock alive instead of borrowing it.
        ///
        /// # Panics
        ///
        /// Panics if called within an asynchronous execution context.
        /// Use [`spawn_blocking`](crate::runtime::spawn_blocking) when calling from async code.
        ///
        /// # Examples
        ///
        /// ```
        #[doc = concat!(" use ", doc_ptr_path!(), ";")]
        #[doc = concat!(" use ", concat!("karmaio::sync::", flavor_name!()), "::RwLock;")]
        ///
        /// # karmaio::Runtime::new().unwrap().block_on(async {
        #[doc = concat!(" let rwlock = ", doc_ptr!(), "::new(RwLock::new(1));")]
        ///
        /// let mut write_lock = karmaio::runtime::spawn_blocking(move || rwlock.blocking_write_owned())
        ///     .await
        ///     .unwrap();
        ///
        /// *write_lock = 2;
        /// assert_eq!(*write_lock, 2);
        /// # });
        /// ```
        ///
        #[doc = concat!(" [`", doc_ptr!(), "`]: ", doc_ptr_path!())]
        #[track_caller]
        pub fn blocking_write_owned(self: Shared<Self>) -> OwnedRwLockWriteGuard<T> {
            crate::sync::util::park::block_on("RwLock::blocking_write_owned", self.write_owned())
        }
    }
}

impl<T> From<T> for RwLock<T> {
    fn from(s: T) -> Self {
        Self::new(s)
    }
}

impl<T> Default for RwLock<T>
where
    T: Default,
{
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: ?Sized> std::fmt::Debug for RwLock<T>
where
    T: std::fmt::Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut d = f.debug_struct("RwLock");
        match self.try_read() {
            Ok(inner) => d.field("data", &&*inner),
            Err(_) => d.field("data", &format_args!("<locked>")),
        };
        d.finish()
    }
}
