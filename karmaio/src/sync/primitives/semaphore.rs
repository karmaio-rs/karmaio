// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

use super::{
    AcquireError,
    TryAcquireError,
    batch_semaphore as ll, // Low-level implementation.
    flavor::Shared,
};

/// Counting semaphore performing asynchronous permit acquisition.
///
/// A semaphore maintains a set of permits. Permits are used to synchronize
/// access to a shared resource. A semaphore differs from a mutex in that it
/// can allow more than one concurrent caller to access the shared resource at a
/// time.
///
/// When `acquire` is called and the semaphore has remaining permits, the
/// function immediately returns a permit. However, if no remaining permits are
/// available, `acquire` (asynchronously) waits until an outstanding permit is
/// dropped. At this point, the freed permit is assigned to the caller.
///
/// This `Semaphore` is fair, which means that permits are given out in the order
/// they were requested. This fairness is also applied when `acquire_many` gets
/// involved, so if a call to `acquire_many` at the front of the queue requests
/// more permits than currently available, this can prevent a call to `acquire`
/// from completing, even if the semaphore has enough permits to complete the call
/// to `acquire`.
///
/// # Memory ordering
///
/// If a task writes some data and then releases a permit, any task that later
/// acquires a permit is guaranteed to see that data. This makes it safe to use
/// a semaphore to hand data off between tasks through shared state.
///
/// Stated more precisely in terms of atomic memory orderings: acquiring a
/// permit (via [`acquire`], [`acquire_many`], [`try_acquire`],
/// [`try_acquire_many`], or their `_owned` variants), releasing permits (by
/// dropping a [`SemaphorePermit`] or [`OwnedSemaphorePermit`], or by calling
/// [`add_permits`] or [`forget_permits`]), and closing the semaphore (via
/// [`close`]) are all `AcqRel` operations. They are totally ordered, and each
/// one synchronizes-with all such operations that precede it, giving the same
/// guarantees as `AcqRel` operations on a single atomic.
///
/// A failed acquisition attempt (including [`TryAcquireError::NoPermits`] and
/// [`TryAcquireError::Closed`]), along with the [`available_permits`] and
/// [`is_closed`] methods, behave like an `Acquire` load.
///
/// [`acquire`]: Semaphore::acquire
/// [`acquire_many`]: Semaphore::acquire_many
/// [`try_acquire`]: Semaphore::try_acquire
/// [`try_acquire_many`]: Semaphore::try_acquire_many
/// [`add_permits`]: Semaphore::add_permits
/// [`forget_permits`]: Semaphore::forget_permits
/// [`close`]: Semaphore::close
/// [`available_permits`]: Semaphore::available_permits
/// [`is_closed`]: Semaphore::is_closed
///
/// # Examples
///
/// Basic usage:
///
/// ```
#[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;\n use karmaio::sync::error::TryAcquireError;")]
///
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// let semaphore = Semaphore::new(3);
///
/// let a_permit = semaphore.acquire().await.unwrap();
/// let two_permits = semaphore.acquire_many(2).await.unwrap();
///
/// assert_eq!(semaphore.available_permits(), 0);
///
/// let permit_attempt = semaphore.try_acquire();
/// assert_eq!(permit_attempt.err(), Some(TryAcquireError::NoPermits));
/// # });
/// ```
///
/// ## Limit the number of concurrent operations
///
/// A semaphore caps how many callers run a section at once. Here at most 100
/// files are open at the same time; the 101st caller waits for a permit to be
/// dropped.
///
/// ```no_run
/// # #[cfg(feature = "fs")]
/// # mod example {
#[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
///
/// struct Writer {
///     permits: Semaphore,
/// }
///
/// impl Writer {
///     const fn new() -> Self {
///         Self { permits: Semaphore::new(100) }
///     }
///
///     async fn write(&self, path: &str, message: Vec<u8>) -> std::io::Result<()> {
///         let _permit = self.permits.acquire().await.unwrap();
///         karmaio::fs::write(path, message).await.0
///         // The permit is dropped here and becomes available again.
///     }
/// }
/// # }
/// ```
///
/// ## Limit the number of tasks running at the same time
///
/// Acquire an owned permit before spawning each task and move it into the
/// task. The permit is released when the task drops it, so at most five
/// tasks run at once.
///
/// ```
#[doc = concat!(" use ", doc_ptr_path!(), ";")]
///
#[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
///
/// # karmaio::Runtime::new().unwrap().block_on(async {
#[doc = concat!(" let semaphore = ", doc_ptr!(), "::new(Semaphore::new(5));")]
///
/// let mut handles = Vec::new();
/// for task_id in 0..50 {
///     let permit = semaphore.clone().acquire_owned().await.unwrap();
///     handles.push(karmaio::runtime::spawn_local(async move {
///         let response = task_id * 2; // Send a request here.
///         drop(permit);
///         response
///     }));
/// }
///
/// let mut responses = Vec::new();
/// for handle in handles {
///     responses.push(handle.await.unwrap());
/// }
/// assert_eq!(responses.len(), 50);
/// # });
/// ```
#[derive(Debug)]
pub struct Semaphore {
    /// The low level semaphore
    ll_sem: ll::Semaphore,
}

