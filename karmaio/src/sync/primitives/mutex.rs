// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

use super::batch_semaphore as semaphore;

use std::cell::UnsafeCell;
use std::marker::PhantomData;
use std::ops::{Deref, DerefMut};
use std::{fmt, mem, ptr};

use super::{TryLockError, flavor::Shared};

/// An asynchronous `Mutex`-like type.
///
/// This type acts similarly to [`std::sync::Mutex`], with two major
/// differences: [`lock`] is an async method so does not block, and the lock
/// guard is designed to be held across `.await` points.
///
/// Tokio's Mutex operates on a guaranteed FIFO basis.
/// This means that the order in which tasks call the [`lock`] method is
/// the exact order in which they will acquire the lock.
///
/// # Which kind of mutex should you use?
///
/// Contrary to popular belief, it is ok and often preferred to use the ordinary
/// [`Mutex`][std] from the standard library in asynchronous code.
///
/// The feature that the async mutex offers over the blocking mutex is the
/// ability to keep it locked across an `.await` point. This makes the async
/// mutex more expensive than the blocking mutex, so the blocking mutex should
/// be preferred in the cases where it can be used. The primary use case for the
/// async mutex is to provide shared mutable access to IO resources such as a
/// database connection. If the value behind the mutex is just data, it's
/// usually appropriate to use a blocking mutex such as the one in the standard
/// library or [`parking_lot`].
///
/// Note that, although the compiler will not prevent the std `Mutex` from holding
/// its guard across `.await` points in situations where the task is not movable
/// between threads, this virtually never leads to correct concurrent code in
/// practice as it can easily lead to deadlocks.
///
#[doc = concat!(" A common pattern is to wrap the `", doc_ptr!(), "<Mutex<...>>` in a struct that provides")]
/// non-async methods for performing operations on the data within, and only
/// lock the mutex inside these methods. The [mini-redis] example provides an
/// illustration of this pattern.
///
/// Additionally, when you _do_ want shared access to an IO resource, it is
/// often better to spawn a task to manage the IO resource, and to use message
/// passing to communicate with that task.
///
/// [std]: std::sync::Mutex
/// [`parking_lot`]: https://docs.rs/parking_lot
/// [mini-redis]: https://github.com/tokio-rs/mini-redis/blob/master/src/db.rs
///
/// # Examples:
///
/// ```rust,no_run
#[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
#[doc = concat!(" use ", doc_ptr_path!(), ";")]
///
/// # karmaio::Runtime::new().unwrap().block_on(async {
#[doc = concat!(" let data1 = ", doc_ptr!(), "::new(Mutex::new(0));")]
#[doc = concat!(" let data2 = ", doc_ptr!(), "::clone(&data1);")]
///
/// karmaio::runtime::spawn_local(async move {
///     let mut lock = data2.lock().await;
///     *lock += 1;
/// });
///
/// let mut lock = data1.lock().await;
/// *lock += 1;
/// # });
/// ```
///
///
/// ```rust,no_run
#[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
#[doc = concat!(" use ", doc_ptr_path!(), ";")]
///
/// # karmaio::Runtime::new().unwrap().block_on(async {
#[doc = concat!(" let count = ", doc_ptr!(), "::new(Mutex::new(0));")]
///
/// for i in 0..5 {
#[doc = concat!("     let my_count = ", doc_ptr!(), "::clone(&count);")]
///     karmaio::runtime::spawn_local(async move {
///         for j in 0..10 {
///             let mut lock = my_count.lock().await;
///             *lock += 1;
///             println!("{} {} {}", i, j, lock);
///         }
///     });
/// }
///
/// loop {
///     if *count.lock().await >= 50 {
///         break;
///     }
/// }
/// println!("Count hit 50.");
/// # });
/// ```
/// There are a few things of note here to pay attention to in this example.
#[doc = concat!(" 1. The mutex is wrapped in an [`", doc_ptr!(), "`] to allow it to be shared across")]
///    threads.
/// 2. Each spawned task obtains a lock and releases it on every iteration.
/// 3. Mutation of the data protected by the Mutex is done by de-referencing
///    the obtained lock as seen on lines 13 and 20.
///
/// Tokio's Mutex works in a simple FIFO (first in, first out) style where all
/// calls to [`lock`] complete in the order they were performed. In that way the
/// Mutex is "fair" and predictable in how it distributes the locks to inner
/// data. Locks are released and reacquired after every iteration, so basically,
/// each thread goes to the back of the line after it increments the value once.
/// Note that there's some unpredictability to the timing between when the
/// threads are started, but once they are going they alternate predictably.
/// Finally, since there is only a single valid lock at any given time, there is
/// no possibility of a race condition when mutating the inner value.
///
/// Note that in contrast to [`std::sync::Mutex`], this implementation does not
/// poison the mutex when a thread holding the [`MutexGuard`] panics. In such a
/// case, the mutex will be unlocked. If the panic is caught, this might leave
/// the data protected by the mutex in an inconsistent state.
///
/// [`Mutex`]: struct@Mutex
/// [`MutexGuard`]: struct@MutexGuard
#[doc = concat!(" [`", doc_ptr!(), "`]: struct@", doc_ptr_path!())]
/// [`std::sync::Mutex`]: struct@std::sync::Mutex
/// [`Send`]: trait@std::marker::Send
/// [`lock`]: method@Mutex::lock
pub struct Mutex<T: ?Sized> {
    s: semaphore::Semaphore,
    c: UnsafeCell<T>,
}

