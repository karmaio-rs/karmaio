// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

use std::{
    fmt,
    future::Future,
    pin::pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use crate::{sync::shared::Notify, task::JoinHandle};

/// Counts running tasks so a graceful shutdown can wait for all of them.
///
/// Spawn work through the tracker, or wrap it with
/// [`track_future`](TaskTracker::track_future) or a
/// [`token`](TaskTracker::token). When shutting down, [`close`](TaskTracker::close)
/// the tracker and await [`wait`](TaskTracker::wait): it completes once the
/// tracker is closed and every tracked task has finished.
///
/// Unlike a [`JoinSet`](crate::runtime::JoinSet), the tracker does not keep
/// task results, so finished tasks free their memory right away, and it can
/// be cloned and shared between runtimes. Closing does not stop new tasks from
/// being tracked: it only lets `wait` complete once the count reaches zero.
///
/// Tell tasks to stop with a separate signal, such as a
/// [`CancellationToken`](crate::runtime::CancellationToken) or a channel.
///
/// ```
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// use karmaio::runtime::TaskTracker;
///
/// let tracker = TaskTracker::new();
/// for i in 0..3 {
///     tracker.spawn(async move { i });
/// }
/// tracker.close();
/// tracker.wait().await;
/// assert!(tracker.is_empty());
/// # });
/// ```
#[derive(Clone, Default)]
pub struct TaskTracker {
    inner: Arc<Inner>,
}

/// Keeps a [`TaskTracker`] from completing [`wait`](TaskTracker::wait) until
/// the token is dropped.
#[must_use = "the task is untracked as soon as the token is dropped"]
#[derive(Debug)]
pub struct TaskTrackerToken {
    tracker: TaskTracker,
}

#[derive(Default)]
struct Inner {
    /// Bit 0 is the closed flag; the remaining bits count tracked tasks.
    state: AtomicUsize,
    on_last_exit: Notify,
}

const CLOSED: usize = 1;
const ONE_TASK: usize = 2;

impl Inner {
    fn is_closed_and_empty(&self) -> bool {
        // Acquire pairs with the release in `set_closed` and `drop_task`.
        self.state.load(Ordering::Acquire) == CLOSED
    }

    fn set_closed(&self) -> bool {
        // AcqRel makes the closed bit act like a lock, so a `reopen` that
        // returns `true` sees everything that happened before `close`.
        let state = self.state.fetch_or(CLOSED, Ordering::AcqRel);
        if state == 0 {
            self.notify_now();
        }
        state & CLOSED == 0
    }

    fn set_open(&self) -> bool {
        self.state.fetch_and(!CLOSED, Ordering::AcqRel) & CLOSED == CLOSED
    }

    fn add_task(&self) {
        self.state.fetch_add(ONE_TASK, Ordering::Relaxed);
    }

    fn drop_task(&self) {
        // The last task of a closed tracker leaves.
        if self.state.fetch_sub(ONE_TASK, Ordering::Release) == CLOSED | ONE_TASK {
            self.notify_now();
        }
    }

    #[cold]
    fn notify_now(&self) {
        // Pairs with the release in every earlier `drop_task`, so waiters see
        // everything the tracked tasks did before finishing.
        std::sync::atomic::fence(Ordering::Acquire);
        self.on_last_exit.notify_waiters();
    }
}

impl TaskTracker {
    /// Creates an open tracker with no tasks.
    pub fn new() -> Self {
        Self::default()
    }

    /// Waits until the tracker is closed and holds no tasks.
    ///
    /// Completes immediately if that is already the case. Reopening the
    /// tracker does not wake waiters that are already waiting.
    pub async fn wait(&self) {
        // Register before checking the state, so a notification sent in
        // between is not missed.
        let mut notified = pin!(self.inner.on_last_exit.notified());
        notified.as_mut().enable();
        if self.inner.is_closed_and_empty() {
            return;
        }
        notified.await;
    }

    /// Closes the tracker, letting [`wait`](Self::wait) complete once it is
    /// empty. Returns `true` if it was open.
    pub fn close(&self) -> bool {
        self.inner.set_closed()
    }

    /// Reopens a closed tracker. Returns `true` if it was closed.
    pub fn reopen(&self) -> bool {
        self.inner.set_open()
    }

    /// Returns `true` if the tracker is closed.
    pub fn is_closed(&self) -> bool {
        self.inner.state.load(Ordering::Acquire) & CLOSED == CLOSED
    }

    /// Returns the number of tracked tasks.
    pub fn len(&self) -> usize {
        self.inner.state.load(Ordering::Acquire) / ONE_TASK
    }

    /// Returns `true` if no task is tracked.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Spawns `future` as a tracked local task on the current runtime.
    ///
    /// # Panics
    ///
    /// Panics if called outside a runtime.
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + 'static,
        F::Output: 'static,
    {
        crate::runtime::spawn_local(self.track_future(future))
    }

    /// Runs `f` on the blocking thread pool as a tracked task.
    ///
    /// # Panics
    ///
    /// Panics if called outside a runtime.
    pub fn spawn_blocking<F, T>(&self, f: F) -> JoinHandle<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        let token = self.token();
        crate::runtime::spawn_blocking(move || {
            let _token = token;
            f()
        })
    }

    /// Tracks `future` until it completes or is dropped.
    ///
    /// The future counts as tracked from this call on, before it is first
    /// polled.
    pub fn track_future<F: Future>(&self, future: F) -> impl Future<Output = F::Output> + use<F> {
        let token = self.token();
        async move {
            let _token = token;
            future.await
        }
    }

    /// Returns a token that counts as one tracked task until dropped.
    pub fn token(&self) -> TaskTrackerToken {
        self.inner.add_task();
        TaskTrackerToken { tracker: self.clone() }
    }

    /// Returns `true` if both trackers are clones of the same tracker.
    pub fn ptr_eq(left: &Self, right: &Self) -> bool {
        Arc::ptr_eq(&left.inner, &right.inner)
    }
}