/// A permit from the semaphore.
///
/// This type is created by the [`acquire`] method.
///
/// [`acquire`]: super::Semaphore::acquire()
#[must_use]
#[clippy::has_significant_drop]
#[derive(Debug)]
pub struct SemaphorePermit<'a> {
    sem: &'a Semaphore,
    permits: usize,
}

/// An owned permit from the semaphore.
///
/// This type is created by the [`acquire_owned`] method.
///
/// [`acquire_owned`]: super::Semaphore::acquire_owned()
#[must_use]
#[clippy::has_significant_drop]
#[derive(Debug)]
pub struct OwnedSemaphorePermit {
    sem: Shared<Semaphore>,
    permits: usize,
}

impl Semaphore {
    /// The maximum number of permits which a semaphore can hold. It is `usize::MAX >> 3`.
    ///
    /// Exceeding this limit typically results in a panic.
    pub const MAX_PERMITS: usize = super::batch_semaphore::Semaphore::MAX_PERMITS;

    /// Creates a new semaphore with the initial number of permits.
    ///
    /// The constructor is `const`, so a semaphore can live in a `static`.
    ///
    /// # Panics
    ///
    /// Panics if `permits` exceeds [`Semaphore::MAX_PERMITS`].
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    /// let semaphore = Semaphore::new(10);
    /// assert_eq!(semaphore.available_permits(), 10);
    /// ```
    ///
    #[doc = concat!(" The constructor is `const`, so a semaphore can live in ", doc_static_where!(), ":")]
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    #[doc = doc_static!("SEM", "Semaphore", "Semaphore::new(10)")]
    /// ```
    #[track_caller]
    #[must_use]
    pub const fn new(permits: usize) -> Self {
        Self {
            ll_sem: ll::Semaphore::new(permits),
        }
    }

    /// Creates a new closed semaphore with 0 permits.
    pub(crate) const fn new_closed() -> Self {
        Self {
            ll_sem: ll::Semaphore::new_closed(),
        }
    }

    /// Returns the current number of available permits.
    pub fn available_permits(&self) -> usize {
        self.ll_sem.available_permits()
    }

    /// Adds `n` new permits to the semaphore.
    ///
    /// The maximum number of permits is [`Semaphore::MAX_PERMITS`], and this function will panic if the limit is exceeded.
    pub fn add_permits(&self, n: usize) {
        self.ll_sem.release(n);
    }

    /// Decrease a semaphore's permits by a maximum of `n`.
    ///
    /// If there are insufficient permits and it's not possible to reduce by `n`,
    /// return the number of permits that were actually reduced.
    pub fn forget_permits(&self, n: usize) -> usize {
        self.ll_sem.forget_permits(n)
    }

    /// Acquires a permit from the semaphore.
    ///
    /// If the semaphore has been closed, this returns an [`AcquireError`].
    /// Otherwise, this returns a [`SemaphorePermit`] representing the
    /// acquired permit.
    ///
    /// # Cancel safety
    ///
    /// This method uses a queue to fairly distribute permits in the order they
    /// were requested. Cancelling a call to `acquire` makes you lose your place
    /// in the queue.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    /// let semaphore = Semaphore::new(2);
    ///
    /// let permit_1 = semaphore.acquire().await.unwrap();
    /// assert_eq!(semaphore.available_permits(), 1);
    ///
    /// let permit_2 = semaphore.acquire().await.unwrap();
    /// assert_eq!(semaphore.available_permits(), 0);
    ///
    /// drop(permit_1);
    /// assert_eq!(semaphore.available_permits(), 1);
    /// # });
    /// ```
    ///
    /// [`AcquireError`]: super::AcquireError
    /// [`SemaphorePermit`]: super::SemaphorePermit
    pub async fn acquire(&self) -> Result<SemaphorePermit<'_>, AcquireError> {
        let inner = self.ll_sem.acquire(1);