/// A handle to a held `Mutex`. The guard can be held across any `.await` point
/// as it is [`Send`].
///
/// As long as you have this guard, you have exclusive access to the underlying
/// `T`. The guard internally borrows the `Mutex`, so the mutex will not be
/// dropped while a guard exists.
///
/// The lock is automatically released whenever the guard is dropped, at which
/// point `lock` will succeed yet again.
#[clippy::has_significant_drop]
#[must_use = "if unused the Mutex will immediately unlock"]
pub struct MutexGuard<'a, T: ?Sized> {
    // When changing the fields in this struct, make sure to update the
    // `skip_drop` method.
    lock: &'a Mutex<T>,
}

/// An owned handle to a held `Mutex`.
///
#[doc = concat!(" This guard is only available from a `Mutex` that is wrapped in an [`", doc_ptr!(), "`]. It")]
/// is identical to `MutexGuard`, except that rather than borrowing the `Mutex`,
#[doc = concat!(" it clones the `", doc_ptr!(), "`, incrementing the reference count. This means that")]
/// unlike `MutexGuard`, it will have the `'static` lifetime.
///
/// As long as you have this guard, you have exclusive access to the underlying
/// `T`. The guard internally keeps a reference-counted pointer to the original
/// `Mutex`, so even if the lock goes away, the guard remains valid.
///
/// The lock is automatically released whenever the guard is dropped, at which
/// point `lock` will succeed yet again.
///
#[doc = concat!(" [`", doc_ptr!(), "`]: ", doc_ptr_path!())]
#[clippy::has_significant_drop]
pub struct OwnedMutexGuard<T: ?Sized> {
    // When changing the fields in this struct, make sure to update the
    // `skip_drop` method.
    lock: Shared<Mutex<T>>,
}

/// A handle to a held `Mutex` that has had a function applied to it via [`MutexGuard::map`].
///
/// This can be used to hold a subfield of the protected data.
///
/// [`MutexGuard::map`]: method@MutexGuard::map
#[clippy::has_significant_drop]
#[must_use = "if unused the Mutex will immediately unlock"]
pub struct MappedMutexGuard<'a, T: ?Sized> {
    // When changing the fields in this struct, make sure to update the
    // `skip_drop` method.
    s: &'a semaphore::Semaphore,
    data: *mut T,
    // Needed to tell the borrow checker that we are holding a `&mut T`
    marker: PhantomData<&'a mut T>,
}

/// A owned handle to a held `Mutex` that has had a function applied to it via
/// [`OwnedMutexGuard::map`].
///
/// This can be used to hold a subfield of the protected data.
///
/// [`OwnedMutexGuard::map`]: method@OwnedMutexGuard::map
#[clippy::has_significant_drop]
#[must_use = "if unused the Mutex will immediately unlock"]
pub struct OwnedMappedMutexGuard<T: ?Sized, U: ?Sized = T> {
    // When changing the fields in this struct, make sure to update the
    // `skip_drop` method.
    data: *mut U,
    lock: Shared<Mutex<T>>,
}

/// A helper type used when taking apart a `MutexGuard` without running its
/// Drop implementation.
struct MutexGuardInner<'a, T: ?Sized> {
    lock: &'a Mutex<T>,
}

/// A helper type used when taking apart a `OwnedMutexGuard` without running
/// its Drop implementation.
struct OwnedMutexGuardInner<T: ?Sized> {
    lock: Shared<Mutex<T>>,
}

/// A helper type used when taking apart a `MappedMutexGuard` without running
/// its Drop implementation.
#[expect(dead_code, reason = "the fields are only held so that they drop")]
struct MappedMutexGuardInner<'a, T: ?Sized> {
    s: &'a semaphore::Semaphore,
    data: *mut T,
}

/// A helper type used when taking apart a `OwnedMappedMutexGuard` without running
/// its Drop implementation.
#[expect(dead_code, reason = "the fields are only held so that they drop")]
struct OwnedMappedMutexGuardInner<T: ?Sized, U: ?Sized> {
    data: *mut U,
    lock: Shared<Mutex<T>>,
}

