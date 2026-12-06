use std::{
    collections::VecDeque,
    fmt,
    future::{Future, poll_fn},
    panic,
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
};

use crate::{
    slab::Slab,
    task::{AbortHandle, Id, JoinError, JoinHandle},
};

/// A collection of tasks spawned on the current runtime, joined in the order
/// they finish.
///
/// Tasks are spawned with [`JoinSet::spawn`] (a local task, no `Send` bound)
/// or [`JoinSet::spawn_blocking`]. [`JoinSet::join_next`] waits for any of
/// them to finish and returns its result.
///
/// Dropping a `JoinSet` aborts every task still in it. Use
/// [`JoinSet::detach_all`] to let them keep running instead.
///
/// ```
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// use karmaio::runtime::JoinSet;
///
/// let mut set = JoinSet::new();
/// for i in 0..3 {
///     set.spawn(async move { i * 2 });
/// }
///
/// let mut seen = Vec::new();
/// while let Some(result) = set.join_next().await {
///     seen.push(result.unwrap());
/// }
/// seen.sort();
/// assert_eq!(seen, [0, 2, 4]);
/// # });
/// ```
pub struct JoinSet<T> {
    entries: Slab<Entry<T>>,
    /// Keys taken from the shared ready list that have not been polled yet.
    pending: VecDeque<usize>,
    ready: Arc<ReadyList>,
}

struct Entry<T> {
    handle: JoinHandle<T>,
    notifier: Arc<EntryWaker>,
    waker: Waker,
}

/// Keys of entries whose task may have finished, plus the waker of the task
/// awaiting the set. Shared with entry wakers, which may run on any thread.
#[derive(Default)]
struct ReadyList {
    state: Mutex<ReadyState>,
}

#[derive(Default)]
struct ReadyState {
    keys: Vec<usize>,
    waker: Option<Waker>,
}

