use std::{
    fmt,
    pin::Pin,
    task::{Context, Poll},
};

use crate::task::{AbortHandle, Id, JoinError, JoinHandle};

/// A [`JoinHandle`] that aborts its task when dropped.
///
/// A plain `JoinHandle` detaches on drop and the task keeps running. Wrap it
/// in an `AbortOnDropHandle` to tie the task's lifetime to the handle, for
/// example to stop a background task when the struct that owns it goes away.
///
/// Awaiting the handle yields the task's result, like the inner `JoinHandle`.
///
/// ```
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// use karmaio::runtime::{AbortOnDropHandle, spawn_local};
///
/// let task = AbortOnDropHandle::new(spawn_local(std::future::pending::<()>()));
/// let abort = task.abort_handle();
/// drop(task);
/// karmaio::runtime::yield_now().await;
/// assert!(abort.is_finished());
/// # });
/// ```
#[must_use = "dropping an AbortOnDropHandle aborts the task"]
pub struct AbortOnDropHandle<T>(Option<JoinHandle<T>>);

impl<T> AbortOnDropHandle<T> {
    /// Wraps `handle` so that dropping the wrapper aborts the task.
    pub fn new(handle: JoinHandle<T>) -> Self {
        Self(Some(handle))
    }

    /// Requests cancellation of the task. See [`JoinHandle::abort`].
    pub fn abort(&self) {
        self.handle().abort();
    }

    /// Returns `true` once the task has completed, been cancelled or panicked.
    pub fn is_finished(&self) -> bool {
        self.handle().is_finished()
    }

    /// Returns a cloneable handle that can abort the task but not await it.
    pub fn abort_handle(&self) -> AbortHandle {
        self.handle().abort_handle()
    }

    /// Returns the [`Id`] of the task.
    pub fn id(&self) -> Id {
        self.handle().id()
    }

    /// Unwraps the inner [`JoinHandle`] without aborting the task.
    pub fn detach(mut self) -> JoinHandle<T> {
        self.0.take().expect("handle is only taken by detach")
    }

    fn handle(&self) -> &JoinHandle<T> {
        self.0.as_ref().expect("handle is only taken by detach")
    }
}

impl<T> Drop for AbortOnDropHandle<T> {
    fn drop(&mut self) {
        if let Some(handle) = &self.0 {
            handle.abort();
        }
    }
}

impl<T> Future for AbortOnDropHandle<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(self.0.as_mut().expect("handle is only taken by detach")).poll(cx)
    }
}

impl<T> From<JoinHandle<T>> for AbortOnDropHandle<T> {
    fn from(handle: JoinHandle<T>) -> Self {
        Self::new(handle)
    }
}

impl<T> fmt::Debug for AbortOnDropHandle<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AbortOnDropHandle").field("id", &self.id()).finish()
    }
}

#[cfg(test)]
mod tests {
    use std::future::pending;

    use super::AbortOnDropHandle;
    use crate::runtime::{Runtime, spawn_local, yield_now};

    #[test]
    fn detach_keeps_the_task_running() {
        Runtime::new().unwrap().block_on(async {
            let task = AbortOnDropHandle::new(spawn_local(async {
                yield_now().await;
                5
            }));
            let handle = task.detach();
            assert_eq!(handle.await.unwrap(), 5);
        });
    }

    #[test]
    fn drop_aborts_the_task() {
        Runtime::new().unwrap().block_on(async {
            let task = AbortOnDropHandle::new(spawn_local(pending::<()>()));
            let abort = task.abort_handle();
            drop(task);
            yield_now().await;
            assert!(abort.is_finished());
        });
    }
}