shared_only! {
    // SAFETY: The value is only reached through a guard, and the semaphore lets one guard exist at a
    // time, so sending or sharing the mutex only ever hands `T` to one thread at a time. That needs
    // `T: Send`, but not `T: Sync`.
    unsafe impl<T> Send for Mutex<T> where T: ?Sized + Send {}
    // SAFETY: See the `Send` impl above.
    unsafe impl<T> Sync for Mutex<T> where T: ?Sized + Send {}
    // SAFETY: A shared guard only gives out `&T`, which needs `T: Sync`. The guard may also be sent
    // and dropped elsewhere, which hands `T` over, so `T: Send` is required too.
    unsafe impl<T> Sync for MutexGuard<'_, T> where T: ?Sized + Send + Sync {}
    // SAFETY: See the `MutexGuard` impl above.
    unsafe impl<T> Sync for OwnedMutexGuard<T> where T: ?Sized + Send + Sync {}
    // SAFETY: The mapped guard acts as a `&'a mut T`, which is `Sync` when `T: Sync`.
    unsafe impl<'a, T> Sync for MappedMutexGuard<'a, T> where T: ?Sized + Sync + 'a {}
    // SAFETY: The mapped guard acts as a `&'a mut T`, which is `Send` when `T: Send`. The semaphore
    // it releases on drop is thread-safe.
    unsafe impl<'a, T> Send for MappedMutexGuard<'a, T> where T: ?Sized + Send + 'a {}
    // SAFETY: The guard owns a handle to the mutex and acts as a `&mut U` into its value, so both
    // need to be shareable and sendable.
    unsafe impl<T, U> Sync for OwnedMappedMutexGuard<T, U>
    where
        T: ?Sized + Send + Sync,
        U: ?Sized + Send + Sync,
    {
    }
    // SAFETY: The guard owns a handle to the mutex and acts as a `&mut U` into its value, so both
    // need to be sendable.
    unsafe impl<T, U> Send for OwnedMappedMutexGuard<T, U>
    where
        T: ?Sized + Send,
        U: ?Sized + Send,
    {
    }
}

impl<T: ?Sized> Mutex<T> {
    /// Creates a new lock in an unlocked state ready for use.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
    ///
    /// let lock = Mutex::new(5);
    /// ```
    ///
    #[doc = concat!(" The constructor is `const`, so a mutex can live in ", doc_static_where!(), ":")]
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
    ///
    #[doc = doc_static!("LOCK", "Mutex<i32>", "Mutex::new(5)")]
    /// ```
    #[must_use]
    pub const fn new(t: T) -> Self
    where
        T: Sized,
    {
        Self {
            c: UnsafeCell::new(t),
            s: semaphore::Semaphore::new(1),
        }
    }