impl ReadyList {
    fn lock(&self) -> std::sync::MutexGuard<'_, ReadyState> {
        // Nothing panics while holding the lock, but never let a poisoned
        // lock take the set down with it.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The waker given to one entry's [`JoinHandle`].
struct EntryWaker {
    key: usize,
    /// Set while the key sits in a ready list, so repeated wakes queue it once.
    queued: AtomicBool,
    ready: Arc<ReadyList>,
}

impl Wake for EntryWaker {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if self.queued.swap(true, Ordering::AcqRel) {
            return;
        }
        let waker = {
            let mut state = self.ready.lock();
            state.keys.push(self.key);
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> JoinSet<T> {
    /// Creates an empty `JoinSet`.
    pub fn new() -> Self {
        Self {
            entries: Slab::with_capacity(0),
            pending: VecDeque::new(),
            ready: Arc::default(),
        }
    }

    /// Returns the number of tasks in the set, finished or not, that have not
    /// been joined yet.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if the set holds no tasks.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Spawns `future` as a local task on the current runtime and adds it to
    /// the set.
    ///
    /// # Panics
    ///
    /// Panics if called outside a runtime.
    pub fn spawn<F>(&mut self, future: F) -> AbortHandle
    where
        F: Future<Output = T> + 'static,
        T: 'static,
    {
        self.insert(crate::runtime::spawn_local(future))
    }

    /// Runs `f` on the blocking thread pool and adds it to the set.
    ///
    /// # Panics
    ///
    /// Panics if called outside a runtime.
    pub fn spawn_blocking<F>(&mut self, f: F) -> AbortHandle
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        self.insert(crate::runtime::spawn_blocking(f))
    }

    fn insert(&mut self, handle: JoinHandle<T>) -> AbortHandle {
        let abort = handle.abort_handle();
        let entry = self.entries.vacant_entry();
        let key = entry.key();
        // A new entry starts queued: its first poll registers the waker.
        let notifier = Arc::new(EntryWaker {
            key,
            queued: AtomicBool::new(true),
            ready: Arc::clone(&self.ready),
        });
        entry.insert(Entry {
            handle,
            waker: Waker::from(Arc::clone(&notifier)),
            notifier,
        });
        self.pending.push_back(key);
        abort
    }

    /// Waits for any task in the set to finish and returns its result, or
    /// `None` once the set is empty.
    ///
    /// Cancel safe: if the future is dropped before completing, no result is
    /// lost and the task stays in the set.
    pub async fn join_next(&mut self) -> Option<Result<T, JoinError>> {
        poll_fn(|cx| self.poll_join_next(Some(cx)))
            .await
            .map(|(_, result)| result)
    }

    /// Like [`join_next`](Self::join_next), but also returns the [`Id`] of the
    /// task that finished.
    pub async fn join_next_with_id(&mut self) -> Option<Result<(Id, T), JoinError>> {
        poll_fn(|cx| self.poll_join_next(Some(cx)))
            .await
            .map(|(id, result)| result.map(|value| (id, value)))
    }

    /// Returns the result of a task that has already finished, without
    /// waiting. Returns `None` if no task has finished or the set is empty.
    pub fn try_join_next(&mut self) -> Option<Result<T, JoinError>> {
        match self.poll_join_next(None) {
            Poll::Ready(Some((_, result))) => Some(result),
            Poll::Ready(None) | Poll::Pending => None,
        }
    }

    /// Aborts every task and waits for all of them to finish.
    ///
    /// The set is empty afterwards.
    pub async fn shutdown(&mut self) {
        self.abort_all();
        while self.join_next().await.is_some() {}
    }

    /// Waits for every task and returns their outputs in the order they
    /// finished.
    ///
    /// # Panics
    ///
    /// If a task panicked, the panic is resumed on the caller, and dropping
    /// the set aborts the tasks that are left. Panics if a task was aborted.
    pub async fn join_all(mut self) -> Vec<T> {
        let mut outputs = Vec::with_capacity(self.len());
        while let Some(result) = self.join_next().await {
            match result {
                Ok(output) => outputs.push(output),
                Err(error) if error.is_panic() => panic::resume_unwind(error.into_panic()),
                Err(error) => panic!("{error}"),
            }
        }
        outputs
    }

    /// Requests cancellation of every task in the set.
    ///
    /// The tasks stay in the set until they are joined, and then report a
    /// cancelled [`JoinError`] unless they had already finished.
    pub fn abort_all(&mut self) {
        for (_, entry) in self.entries.iter() {
            entry.handle.abort();
        }
    }

    /// Removes every task from the set without aborting it.
    ///
    /// The tasks keep running in the background; their results are dropped.
    pub fn detach_all(&mut self) {
        self.entries.clear();
        self.pending.clear();
        self.ready.lock().keys.clear();
    }

    /// Polls ready entries until one finishes. With `cx`, the calling task is
    /// woken when another entry becomes ready.
    fn poll_join_next(&mut self, cx: Option<&mut Context<'_>>) -> Poll<Option<(Id, Result<T, JoinError>)>> {
        if self.entries.is_empty() {
            return Poll::Ready(None);
        }

        {
            let mut state = self.ready.lock();
            self.pending.extend(state.keys.drain(..));
            if let Some(cx) = cx
                && !state.waker.as_ref().is_some_and(|waker| waker.will_wake(cx.waker()))
            {
                state.waker = Some(cx.waker().clone());
            }
        }

        while let Some(key) = self.pending.pop_front() {
            // A key can be stale when its entry was joined or detached and the
            // slot reused. Polling the new occupant is merely spurious.
            let Some(entry) = self.entries.get_mut(key) else {
                continue;
            };
            // Clear the flag before polling so a wake during the poll queues
            // the key again.
            entry.notifier.queued.store(false, Ordering::Release);

            let mut entry_cx = Context::from_waker(&entry.waker);
            if let Poll::Ready(result) = Pin::new(&mut entry.handle).poll(&mut entry_cx) {
                let entry = self.entries.remove(key);
                return Poll::Ready(Some((entry.handle.id(), result)));
            }
        }

        Poll::Pending
    }
}

impl<T> Default for JoinSet<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Drop for JoinSet<T> {
    fn drop(&mut self) {
        self.abort_all();
    }
}

impl<T> fmt::Debug for JoinSet<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinSet").field("len", &self.len()).finish()
    }
}

