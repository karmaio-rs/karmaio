use std::fmt;

use crate::task::{Id, raw::RawTask};

/// A handle that can abort a spawned task, without the right to await it.
///
/// Get one from [`JoinHandle::abort_handle`](crate::JoinHandle::abort_handle).
/// Unlike a [`JoinHandle`](crate::JoinHandle), it can be cloned. Dropping it
/// does nothing to the task.
///
/// An `AbortHandle` is `Send` and `Sync`, so any thread can abort the task.
/// The task still finishes on its own runtime.
pub struct AbortHandle {
    raw: RawTask,
}

impl AbortHandle {
    /// Creates a handle that holds its own reference to the task.
    pub(crate) fn new(raw: RawTask) -> Self {
        raw.header().state.ref_inc();
        Self { raw }
    }

    /// Requests cancellation of the task.
    ///
    /// The task stops at its next scheduling point; a task that is currently
    /// being polled finishes that poll first. Awaiting its
    /// [`JoinHandle`](crate::JoinHandle) then returns a cancelled
    /// [`JoinError`](crate::JoinError), unless the task had already
    /// completed. Aborting a finished task does nothing.
    pub fn abort(&self) {
        self.raw.cancel();
    }

    /// Returns `true` once the task has completed, been cancelled or panicked.
    pub fn is_finished(&self) -> bool {
        self.raw.header().state.get_snapshot().is_complete()
    }

    /// Returns the [`Id`] of the task.
    pub fn id(&self) -> Id {
        self.raw.header().id
    }
}

impl Clone for AbortHandle {
    fn clone(&self) -> Self {
        Self::new(self.raw)
    }
}

impl Drop for AbortHandle {
    fn drop(&mut self) {
        self.raw.drop_reference();
    }
}

impl fmt::Debug for AbortHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AbortHandle").field("id", &self.id()).finish()
    }
}

// SAFETY: an `AbortHandle` only reads the atomic task state and requests
// cancellation, which goes through the `Send + Sync` scheduler. It never
// touches the future or its output.
unsafe impl Send for AbortHandle {}
// SAFETY: see the `Send` impl; every method takes `&self` and is thread-safe.
unsafe impl Sync for AbortHandle {}