    /// Locks this mutex, causing the current task to yield until the lock has
    /// been acquired.  When the lock has been acquired, function returns a
    /// [`MutexGuard`].
    ///
    /// If the mutex is available to be acquired immediately, then this call
    /// will typically not yield to the runtime. However, this is not guaranteed
    /// under all circumstances.
    ///
    /// # Cancel safety
    ///
    /// This method uses a queue to fairly distribute locks in the order they
    /// were requested. Cancelling a call to `lock` makes you lose your place in
    /// the queue.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    /// let mutex = Mutex::new(1);
    ///
    /// let mut n = mutex.lock().await;
    /// *n = 2;
    /// # });
    /// ```
    pub async fn lock(&self) -> MutexGuard<'_, T> {
        self.acquire().await;
        MutexGuard { lock: self }
    }

    /// Locks this mutex, causing the current task to yield until the lock has
    /// been acquired. When the lock has been acquired, this returns an
    /// [`OwnedMutexGuard`].
    ///
    /// If the mutex is available to be acquired immediately, then this call
    /// will typically not yield to the runtime. However, this is not guaranteed
    /// under all circumstances.
    ///
    /// This method is identical to [`Mutex::lock`], except that the returned
    #[doc = concat!(" guard references the `Mutex` with an [`", doc_ptr!(), "`] rather than by borrowing")]
    #[doc = concat!(" it. Therefore, the `Mutex` must be wrapped in an `", doc_ptr!(), "` to call this")]
    /// method, and the guard will live for the `'static` lifetime, as it keeps
    #[doc = concat!(" the `Mutex` alive by holding an `", doc_ptr!(), "`.")]
    ///
    /// # Cancel safety
    ///
    /// This method uses a queue to fairly distribute locks in the order they
    /// were requested. Cancelling a call to `lock_owned` makes you lose your
    /// place in the queue.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let mutex = ", doc_ptr!(), "::new(Mutex::new(1));")]
    ///
    /// let mut n = mutex.clone().lock_owned().await;
    /// *n = 2;
    /// # });
    /// ```
    ///
    #[doc = concat!(" [`", doc_ptr!(), "`]: ", doc_ptr_path!())]
    pub async fn lock_owned(self: Shared<Self>) -> OwnedMutexGuard<T> {
        self.acquire().await;
        OwnedMutexGuard { lock: self }
    }

    async fn acquire(&self) {
        // The semaphore is never closed: the mutex owns it and never calls `close`.
        self.s
            .acquire(1)
            .await
            .unwrap_or_else(|_| unreachable!("the mutex semaphore is never closed"));
    }

    /// Attempts to acquire the lock, and returns [`TryLockError`] if the
    /// lock is currently held somewhere else.
    ///
    /// [`TryLockError`]: TryLockError
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
    #[doc = concat!(" # async fn dox() -> Result<(), ", concat!("karmaio::sync::", flavor_name!()), "::TryLockError> {")]
    ///
    /// let mutex = Mutex::new(1);
    ///
    /// let n = mutex.try_lock()?;
    /// assert_eq!(*n, 1);
    /// # Ok(())
    /// # }
    /// ```
    pub fn try_lock(&self) -> Result<MutexGuard<'_, T>, TryLockError> {
        self.s.try_acquire(1).map_err(|_| TryLockError::new())?;
        Ok(MutexGuard { lock: self })
    }

    /// Returns a mutable reference to the underlying data.
    ///
    /// Since this call borrows the `Mutex` mutably, no actual locking needs to
    /// take place -- the mutable borrow statically guarantees no locks exist.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
    ///
    /// fn main() {
    ///     let mut mutex = Mutex::new(1);
    ///
    ///     let n = mutex.get_mut();
    ///     *n = 2;
    /// }
    /// ```
    pub fn get_mut(&mut self) -> &mut T {
        self.c.get_mut()
    }

    /// Attempts to acquire the lock, and returns [`TryLockError`] if the lock
    /// is currently held somewhere else.
    ///
    /// This method is identical to [`Mutex::try_lock`], except that the
    #[doc = concat!(" returned  guard references the `Mutex` with an [`", doc_ptr!(), "`] rather than by")]
    #[doc = concat!(" borrowing it. Therefore, the `Mutex` must be wrapped in an `", doc_ptr!(), "` to call")]
    /// this method, and the guard will live for the `'static` lifetime, as it
    #[doc = concat!(" keeps the `Mutex` alive by holding an `", doc_ptr!(), "`.")]
    ///
    /// [`TryLockError`]: TryLockError
    #[doc = concat!(" [`", doc_ptr!(), "`]: ", doc_ptr_path!())]
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" # async fn dox() -> Result<(), ", concat!("karmaio::sync::", flavor_name!()), "::TryLockError> {")]
    ///
    #[doc = concat!(" let mutex = ", doc_ptr!(), "::new(Mutex::new(1));")]
    ///
    /// let n = mutex.clone().try_lock_owned()?;
    /// assert_eq!(*n, 1);
    /// # Ok(())
    /// # }
    pub fn try_lock_owned(self: Shared<Self>) -> Result<OwnedMutexGuard<T>, TryLockError> {
        self.s.try_acquire(1).map_err(|_| TryLockError::new())?;
        Ok(OwnedMutexGuard { lock: self })
    }

    /// Consumes the mutex, returning the underlying data.
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    /// let mutex = Mutex::new(1);
    ///
    /// let n = mutex.into_inner();
    /// assert_eq!(n, 1);
    /// # });
    /// ```
    pub fn into_inner(self) -> T
    where
        T: Sized,
    {
        self.c.into_inner()
    }
}

