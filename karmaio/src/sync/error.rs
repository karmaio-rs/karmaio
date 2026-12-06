// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

//! Error types for the synchronization primitives.
//!
//! Both flavours return the same error types, so code that matches on errors
//! works with [`shared`](super::shared) and [`local`](super::local) alike.
//! This module is the only public home of these types. Errors for a channel
//! live in the module named after it, such as [`mpsc::SendError`], and the
//! semaphore, mutex and read-write lock errors are at the module root.

pub mod broadcast;
pub mod mpsc;
pub mod oneshot;
pub mod watch;

use std::{error::Error, fmt};

/// Error returned by [`Semaphore::try_acquire`] and the other `try_acquire*`
/// methods.
///
/// [`Semaphore::try_acquire`]: super::shared::Semaphore::try_acquire
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum TryAcquireError {
    /// The semaphore has been closed and cannot issue new permits.
    Closed,

    /// The semaphore has no available permits.
    NoPermits,
}

impl TryAcquireError {
    /// Returns `true` if the semaphore was closed.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Closed)
    }

    /// Returns `true` if the semaphore had no available permits.
    #[must_use]
    pub fn is_no_permits(&self) -> bool {
        matches!(self, Self::NoPermits)
    }
}

impl fmt::Display for TryAcquireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Closed => "semaphore closed",
            Self::NoPermits => "no permits available",
        })
    }
}

impl Error for TryAcquireError {}

/// Error returned by [`Semaphore::acquire`] and the other `acquire*` methods.
///
/// Acquiring only fails once the semaphore has been closed.
///
/// [`Semaphore::acquire`]: super::shared::Semaphore::acquire
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct AcquireError(());

impl AcquireError {
    pub(crate) const fn new() -> Self {
        Self(())
    }
}

impl fmt::Display for AcquireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("semaphore closed")
    }
}

impl Error for AcquireError {}

/// Error returned by `try_lock` on a `Mutex`, and by `try_read` and
/// `try_write` on an `RwLock`.
///
/// The operation fails when the lock is held in a conflicting mode.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct TryLockError(());

impl TryLockError {
    pub(crate) const fn new() -> Self {
        Self(())
    }
}

impl fmt::Display for TryLockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("operation would block")
    }
}

impl Error for TryLockError {}
