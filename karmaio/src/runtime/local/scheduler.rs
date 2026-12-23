use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    future::Future,
    sync::{Arc, Mutex},
    task::Waker,
};

use crate::{
    driver::Wakeup,
    runtime::{
        Schedule,
        local::{CURRENT_SCHEDULER, queue::LocalTaskQueue},
    },
    task::{JoinHandle, OwnedTask, RunOutcome, Task, TaskId, new_owned_task},
};

/// The scheduler for a single-threaded (current-thread) runtime.
///
/// It maintains a local task queue for work on the owning thread and a
/// remote queue for tasks scheduled from other threads (via wakers or
/// `Handle`-style APIs).
///
/// Remote work is drained at the start of each "tick" before running local tasks.
pub(crate) struct Scheduler {
    pub(crate) tasks: LocalTaskQueue<ScheduleHandle>,
    remote: RemoteTaskQueue,
    owned: RefCell<HashMap<TaskId, OwnedTask<ScheduleHandle>>>,
    /// Wakers of tasks that yielded, woken after the next driver turn.
    deferred: RefCell<Vec<Waker>>,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self {
            tasks: LocalTaskQueue::default(),
            remote: RemoteTaskQueue::default(),
            owned: RefCell::new(HashMap::new()),
            deferred: RefCell::new(Vec::new()),
        }
    }
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Scheduler {
    pub(crate) fn set_wakeup(&mut self, wakeup: Wakeup) {
        self.remote.wakeup = Some(wakeup);
    }

    pub(crate) fn handle(&self) -> ScheduleHandle {
        ScheduleHandle {
            remote: self.remote.clone(),
        }
    }

    /// Perform scheduler tick preparation: drain any tasks that were
    /// scheduled from other threads (or outside the current scheduler
    /// context) into the local task queue.
    ///
    /// This must be called at the very beginning of every scheduler tick,
    /// before running any local tasks. This ensures remote work is picked
    /// up promptly and matches patterns used in other single-threaded
    /// completion-based runtimes.
    pub(crate) fn tick(&self) {
        self.remote.drain_into(&self.tasks);
    }

    /// Wakes `waker` only after the driver has been polled again.
    pub(crate) fn defer(&self, waker: &Waker) {
        let mut deferred = self.deferred.borrow_mut();
        // A task that yields in a loop registers the same waker each time.
        if !deferred.last().is_some_and(|last| last.will_wake(waker)) {
            deferred.push(waker.clone());
        }
    }

    /// Whether a yielded task is waiting for the next driver turn.
    pub(crate) fn has_deferred(&self) -> bool {
        !self.deferred.borrow().is_empty()
    }

    /// Wakes every task that yielded before the last driver turn.
    pub(crate) fn wake_deferred(&self) {
        // Take the list first: waking may re-enter `defer`.
        let deferred = std::mem::take(&mut *self.deferred.borrow_mut());
        deferred.into_iter().for_each(Waker::wake);
    }

    pub(crate) fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + 'static,
        F::Output: 'static,
    {
        let (task, join, owned) = new_owned_task(future, self.handle());
        let replaced = self.owned.borrow_mut().insert(owned.id(), owned);
        debug_assert!(replaced.is_none());
        self.tasks.push_back(task);
        join
    }

    pub(crate) fn run_task(&self, task: Task<ScheduleHandle>) {
        // Every task poll starts with a fresh cooperative budget.
        let id = task.id();
        let outcome = crate::runtime::coop::budget(|| task.run());
        if outcome == RunOutcome::Finished {
            let owned = self.owned.borrow_mut().remove(&id);
            drop(owned);
        }
    }

    /// Drop queued tasks while the driver remains alive so their detached
    /// operation state can be handed back to the backend during shutdown.
    pub(crate) fn shutdown(&mut self) {
        if self.owned.get_mut().is_empty() {
            self.remote.shutdown();
            self.tasks.clear();
            return;
        }

        // Request cancellation while the remote queue remains open. Idle tasks
        // are notified into that queue because shutdown runs outside the scoped
        // scheduler context.
        for task in self.owned.get_mut().values() {
            task.abort();
        }

        // Every unfinished task is now either already notified or was notified
        // by abort. Drive those notifications on the owner thread until each
        // future has been consumed and its scheduler-owned reference released.
        while !self.owned.get_mut().is_empty() {
            self.remote.drain_into(&self.tasks);
            let task = self
                .tasks
                .pop_front()
                .expect("cancelled task missing scheduler notification");
            self.run_task(task);
        }

        self.remote.shutdown();
        self.tasks.clear();
    }
}