impl<T, F> Extend<F> for JoinSet<T>
where
    F: Future<Output = T> + 'static,
    T: 'static,
{
    /// Spawns every future as a local task.
    ///
    /// # Panics
    ///
    /// Panics if called outside a runtime.
    fn extend<I: IntoIterator<Item = F>>(&mut self, futures: I) {
        for future in futures {
            self.spawn(future);
        }
    }
}

impl<T, F> FromIterator<F> for JoinSet<T>
where
    F: Future<Output = T> + 'static,
    T: 'static,
{
    /// Spawns every future as a local task.
    ///
    /// # Panics
    ///
    /// Panics if called outside a runtime.
    fn from_iter<I: IntoIterator<Item = F>>(futures: I) -> Self {
        let mut set = Self::new();
        set.extend(futures);
        set
    }
}

impl<T> crate::stream::Stream for JoinSet<T> {
    type Item = Result<T, JoinError>;

    async fn next(&mut self) -> Option<Self::Item> {
        self.join_next().await
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.len(), Some(self.len()))
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, future::pending, rc::Rc, time::Duration};

    use super::JoinSet;
    use crate::{
        runtime::{Runtime, yield_now},
        time::sleep,
    };

    #[test]
    fn joins_in_completion_order() {
        Runtime::new().unwrap().block_on(async {
            let mut set = JoinSet::new();
            set.spawn(async {
                sleep(Duration::from_millis(20)).await;
                "slow"
            });
            set.spawn(async { "fast" });
            set.spawn_blocking(|| "blocking");

            let mut order = Vec::new();
            while let Some(result) = set.join_next().await {
                order.push(result.unwrap());
            }
            assert_eq!(order.last(), Some(&"slow"));
            assert_eq!(order.len(), 3);
            assert!(set.is_empty());
        });
    }

    #[test]
    fn reports_panics_and_ids() {
        Runtime::new().unwrap().block_on(async {
            let mut set = JoinSet::<()>::new();
            let id = set.spawn(async { panic!("boom") }).id();
            let error = set.join_next_with_id().await.unwrap().unwrap_err();
            assert!(error.is_panic());
            assert_eq!(error.id(), id);
        });
    }

    #[test]
    fn dropping_the_set_aborts_its_tasks() {
        Runtime::new().unwrap().block_on(async {
            let mut set = JoinSet::new();
            let abort = set.spawn(pending::<()>());
            drop(set);
            yield_now().await;
            assert!(abort.is_finished());
        });
    }

    #[test]
    fn shutdown_and_detach() {
        Runtime::new().unwrap().block_on(async {
            let mut set = JoinSet::new();
            set.spawn(pending::<()>());
            set.shutdown().await;
            assert!(set.is_empty());

            // An aborted task also reports finished, so check that it ran.
            let ran = Rc::new(Cell::new(false));
            let detached = set.spawn({
                let ran = Rc::clone(&ran);
                async move {
                    yield_now().await;
                    ran.set(true);
                }
            });
            set.detach_all();
            drop(set);
            while !detached.is_finished() {
                yield_now().await;
            }
            assert!(ran.get());
        });
    }

    #[test]
    fn try_join_next_and_join_all() {
        Runtime::new().unwrap().block_on(async {
            let mut set: JoinSet<u32> = (1..=3).map(|i| async move { i }).collect();
            assert!(set.try_join_next().is_none(), "spawned tasks have not run yet");
            yield_now().await;
            assert!(
                set.try_join_next().is_some(),
                "an already finished task is joined without waiting"
            );
            set.spawn(async { 10 });
            let mut outputs = set.join_all().await;
            outputs.sort();
            assert_eq!(outputs.len(), 3);
            assert_eq!(outputs.last(), Some(&10));
        });
    }
}