shared_only! {
    impl<T: ?Sized> Mutex<T>  {
        /// Blockingly locks this `Mutex`. When the lock has been acquired, function returns a
        /// [`MutexGuard`].
        ///
        /// This method is intended for use cases where you
        /// need to use this mutex in asynchronous code as well as in synchronous code.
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
        #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
        ///
        /// # karmaio::Runtime::new().unwrap().block_on(async {
        #[doc = concat!("     let mutex =  ", doc_ptr!(), "::new(Mutex::new(1));")]
        ///     let lock = mutex.lock().await;
        ///
        #[doc = concat!("     let mutex1 = ", doc_ptr!(), "::clone(&mutex);")]
        ///     let blocking_task = karmaio::runtime::spawn_blocking(move || {
        ///         // This shall block until the `lock` is released.
        ///         let mut n = mutex1.blocking_lock();
        ///         *n = 2;
        ///     });
        ///
        ///     assert_eq!(*lock, 1);
        ///     // Release the lock.
        ///     drop(lock);
        ///
        ///     // Await the completion of the blocking task.
        ///     blocking_task.await.unwrap();
        ///
        ///     // Assert uncontended.
        ///     let n = mutex.try_lock().unwrap();
        ///     assert_eq!(*n, 2);
        /// # });
        /// ```
        #[track_caller]
        pub fn blocking_lock(&self) -> MutexGuard<'_, T> {
            crate::sync::util::park::block_on("Mutex::blocking_lock", self.lock())
        }

        /// Blockingly locks this `Mutex`. When the lock has been acquired, function returns an
        /// [`OwnedMutexGuard`].
        ///
        /// This method is identical to [`Mutex::blocking_lock`], except that the returned
        #[doc = concat!(" guard references the `Mutex` with an `", doc_ptr!(), "` rather than by borrowing")]
        #[doc = concat!(" it. Therefore, the `Mutex` must be wrapped in an `", doc_ptr!(), "` to call this")]
        /// method, and the guard will live for the `'static` lifetime, as it keeps
        #[doc = concat!(" the `Mutex` alive by holding an `", doc_ptr!(), "`.")]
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
        #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Mutex;")]
        ///
        /// # karmaio::Runtime::new().unwrap().block_on(async {
        #[doc = concat!("     let mutex =  ", doc_ptr!(), "::new(Mutex::new(1));")]
        ///     let lock = mutex.lock().await;
        ///
        #[doc = concat!("     let mutex1 = ", doc_ptr!(), "::clone(&mutex);")]
        ///     let blocking_task = karmaio::runtime::spawn_blocking(move || {
        ///         // This shall block until the `lock` is released.
        ///         let mut n = mutex1.blocking_lock_owned();
        ///         *n = 2;
        ///     });
        ///
        ///     assert_eq!(*lock, 1);
        ///     // Release the lock.
        ///     drop(lock);
        ///
        ///     // Await the completion of the blocking task.
        ///     blocking_task.await.unwrap();
        ///
        ///     // Assert uncontended.
        ///     let n = mutex.try_lock().unwrap();
        ///     assert_eq!(*n, 2);
        /// # });
        /// ```
        #[track_caller]
        pub fn blocking_lock_owned(self: Shared<Self>) -> OwnedMutexGuard<T> {
            crate::sync::util::park::block_on("Mutex::blocking_lock_owned", self.lock_owned())
        }
    }
}

impl<T> From<T> for Mutex<T> {
    fn from(s: T) -> Self {
        Self::new(s)
    }
}

impl<T> Default for Mutex<T>
where
    T: Default,
{
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: ?Sized> std::fmt::Debug for Mutex<T>
where
    T: std::fmt::Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut d = f.debug_struct("Mutex");
        match self.try_lock() {
            Ok(inner) => d.field("data", &&*inner),
            Err(_) => d.field("data", &format_args!("<locked>")),
        };
        d.finish()
    }
}

// === impl MutexGuard ===

impl<'a, T: ?Sized> MutexGuard<'a, T> {
    fn skip_drop(self) -> MutexGuardInner<'a, T> {
        let me = mem::ManuallyDrop::new(self);
        MutexGuardInner { lock: me.lock }
    }

    /// Makes a new [`MappedMutexGuard`] for a component of the locked data.
    ///
    /// This operation cannot fail as the [`MutexGuard`] passed in already locked the mutex.
    ///
    /// This is an associated function that needs to be used as `MutexGuard::map(...)`. A method
    /// would interfere with methods of the same name on the contents of the locked data.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::{Mutex, MutexGuard};")]
    ///
    /// #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    /// struct Foo(u32);
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    /// let foo = Mutex::new(Foo(1));
    ///
    /// {
    ///     let mut mapped = MutexGuard::map(foo.lock().await, |f| &mut f.0);
    ///     *mapped = 2;
    /// }
    ///
    /// assert_eq!(Foo(2), *foo.lock().await);
    /// # });
    /// ```
    ///
    /// [`MutexGuard`]: struct@MutexGuard
    /// [`MappedMutexGuard`]: struct@MappedMutexGuard
    #[inline]
    pub fn map<U, F>(mut this: Self, f: F) -> MappedMutexGuard<'a, U>
    where
        U: ?Sized,
        F: FnOnce(&mut T) -> &mut U,
    {
        let data = f(&mut *this) as *mut U;
        let inner = this.skip_drop();
        MappedMutexGuard {
            s: &inner.lock.s,
            data,
            marker: PhantomData,
        }
    }

    /// Attempts to make a new [`MappedMutexGuard`] for a component of the locked data. The
    /// original guard is returned if the closure returns `None`.
    ///
    /// This operation cannot fail as the [`MutexGuard`] passed in already locked the mutex.
    ///
    /// This is an associated function that needs to be used as `MutexGuard::try_map(...)`. A
    /// method would interfere with methods of the same name on the contents of the locked data.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::{Mutex, MutexGuard};")]
    ///
    /// #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    /// struct Foo(u32);
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    /// let foo = Mutex::new(Foo(1));
    ///
    /// {
    ///     let mut mapped = MutexGuard::try_map(foo.lock().await, |f| Some(&mut f.0))
    ///         .expect("should not fail");
    ///     *mapped = 2;
    /// }
    ///
    /// assert_eq!(Foo(2), *foo.lock().await);
    /// # });
    /// ```
    ///
    /// [`MutexGuard`]: struct@MutexGuard
    /// [`MappedMutexGuard`]: struct@MappedMutexGuard
    #[inline]
    pub fn try_map<U, F>(mut this: Self, f: F) -> Result<MappedMutexGuard<'a, U>, Self>
    where
        U: ?Sized,
        F: FnOnce(&mut T) -> Option<&mut U>,
    {
        let data = match f(&mut *this) {
            Some(data) => data as *mut U,
            None => return Err(this),
        };
        let inner = this.skip_drop();
        Ok(MappedMutexGuard {
            s: &inner.lock.s,
            data,
            marker: PhantomData,
        })
    }

    /// Returns a reference to the original `Mutex`.
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::{Mutex, MutexGuard};")]
    ///
    /// async fn unlock_and_relock<'l>(guard: MutexGuard<'l, u32>) -> MutexGuard<'l, u32> {
    ///     println!("1. contains: {:?}", *guard);
    ///     let mutex = MutexGuard::mutex(&guard);
    ///     drop(guard);
    ///     let guard = mutex.lock().await;
    ///     println!("2. contains: {:?}", *guard);
    ///     guard
    /// }
    /// #
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    /// #     let mutex = Mutex::new(0u32);
    /// #     let guard = mutex.lock().await;
    /// #     let _guard = unlock_and_relock(guard).await;
    /// # });
    /// ```
    #[inline]
    pub fn mutex(this: &Self) -> &'a Mutex<T> {
        this.lock
    }
}