        inner.await?;
        Ok(SemaphorePermit { sem: self, permits: 1 })
    }

    /// Acquires `n` permits from the semaphore.
    ///
    /// If the semaphore has been closed, this returns an [`AcquireError`].
    /// Otherwise, this returns a [`SemaphorePermit`] representing the
    /// acquired permits.
    ///
    /// # Cancel safety
    ///
    /// This method uses a queue to fairly distribute permits in the order they
    /// were requested. Cancelling a call to `acquire_many` makes you lose your
    /// place in the queue.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    /// let semaphore = Semaphore::new(5);
    ///
    /// let permit = semaphore.acquire_many(3).await.unwrap();
    /// assert_eq!(semaphore.available_permits(), 2);
    /// # });
    /// ```
    ///
    /// [`AcquireError`]: super::AcquireError
    /// [`SemaphorePermit`]: super::SemaphorePermit
    pub async fn acquire_many(&self, n: u32) -> Result<SemaphorePermit<'_>, AcquireError> {
        self.ll_sem.acquire(n as usize).await?;

        Ok(SemaphorePermit {
            sem: self,
            permits: n as usize,
        })
    }

    /// Tries to acquire a permit from the semaphore.
    ///
    /// If the semaphore has been closed, this returns a [`TryAcquireError::Closed`]
    /// and a [`TryAcquireError::NoPermits`] if there are no permits left. Otherwise,
    /// this returns a [`SemaphorePermit`] representing the acquired permits.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;\n use karmaio::sync::error::TryAcquireError;")]
    ///
    /// # fn main() {
    /// let semaphore = Semaphore::new(2);
    ///
    /// let permit_1 = semaphore.try_acquire().unwrap();
    /// assert_eq!(semaphore.available_permits(), 1);
    ///
    /// let permit_2 = semaphore.try_acquire().unwrap();
    /// assert_eq!(semaphore.available_permits(), 0);
    ///
    /// let permit_3 = semaphore.try_acquire();
    /// assert_eq!(permit_3.err(), Some(TryAcquireError::NoPermits));
    /// # }
    /// ```
    ///
    /// [`TryAcquireError::Closed`]: super::TryAcquireError::Closed
    /// [`TryAcquireError::NoPermits`]: super::TryAcquireError::NoPermits
    /// [`SemaphorePermit`]: super::SemaphorePermit
    pub fn try_acquire(&self) -> Result<SemaphorePermit<'_>, TryAcquireError> {
        self.ll_sem.try_acquire(1)?;
        Ok(SemaphorePermit { sem: self, permits: 1 })
    }

    /// Tries to acquire `n` permits from the semaphore.
    ///
    /// If the semaphore has been closed, this returns a [`TryAcquireError::Closed`]
    /// and a [`TryAcquireError::NoPermits`] if there are not enough permits left.
    /// Otherwise, this returns a [`SemaphorePermit`] representing the acquired permits.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;\n use karmaio::sync::error::TryAcquireError;")]
    ///
    /// # fn main() {
    /// let semaphore = Semaphore::new(4);
    ///
    /// let permit_1 = semaphore.try_acquire_many(3).unwrap();
    /// assert_eq!(semaphore.available_permits(), 1);
    ///
    /// let permit_2 = semaphore.try_acquire_many(2);
    /// assert_eq!(permit_2.err(), Some(TryAcquireError::NoPermits));
    /// # }
    /// ```
    ///
    /// [`TryAcquireError::Closed`]: super::TryAcquireError::Closed
    /// [`TryAcquireError::NoPermits`]: super::TryAcquireError::NoPermits
    /// [`SemaphorePermit`]: super::SemaphorePermit
    pub fn try_acquire_many(&self, n: u32) -> Result<SemaphorePermit<'_>, TryAcquireError> {
        self.ll_sem.try_acquire(n as usize)?;
        Ok(SemaphorePermit {
            sem: self,
            permits: n as usize,
        })
    }

    /// Acquires a permit from the semaphore.
    ///
    #[doc = concat!(" The semaphore must be wrapped in an [`", doc_ptr!(), "`] to call this method.")]
    /// If the semaphore has been closed, this returns an [`AcquireError`].
    /// Otherwise, this returns a [`OwnedSemaphorePermit`] representing the
    /// acquired permit.
    ///
    /// # Cancel safety
    ///
    /// This method uses a queue to fairly distribute permits in the order they
    /// were requested. Cancelling a call to `acquire_owned` makes you lose your
    /// place in the queue.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let semaphore = ", doc_ptr!(), "::new(Semaphore::new(3));")]
    /// let mut join_handles = Vec::new();
    ///
    /// for _ in 0..5 {
    ///     let permit = semaphore.clone().acquire_owned().await.unwrap();
    ///     join_handles.push(karmaio::runtime::spawn_local(async move {
    ///         // perform task...
    ///         // explicitly own `permit` in the task
    ///         drop(permit);
    ///     }));
    /// }
    ///
    /// for handle in join_handles {
    ///     handle.await.unwrap();
    /// }
    /// # });
    /// ```
    ///
    #[doc = concat!(" [`", doc_ptr!(), "`]: ", doc_ptr_path!())]
    /// [`AcquireError`]: super::AcquireError
    /// [`OwnedSemaphorePermit`]: super::OwnedSemaphorePermit
    pub async fn acquire_owned(self: Shared<Self>) -> Result<OwnedSemaphorePermit, AcquireError> {
        let inner = self.ll_sem.acquire(1);

        inner.await?;
        Ok(OwnedSemaphorePermit { sem: self, permits: 1 })
    }

    /// Acquires `n` permits from the semaphore.
    ///
    #[doc = concat!(" The semaphore must be wrapped in an [`", doc_ptr!(), "`] to call this method.")]
    /// If the semaphore has been closed, this returns an [`AcquireError`].
    /// Otherwise, this returns a [`OwnedSemaphorePermit`] representing the
    /// acquired permit.
    ///
    /// # Cancel safety
    ///
    /// This method uses a queue to fairly distribute permits in the order they
    /// were requested. Cancelling a call to `acquire_many_owned` makes you lose
    /// your place in the queue.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let semaphore = ", doc_ptr!(), "::new(Semaphore::new(10));")]
    /// let mut join_handles = Vec::new();
    ///
    /// for _ in 0..5 {
    ///     let permit = semaphore.clone().acquire_many_owned(2).await.unwrap();
    ///     join_handles.push(karmaio::runtime::spawn_local(async move {
    ///         // perform task...
    ///         // explicitly own `permit` in the task
    ///         drop(permit);
    ///     }));
    /// }
    ///
    /// for handle in join_handles {
    ///     handle.await.unwrap();
    /// }
    /// # });
    /// ```
    ///
    #[doc = concat!(" [`", doc_ptr!(), "`]: ", doc_ptr_path!())]
    /// [`AcquireError`]: super::AcquireError
    /// [`OwnedSemaphorePermit`]: super::OwnedSemaphorePermit
    pub async fn acquire_many_owned(self: Shared<Self>, n: u32) -> Result<OwnedSemaphorePermit, AcquireError> {
        let inner = self.ll_sem.acquire(n as usize);

        inner.await?;
        Ok(OwnedSemaphorePermit {
            sem: self,
            permits: n as usize,
        })
    }

    /// Tries to acquire a permit from the semaphore.
    ///
    #[doc = concat!(" The semaphore must be wrapped in an [`", doc_ptr!(), "`] to call this method. If")]
    /// the semaphore has been closed, this returns a [`TryAcquireError::Closed`]
    /// and a [`TryAcquireError::NoPermits`] if there are no permits left.
    /// Otherwise, this returns a [`OwnedSemaphorePermit`] representing the
    /// acquired permit.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;\n use karmaio::sync::error::TryAcquireError;")]
    ///
    /// # fn main() {
    #[doc = concat!(" let semaphore = ", doc_ptr!(), "::new(Semaphore::new(2));")]
    ///
    #[doc = concat!(" let permit_1 = ", doc_ptr!(), "::clone(&semaphore).try_acquire_owned().unwrap();")]
    /// assert_eq!(semaphore.available_permits(), 1);
    ///
    #[doc = concat!(" let permit_2 = ", doc_ptr!(), "::clone(&semaphore).try_acquire_owned().unwrap();")]
    /// assert_eq!(semaphore.available_permits(), 0);
    ///
    /// let permit_3 = semaphore.try_acquire_owned();
    /// assert_eq!(permit_3.err(), Some(TryAcquireError::NoPermits));
    /// # }
    /// ```
    ///
    #[doc = concat!(" [`", doc_ptr!(), "`]: ", doc_ptr_path!())]
    /// [`TryAcquireError::Closed`]: super::TryAcquireError::Closed
    /// [`TryAcquireError::NoPermits`]: super::TryAcquireError::NoPermits
    /// [`OwnedSemaphorePermit`]: super::OwnedSemaphorePermit
    pub fn try_acquire_owned(self: Shared<Self>) -> Result<OwnedSemaphorePermit, TryAcquireError> {
        self.ll_sem.try_acquire(1)?;
        Ok(OwnedSemaphorePermit { sem: self, permits: 1 })
    }

    /// Tries to acquire `n` permits from the semaphore.
    ///
    #[doc = concat!(" The semaphore must be wrapped in an [`", doc_ptr!(), "`] to call this method. If")]
    /// the semaphore has been closed, this returns a [`TryAcquireError::Closed`]
    /// and a [`TryAcquireError::NoPermits`] if there are no permits left.
    /// Otherwise, this returns a [`OwnedSemaphorePermit`] representing the
    /// acquired permit.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;\n use karmaio::sync::error::TryAcquireError;")]
    ///
    /// # fn main() {
    #[doc = concat!(" let semaphore = ", doc_ptr!(), "::new(Semaphore::new(4));")]
    ///
    #[doc = concat!(" let permit_1 = ", doc_ptr!(), "::clone(&semaphore).try_acquire_many_owned(3).unwrap();")]
    /// assert_eq!(semaphore.available_permits(), 1);
    ///
    /// let permit_2 = semaphore.try_acquire_many_owned(2);
    /// assert_eq!(permit_2.err(), Some(TryAcquireError::NoPermits));
    /// # }
    /// ```
    ///
    #[doc = concat!(" [`", doc_ptr!(), "`]: ", doc_ptr_path!())]
    /// [`TryAcquireError::Closed`]: super::TryAcquireError::Closed
    /// [`TryAcquireError::NoPermits`]: super::TryAcquireError::NoPermits
    /// [`OwnedSemaphorePermit`]: super::OwnedSemaphorePermit
    pub fn try_acquire_many_owned(self: Shared<Self>, n: u32) -> Result<OwnedSemaphorePermit, TryAcquireError> {
        self.ll_sem.try_acquire(n as usize)?;
        Ok(OwnedSemaphorePermit {
            sem: self,
            permits: n as usize,
        })
    }

    /// Closes the semaphore.
    ///
    /// This prevents the semaphore from issuing new permits and notifies all pending waiters.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = " use karmaio::sync::error::TryAcquireError;"]
    ///
    /// # karmaio::Runtime::new().unwrap().block_on(async {
    #[doc = concat!(" let semaphore = ", doc_ptr!(), "::new(Semaphore::new(1));")]
    /// let semaphore2 = semaphore.clone();
    ///
    /// karmaio::runtime::spawn_local(async move {
    ///     let permit = semaphore.acquire_many(2).await;
    ///     assert!(permit.is_err());
    ///     println!("waiter received error");
    /// });
    ///
    /// println!("closing semaphore");
    /// semaphore2.close();
    ///
    /// // Cannot obtain more permits
    /// assert_eq!(semaphore2.try_acquire().err(), Some(TryAcquireError::Closed))
    /// # });
    /// ```
    pub fn close(&self) {
        self.ll_sem.close();
    }

    /// Returns true if the semaphore is closed
    pub fn is_closed(&self) -> bool {
        self.ll_sem.is_closed()
    }
}