impl fmt::Debug for TaskTracker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskTracker")
            .field("len", &self.len())
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl TaskTrackerToken {
    /// Returns the tracker this token belongs to.
    pub fn task_tracker(&self) -> &TaskTracker {
        &self.tracker
    }
}

impl Drop for TaskTrackerToken {
    fn drop(&mut self) {
        self.tracker.inner.drop_task();
    }
}

#[cfg(test)]
mod tests {
    use std::{thread, time::Duration};

    use super::TaskTracker;
    use crate::{runtime::Runtime, time::sleep};

    #[test]
    fn wait_completes_after_close_and_last_task() {
        Runtime::new().unwrap().block_on(async {
            let tracker = TaskTracker::new();
            tracker.spawn(sleep(Duration::from_millis(10)));
            tracker.spawn_blocking(|| thread::sleep(Duration::from_millis(10)));
            assert_eq!(tracker.len(), 2);

            tracker.close();
            tracker.wait().await;
            assert!(tracker.is_empty());
        });
    }

    #[test]
    fn open_tracker_does_not_complete_wait() {
        Runtime::new().unwrap().block_on(async {
            let tracker = TaskTracker::new();
            let timed_out = crate::time::timeout(Duration::from_millis(10), tracker.wait()).await;
            assert!(timed_out.is_err(), "an open tracker must not complete wait");
            assert!(tracker.close());
            tracker.wait().await;
        });
    }

    #[test]
    fn tracks_tasks_on_other_runtimes() {
        let tracker = TaskTracker::new();
        let worker = {
            let token = tracker.token();
            thread::spawn(move || {
                Runtime::new().unwrap().block_on(async move {
                    sleep(Duration::from_millis(10)).await;
                    drop(token);
                });
            })
        };
        Runtime::new().unwrap().block_on(async {
            tracker.close();
            tracker.wait().await;
        });
        worker.join().unwrap();
    }
}