impl<T: ?Sized> Drop for MutexGuard<'_, T> {
    fn drop(&mut self) {
        self.lock.s.release(1);
    }
}

impl<T: ?Sized> Deref for MutexGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        // SAFETY: The guard holds the only permit, so no other reference to the value exists.
        unsafe { &*self.lock.c.get() }
    }
}

impl<T: ?Sized> DerefMut for MutexGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: The guard holds the only permit, and `&mut self` makes this borrow unique.
        unsafe { &mut *self.lock.c.get() }
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for MutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T: ?Sized + fmt::Display> fmt::Display for MutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

// === impl OwnedMutexGuard ===

impl<T: ?Sized> OwnedMutexGuard<T> {
    fn skip_drop(self) -> OwnedMutexGuardInner<T> {
        let me = mem::ManuallyDrop::new(self);
        // SAFETY: This duplicates the values in every field of the guard, then
        // forgets the originals, so in the end no value is duplicated.
        unsafe {
            OwnedMutexGuardInner {
                lock: ptr::read(&raw const me.lock),
            }
        }
    }

    /// Makes a new [`OwnedMappedMutexGuard`] for a component of the locked data.
    ///
    /// This operation cannot fail as the [`OwnedMutexGuard`] passed in already locked the mutex.
    ///
    /// This is an associated function that needs to be used as `OwnedMutexGuard::map(...)`. A method
    /// would interfere with methods of the same name on the contents of the locked data.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::{Mutex, OwnedMutexGuard};")]
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    ///
    /// #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    /// struct Foo(u32);
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let foo = ", doc_ptr!(), "::new(Mutex::new(Foo(1)));")]
    ///
    /// {
    ///     let mut mapped = OwnedMutexGuard::map(foo.clone().lock_owned().await, |f| &mut f.0);
    ///     *mapped = 2;
    /// }
    ///
    /// assert_eq!(Foo(2), *foo.lock().await);
    /// # });
    /// ```
    ///
    /// [`OwnedMutexGuard`]: struct@OwnedMutexGuard
    /// [`OwnedMappedMutexGuard`]: struct@OwnedMappedMutexGuard
    #[inline]
    pub fn map<U, F>(mut this: Self, f: F) -> OwnedMappedMutexGuard<T, U>
    where
        U: ?Sized,
        F: FnOnce(&mut T) -> &mut U,
    {
        let data = f(&mut *this) as *mut U;
        let inner = this.skip_drop();
        OwnedMappedMutexGuard { data, lock: inner.lock }
    }