shared_only! {
    impl Semaphore  {
        /// Acquires a permit from the semaphore, blocking the current thread until
        /// one is available.
        ///
        /// If the semaphore has been closed, this returns an [`AcquireError`].
        /// Otherwise, this returns a [`SemaphorePermit`] representing the
        /// acquired permit.
        ///
        /// This method is intended for use in synchronous code, such as inside
        /// [`spawn_blocking`] or when the semaphore is shared between asynchronous
        /// and synchronous code. It is the blocking equivalent of [`acquire`].
        ///
        /// # Panics
        ///
        /// This function panics if called within an asynchronous execution
        /// context.
        ///
        /// # Examples
        ///
        /// ```
        /// # {
        #[doc = concat!(" use ", doc_ptr_path!(), ";")]
        #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
        ///
        /// # karmaio::Runtime::new().unwrap().block_on(async {
        #[doc = concat!("     let semaphore = ", doc_ptr!(), "::new(Semaphore::new(2));")]
        ///
        ///     let semaphore2 = semaphore.clone();
        ///     let blocking_task = karmaio::runtime::spawn_blocking(move || {
        ///         // Inside a blocking context we cannot use `.await`, so we use
        ///         // `blocking_acquire` instead.
        ///         let _permit = semaphore2.blocking_acquire().unwrap();
        ///
        ///         // ... perform blocking work while holding the permit ...
        ///     });
        ///
        ///     blocking_task.await.unwrap();
        /// # });
        /// # }
        /// ```
        ///
        /// [`AcquireError`]: super::AcquireError
        /// [`SemaphorePermit`]: super::SemaphorePermit
        /// [`spawn_blocking`]: crate::runtime::spawn_blocking
        /// [`acquire`]: Semaphore::acquire
        #[track_caller]
        pub fn blocking_acquire(&self) -> Result<SemaphorePermit<'_>, AcquireError> {
            crate::sync::util::park::block_on("Semaphore::blocking_acquire", self.acquire())
        }

        /// Acquires `n` permits from the semaphore, blocking the current thread
        /// until they are available.
        ///
        /// If the semaphore has been closed, this returns an [`AcquireError`].
        /// Otherwise, this returns a [`SemaphorePermit`] representing the
        /// acquired permits.
        ///
        /// This method is the blocking equivalent of [`acquire_many`].
        ///
        /// # Panics
        ///
        /// This function panics if called within an asynchronous execution
        /// context.
        ///
        /// # Examples
        ///
        /// ```
        #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
        ///
        /// fn main() {
        ///     let semaphore = Semaphore::new(5);
        ///
        ///     let permit = semaphore.blocking_acquire_many(3).unwrap();
        ///     assert_eq!(semaphore.available_permits(), 2);
        /// }
        /// ```
        ///
        /// [`AcquireError`]: super::AcquireError
        /// [`SemaphorePermit`]: super::SemaphorePermit
        /// [`acquire_many`]: Semaphore::acquire_many
        #[track_caller]
        pub fn blocking_acquire_many(&self, n: u32) -> Result<SemaphorePermit<'_>, AcquireError> {
            crate::sync::util::park::block_on("Semaphore::blocking_acquire_many", self.acquire_many(n))
        }

        /// Acquires a permit from the semaphore, blocking the current thread until
        /// one is available.
        ///
        #[doc = concat!(" The semaphore must be wrapped in an [`", doc_ptr!(), "`] to call this method.")]
        /// If the semaphore has been closed, this returns an [`AcquireError`].
        /// Otherwise, this returns an [`OwnedSemaphorePermit`] representing the
        /// acquired permit.
        ///
        /// This method is the blocking equivalent of [`acquire_owned`].
        ///
        /// # Panics
        ///
        /// This function panics if called within an asynchronous execution
        /// context.
        ///
        /// # Examples
        ///
        /// ```
        #[doc = concat!(" use ", doc_ptr_path!(), ";")]
        #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
        ///
        /// fn main() {
        #[doc = concat!("     let semaphore = ", doc_ptr!(), "::new(Semaphore::new(2));")]
        ///
        ///     let permit = semaphore.clone().blocking_acquire_owned().unwrap();
        ///     assert_eq!(semaphore.available_permits(), 1);
        /// }
        /// ```
        ///
        #[doc = concat!(" [`", doc_ptr!(), "`]: ", doc_ptr_path!())]
        /// [`AcquireError`]: super::AcquireError
        /// [`OwnedSemaphorePermit`]: super::OwnedSemaphorePermit
        /// [`acquire_owned`]: Semaphore::acquire_owned
        #[track_caller]
        pub fn blocking_acquire_owned(self: Shared<Self>) -> Result<OwnedSemaphorePermit, AcquireError> {
            crate::sync::util::park::block_on("Semaphore::blocking_acquire_owned", self.acquire_owned())
        }

        /// Acquires `n` permits from the semaphore, blocking the current thread
        /// until they are available.
        ///
        #[doc = concat!(" The semaphore must be wrapped in an [`", doc_ptr!(), "`] to call this method.")]
        /// If the semaphore has been closed, this returns an [`AcquireError`].
        /// Otherwise, this returns an [`OwnedSemaphorePermit`] representing the
        /// acquired permits.
        ///
        /// This method is the blocking equivalent of [`acquire_many_owned`].
        ///
        /// # Panics
        ///
        /// This function panics if called within an asynchronous execution
        /// context.
        ///
        /// # Examples
        ///
        /// ```
        #[doc = concat!(" use ", doc_ptr_path!(), ";")]
        #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
        ///
        /// fn main() {
        #[doc = concat!("     let semaphore = ", doc_ptr!(), "::new(Semaphore::new(5));")]
        ///
        ///     let permit = semaphore.clone().blocking_acquire_many_owned(3).unwrap();
        ///     assert_eq!(semaphore.available_permits(), 2);
        /// }
        /// ```
        ///
        #[doc = concat!(" [`", doc_ptr!(), "`]: ", doc_ptr_path!())]
        /// [`AcquireError`]: super::AcquireError
        /// [`OwnedSemaphorePermit`]: super::OwnedSemaphorePermit
        /// [`acquire_many_owned`]: Semaphore::acquire_many_owned
        #[track_caller]
        pub fn blocking_acquire_many_owned(
            self: Shared<Self>,
            n: u32,
        ) -> Result<OwnedSemaphorePermit, AcquireError> {
            crate::sync::util::park::block_on("Semaphore::blocking_acquire_many_owned", self.acquire_many_owned(n))
        }
    }
}