#[derive(Clone)]
pub(crate) struct ScheduleHandle {
    remote: RemoteTaskQueue,
}

impl Schedule for ScheduleHandle {
    fn schedule(&self, task: Task<Self>) {
        if self.is_current() {
            CURRENT_SCHEDULER.with(|scheduler| scheduler.tasks.push_back(task));
        } else {
            self.remote.push_back(task);
        }
    }

    fn yield_now(&self, task: Task<Self>) {
        self.schedule(task);
    }
}

impl ScheduleHandle {
    /// Whether this thread is running the scheduler that owns the task.
    ///
    /// A scheduler never leaves its thread, so finding it in this thread's
    /// context is enough. Comparing thread ids as well would clone the
    /// `Arc` behind `thread::current()` on every wake.
    fn is_current(&self) -> bool {
        CURRENT_SCHEDULER.is_set() && CURRENT_SCHEDULER.with(|scheduler| self.remote.is_same_queue(&scheduler.remote))
    }
}

/// Shared remote run queue used by wakers and other threads.
///
/// The queue lives behind an `Arc` so `ScheduleHandle` (stored inside every
/// task) can push from any thread. That creates a potential cycle:
/// `Arc → Task → ScheduleHandle → Arc`. [`RemoteTaskQueue::shutdown`] and
/// [`Drop`] for the storage break that cycle at runtime teardown.
#[derive(Clone)]
struct RemoteTaskQueue {
    // The queue itself is required to transfer `Task` objects from other threads
    // into the thread-local run queue. Even with a perfect wakeup, the scheduled
    // task handle must be stored somewhere that the owner thread can drain.
    // This is still needed as long as we allow `Task` / wakers to be `Send`.
    inner: Arc<RemoteQueueInner>,
    /// Optional wakeup token. When present, a push from a remote thread will
    /// use it to promptly wake the owner runtime's poller.
    wakeup: Option<Wakeup>,
}

struct RemoteQueueInner {
    state: Mutex<RemoteQueueState>,
}

enum RemoteQueueState {
    Open(VecDeque<Task<ScheduleHandle>>),
    Closed,
}

impl Default for RemoteTaskQueue {
    fn default() -> Self {
        Self {
            inner: Arc::new(RemoteQueueInner {
                state: Mutex::new(RemoteQueueState::Open(VecDeque::new())),
            }),
            wakeup: None,
        }
    }
}