    /// Attempts to make a new [`OwnedMappedMutexGuard`] for a component of the locked data. The
    /// original guard is returned if the closure returns `None`.
    ///
    /// This operation cannot fail as the [`OwnedMutexGuard`] passed in already locked the mutex.
    ///
    /// This is an associated function that needs to be used as `OwnedMutexGuard::try_map(...)`. A
    /// method would interfere with methods of the same name on the contents of the locked data.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::{Mutex, OwnedMutexGuard};")]
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    ///
    /// #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    /// struct Foo(u32);
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let foo = ", doc_ptr!(), "::new(Mutex::new(Foo(1)));")]
    ///
    /// {
    ///     let mut mapped = OwnedMutexGuard::try_map(foo.clone().lock_owned().await, |f| Some(&mut f.0))
    ///         .expect("should not fail");
    ///     *mapped = 2;
    /// }
    ///
    /// assert_eq!(Foo(2), *foo.lock().await);
    /// # });
    /// ```
    ///
    /// [`OwnedMutexGuard`]: struct@OwnedMutexGuard
    /// [`OwnedMappedMutexGuard`]: struct@OwnedMappedMutexGuard
    #[inline]
    pub fn try_map<U, F>(mut this: Self, f: F) -> Result<OwnedMappedMutexGuard<T, U>, Self>
    where
        U: ?Sized,
        F: FnOnce(&mut T) -> Option<&mut U>,
    {
        let data = match f(&mut *this) {
            Some(data) => data as *mut U,
            None => return Err(this),
        };
        let inner = this.skip_drop();
        Ok(OwnedMappedMutexGuard { data, lock: inner.lock })
    }

    #[doc = concat!(" Returns a reference to the original `", doc_ptr!(), "<Mutex>`.")]
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::{Mutex, OwnedMutexGuard};")]
    ///
    /// async fn unlock_and_relock(guard: OwnedMutexGuard<u32>) -> OwnedMutexGuard<u32> {
    ///     println!("1. contains: {:?}", *guard);
    #[doc = concat!("     let mutex: ", doc_ptr!(), "<Mutex<u32>> = OwnedMutexGuard::mutex(&guard).clone();")]
    ///     drop(guard);
    ///     let guard = mutex.lock_owned().await;
    ///     println!("2. contains: {:?}", *guard);
    ///     guard
    /// }
    /// #
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" #     let mutex = ", doc_ptr!(), "::new(Mutex::new(0u32));")]
    /// #     let guard = mutex.lock_owned().await;
    /// #     unlock_and_relock(guard).await;
    /// # });
    /// ```
    #[inline]
    pub fn mutex(this: &Self) -> &Shared<Mutex<T>> {
        &this.lock
    }
}

impl<T: ?Sized> Drop for OwnedMutexGuard<T> {
    fn drop(&mut self) {
        self.lock.s.release(1);
    }
}

impl<T: ?Sized> Deref for OwnedMutexGuard<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        // SAFETY: The guard holds the only permit, so no other reference to the value exists.
        unsafe { &*self.lock.c.get() }
    }
}

impl<T: ?Sized> DerefMut for OwnedMutexGuard<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: The guard holds the only permit, and `&mut self` makes this borrow unique.
        unsafe { &mut *self.lock.c.get() }
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for OwnedMutexGuard<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T: ?Sized + fmt::Display> fmt::Display for OwnedMutexGuard<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

// === impl MappedMutexGuard ===

impl<'a, T: ?Sized> MappedMutexGuard<'a, T> {
    fn skip_drop(self) -> MappedMutexGuardInner<'a, T> {
        let me = mem::ManuallyDrop::new(self);
        MappedMutexGuardInner { s: me.s, data: me.data }
    }

    /// Makes a new [`MappedMutexGuard`] for a component of the locked data.
    ///
    /// This operation cannot fail as the [`MappedMutexGuard`] passed in already locked the mutex.
    ///
    /// This is an associated function that needs to be used as `MappedMutexGuard::map(...)`. A
    /// method would interfere with methods of the same name on the contents of the locked data.
    ///
    /// [`MappedMutexGuard`]: struct@MappedMutexGuard
    #[inline]
    pub fn map<U, F>(mut this: Self, f: F) -> MappedMutexGuard<'a, U>
    where
        F: FnOnce(&mut T) -> &mut U,
    {
        let data = f(&mut *this) as *mut U;
        let inner = this.skip_drop();
        MappedMutexGuard {
            s: inner.s,
            data,
            marker: PhantomData,
        }
    }

    /// Attempts to make a new [`MappedMutexGuard`] for a component of the locked data. The
    /// original guard is returned if the closure returns `None`.
    ///
    /// This operation cannot fail as the [`MappedMutexGuard`] passed in already locked the mutex.
    ///
    /// This is an associated function that needs to be used as `MappedMutexGuard::try_map(...)`. A
    /// method would interfere with methods of the same name on the contents of the locked data.
    ///
    /// [`MappedMutexGuard`]: struct@MappedMutexGuard
    #[inline]
    pub fn try_map<U, F>(mut this: Self, f: F) -> Result<MappedMutexGuard<'a, U>, Self>
    where
        F: FnOnce(&mut T) -> Option<&mut U>,
    {
        let data = match f(&mut *this) {
            Some(data) => data as *mut U,
            None => return Err(this),
        };
        let inner = this.skip_drop();
        Ok(MappedMutexGuard {
            s: inner.s,
            data,
            marker: PhantomData,
        })
    }
}