impl<'a> SemaphorePermit<'a> {
    /// Forgets the permit **without** releasing it back to the semaphore.
    /// This can be used to reduce the amount of permits available from a
    /// semaphore.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    #[doc = concat!(" let sem = ", doc_ptr!(), "::new(Semaphore::new(10));")]
    /// {
    ///     let permit = sem.try_acquire_many(5).unwrap();
    ///     assert_eq!(sem.available_permits(), 5);
    ///     permit.forget();
    /// }
    ///
    /// // Since we forgot the permit, available permits won't go back to its initial value
    /// // even after the permit is dropped.
    /// assert_eq!(sem.available_permits(), 5);
    /// ```
    pub fn forget(mut self) {
        self.permits = 0;
    }

    /// Merge two [`SemaphorePermit`] instances together, consuming `other`
    /// without releasing the permits it holds.
    ///
    /// Permits held by both `self` and `other` are released when `self` drops.
    ///
    /// # Panics
    ///
    /// This function panics if permits from different [`Semaphore`] instances
    /// are merged.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    #[doc = concat!(" let sem = ", doc_ptr!(), "::new(Semaphore::new(10));")]
    /// let mut permit = sem.try_acquire().unwrap();
    ///
    /// for _ in 0..9 {
    ///     let _permit = sem.try_acquire().unwrap();
    ///     // Merge individual permits into a single one.
    ///     permit.merge(_permit)
    /// }
    ///
    /// assert_eq!(sem.available_permits(), 0);
    ///
    /// // Release all permits in a single batch.
    /// drop(permit);
    ///
    /// assert_eq!(sem.available_permits(), 10);
    /// ```
    #[track_caller]
    pub fn merge(&mut self, mut other: Self) {
        assert!(
            std::ptr::eq(self.sem, other.sem),
            "merging permits from different semaphore instances"
        );
        self.permits = self
            .permits
            .checked_add(other.permits)
            .expect("number of permits overflowed");
        other.permits = 0;
    }