impl RemoteTaskQueue {
    fn is_same_queue(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    fn push_back(&self, task: Task<ScheduleHandle>) {
        let rejected = {
            let mut state = self.inner.state.lock().expect("remote task queue poisoned");
            match &mut *state {
                RemoteQueueState::Open(queue) => {
                    queue.push_back(task);
                    None
                }
                RemoteQueueState::Closed => Some(task),
            }
        };

        if let Some(task) = rejected {
            // A task destructor may wake another task. Run it after releasing
            // the queue lock so scheduling remains reentrant during shutdown.
            drop(task);
            return;
        }

        if let Some(w) = &self.wakeup {
            w.wake();
        }
    }

    fn drain_into(&self, local: &LocalTaskQueue<ScheduleHandle>) {
        let queued = {
            let mut state = self.inner.state.lock().expect("remote task queue poisoned");
            match &mut *state {
                RemoteQueueState::Open(queue) => std::mem::take(queue),
                RemoteQueueState::Closed => VecDeque::new(),
            }
        };

        for task in queued {
            local.push_back(task);
        }
    }

    /// Mark the remote queue closed and drop all queued tasks.
    ///
    /// Called from [`Scheduler`]'s `Drop` to break the
    /// `Arc → Task → ScheduleHandle → Arc` cycle before the scheduler's
    /// `Arc` clone is released.
    fn shutdown(&self) {
        let queued = {
            let mut state = self.inner.state.lock().expect("remote task queue poisoned");
            match std::mem::replace(&mut *state, RemoteQueueState::Closed) {
                RemoteQueueState::Open(queue) => queue,
                RemoteQueueState::Closed => VecDeque::new(),
            }
        };

        // Dropping a task can execute arbitrary future destructors. Keep that
        // work outside the mutex so a destructor may safely wake another task.
        drop(queued);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};

    use crate::task::new_task;

    use super::{RemoteQueueInner, RemoteTaskQueue, ScheduleHandle, Scheduler};

    struct LockQueueOnDrop {
        inner: Arc<RemoteQueueInner>,
        lock_reentered: mpsc::Sender<()>,
    }

    impl std::future::Future for LockQueueOnDrop {
        type Output = ();

        fn poll(self: std::pin::Pin<&mut Self>, _cx: &mut std::task::Context<'_>) -> std::task::Poll<()> {
            std::task::Poll::Pending
        }
    }

    impl Drop for LockQueueOnDrop {
        fn drop(&mut self) {
            let guard = self
                .inner
                .state
                .try_lock()
                .expect("task destructor should run after unlocking the queue");
            drop(guard);
            self.lock_reentered.send(()).expect("report queue reentry");
        }
    }

    #[test]
    fn a_task_is_released_by_the_run_that_finishes_it() {
        let scheduler = Scheduler::default();
        let run_next = || {
            scheduler.tick();
            scheduler.run_task(scheduler.tasks.pop_front().expect("a task is queued"));
            scheduler.owned.borrow().len()
        };

        let mut polled = false;
        let _join = scheduler.spawn(std::future::poll_fn(move |cx| {
            if std::mem::replace(&mut polled, true) {
                return std::task::Poll::Ready(());
            }
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }));
        assert_eq!(run_next(), 1);
        assert_eq!(run_next(), 0);

        let _join = scheduler.spawn(async { panic!("expected") });
        assert_eq!(run_next(), 0);

        // Aborted before its first run.
        let join = scheduler.spawn(std::future::pending::<()>());
        join.abort();
        assert_eq!(run_next(), 0);

        // Aborted by its own run.
        let abort = std::rc::Rc::new(std::cell::OnceCell::<crate::task::AbortHandle>::new());
        let join = scheduler.spawn({
            let abort = abort.clone();
            std::future::poll_fn(move |_| {
                abort.get().expect("set before the run").abort();
                std::task::Poll::<()>::Pending
            })
        });
        assert!(abort.set(join.abort_handle()).is_ok());
        assert_eq!(run_next(), 0);
    }

    #[test]
    fn shutdown_drops_queued_tasks_after_unlocking() {
        let remote = RemoteTaskQueue::default();
        let scheduler = ScheduleHandle { remote: remote.clone() };
        let (lock_reentered_tx, lock_reentered_rx) = mpsc::channel();
        let (task, join) = new_task(
            LockQueueOnDrop {
                inner: Arc::clone(&remote.inner),
                lock_reentered: lock_reentered_tx,
            },
            scheduler,
        );
        drop(join);
        remote.push_back(task);

        remote.shutdown();

        lock_reentered_rx
            .recv()
            .expect("task destructor should reenter the queue lock");
    }
}