impl<'a, T: ?Sized> Drop for MappedMutexGuard<'a, T> {
    fn drop(&mut self) {
        self.s.release(1);
    }
}

impl<'a, T: ?Sized> Deref for MappedMutexGuard<'a, T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        // SAFETY: `data` points into the locked value, and the guard holds the only permit.
        unsafe { &*self.data }
    }
}

impl<'a, T: ?Sized> DerefMut for MappedMutexGuard<'a, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: `data` points into the locked value, the guard holds the only permit, and `&mut self`
        // makes this borrow unique.
        unsafe { &mut *self.data }
    }
}

impl<'a, T: ?Sized + fmt::Debug> fmt::Debug for MappedMutexGuard<'a, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<'a, T: ?Sized + fmt::Display> fmt::Display for MappedMutexGuard<'a, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

// === impl OwnedMappedMutexGuard ===

impl<T: ?Sized, U: ?Sized> OwnedMappedMutexGuard<T, U> {
    fn skip_drop(self) -> OwnedMappedMutexGuardInner<T, U> {
        let me = mem::ManuallyDrop::new(self);
        // SAFETY: This duplicates the values in every field of the guard, then
        // forgets the originals, so in the end no value is duplicated.
        unsafe {
            OwnedMappedMutexGuardInner {
                data: me.data,
                lock: ptr::read(&raw const me.lock),
            }
        }
    }

    /// Makes a new [`OwnedMappedMutexGuard`] for a component of the locked data.
    ///
    /// This operation cannot fail as the [`OwnedMappedMutexGuard`] passed in already locked the mutex.
    ///
    /// This is an associated function that needs to be used as `OwnedMappedMutexGuard::map(...)`. A method
    /// would interfere with methods of the same name on the contents of the locked data.
    ///
    /// [`OwnedMappedMutexGuard`]: struct@OwnedMappedMutexGuard
    #[inline]
    pub fn map<S, F>(mut this: Self, f: F) -> OwnedMappedMutexGuard<T, S>
    where
        F: FnOnce(&mut U) -> &mut S,
    {
        let data = f(&mut *this) as *mut S;
        let inner = this.skip_drop();
        OwnedMappedMutexGuard { data, lock: inner.lock }
    }

    /// Attempts to make a new [`OwnedMappedMutexGuard`] for a component of the locked data. The
    /// original guard is returned if the closure returns `None`.
    ///
    /// This operation cannot fail as the [`OwnedMutexGuard`] passed in already locked the mutex.
    ///
    /// This is an associated function that needs to be used as `OwnedMutexGuard::try_map(...)`. A
    /// method would interfere with methods of the same name on the contents of the locked data.
    ///
    /// [`OwnedMutexGuard`]: struct@OwnedMutexGuard
    /// [`OwnedMappedMutexGuard`]: struct@OwnedMappedMutexGuard
    #[inline]
    pub fn try_map<S, F>(mut this: Self, f: F) -> Result<OwnedMappedMutexGuard<T, S>, Self>
    where
        F: FnOnce(&mut U) -> Option<&mut S>,
    {
        let data = match f(&mut *this) {
            Some(data) => data as *mut S,
            None => return Err(this),
        };
        let inner = this.skip_drop();
        Ok(OwnedMappedMutexGuard { data, lock: inner.lock })
    }
}

impl<T: ?Sized, U: ?Sized> Drop for OwnedMappedMutexGuard<T, U> {
    fn drop(&mut self) {
        self.lock.s.release(1);
    }
}

impl<T: ?Sized, U: ?Sized> Deref for OwnedMappedMutexGuard<T, U> {
    type Target = U;
    fn deref(&self) -> &Self::Target {
        // SAFETY: `data` points into the locked value, and the guard holds the only permit.
        unsafe { &*self.data }
    }
}

impl<T: ?Sized, U: ?Sized> DerefMut for OwnedMappedMutexGuard<T, U> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // SAFETY: `data` points into the locked value, the guard holds the only permit, and `&mut self`
        // makes this borrow unique.
        unsafe { &mut *self.data }
    }
}

impl<T: ?Sized, U: ?Sized + fmt::Debug> fmt::Debug for OwnedMappedMutexGuard<T, U> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T: ?Sized, U: ?Sized + fmt::Display> fmt::Display for OwnedMappedMutexGuard<T, U> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}