    /// Splits `n` permits from `self` and returns a new [`SemaphorePermit`] instance that holds `n` permits.
    ///
    /// If there are insufficient permits and it's not possible to reduce by `n`, returns `None`.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    #[doc = concat!(" let sem = ", doc_ptr!(), "::new(Semaphore::new(3));")]
    ///
    /// let mut p1 = sem.try_acquire_many(3).unwrap();
    /// let p2 = p1.split(1).unwrap();
    ///
    /// assert_eq!(p1.num_permits(), 2);
    /// assert_eq!(p2.num_permits(), 1);
    /// ```
    pub fn split(&mut self, n: usize) -> Option<Self> {
        if n > self.permits {
            return None;
        }

        self.permits -= n;

        Some(Self {
            sem: self.sem,
            permits: n,
        })
    }

    /// Returns the [`Semaphore`] from which this permit was acquired.
    pub fn semaphore(&self) -> &Semaphore {
        self.sem
    }

    /// Returns the number of permits held by `self`.
    pub fn num_permits(&self) -> usize {
        self.permits
    }
}

impl OwnedSemaphorePermit {
    /// Forgets the permit **without** releasing it back to the semaphore.
    /// This can be used to reduce the amount of permits available from a
    /// semaphore.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    #[doc = concat!(" let sem = ", doc_ptr!(), "::new(Semaphore::new(10));")]
    /// {
    ///     let permit = sem.clone().try_acquire_many_owned(5).unwrap();
    ///     assert_eq!(sem.available_permits(), 5);
    ///     permit.forget();
    /// }
    ///
    /// // Since we forgot the permit, available permits won't go back to its initial value
    /// // even after the permit is dropped.
    /// assert_eq!(sem.available_permits(), 5);
    /// ```
    pub fn forget(mut self) {
        self.permits = 0;
    }

    /// Merge two [`OwnedSemaphorePermit`] instances together, consuming `other`
    /// without releasing the permits it holds.
    ///
    /// Permits held by both `self` and `other` are released when `self` drops.
    ///
    /// # Panics
    ///
    /// This function panics if permits from different [`Semaphore`] instances
    /// are merged.
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    #[doc = concat!(" let sem = ", doc_ptr!(), "::new(Semaphore::new(10));")]
    /// let mut permit = sem.clone().try_acquire_owned().unwrap();
    ///
    /// for _ in 0..9 {
    ///     let _permit = sem.clone().try_acquire_owned().unwrap();
    ///     // Merge individual permits into a single one.
    ///     permit.merge(_permit)
    /// }
    ///
    /// assert_eq!(sem.available_permits(), 0);
    ///
    /// // Release all permits in a single batch.
    /// drop(permit);
    ///
    /// assert_eq!(sem.available_permits(), 10);
    /// ```
    #[track_caller]
    pub fn merge(&mut self, mut other: Self) {
        assert!(
            Shared::ptr_eq(&self.sem, &other.sem),
            "merging permits from different semaphore instances"
        );
        self.permits = self
            .permits
            .checked_add(other.permits)
            .expect("number of permits overflowed");
        other.permits = 0;
    }

    /// Splits `n` permits from `self` and returns a new [`OwnedSemaphorePermit`] instance that holds `n` permits.
    ///
    /// If there are insufficient permits and it's not possible to reduce by `n`, returns `None`.
    ///
    /// # Note
    ///
    #[doc = concat!(" It will clone the owned `", doc_ptr!(), "<Semaphore>` to construct the new instance.")]
    ///
    /// # Examples
    ///
    /// ```
    #[doc = concat!(" use ", doc_ptr_path!(), ";")]
    #[doc = concat!(" use karmaio::sync::", flavor_name!(), "::Semaphore;")]
    ///
    #[doc = concat!(" let sem = ", doc_ptr!(), "::new(Semaphore::new(3));")]
    ///
    /// let mut p1 = sem.try_acquire_many_owned(3).unwrap();
    /// let p2 = p1.split(1).unwrap();
    ///
    /// assert_eq!(p1.num_permits(), 2);
    /// assert_eq!(p2.num_permits(), 1);
    /// ```
    pub fn split(&mut self, n: usize) -> Option<Self> {
        if n > self.permits {
            return None;
        }

        self.permits -= n;

        Some(Self {
            sem: self.sem.clone(),
            permits: n,
        })
    }

    /// Returns the [`Semaphore`] from which this permit was acquired.
    pub fn semaphore(&self) -> &Shared<Semaphore> {
        &self.sem
    }

    /// Returns the number of permits held by `self`.
    pub fn num_permits(&self) -> usize {
        self.permits
    }
}

impl Drop for SemaphorePermit<'_> {
    fn drop(&mut self) {
        self.sem.add_permits(self.permits);
    }
}

impl Drop for OwnedSemaphorePermit {
    fn drop(&mut self) {
        self.sem.add_permits(self.permits);
    }
}
