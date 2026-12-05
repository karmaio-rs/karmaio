use std::{
    cell::Cell,
    fmt,
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering},
};

/// An opaque identifier for a spawned task.
///
/// Ids are unique among all tasks spawned in the process, across every
/// runtime, for as long as the process runs. They are never reused, so an id
/// can safely outlive its task as a map key or log field.
#[derive(Clone, Copy, Debug, Hash, Eq, PartialEq, Ord, PartialOrd)]
pub struct Id(NonZeroU64);

impl Id {
    /// Allocates the next unused id.
    pub(crate) fn next() -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);

        // `Relaxed` is enough: uniqueness only needs the read-modify-write to
        // be atomic. Wrapping would take centuries at one id per nanosecond.
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        Self(NonZeroU64::new(id).expect("task id counter overflowed"))
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

thread_local! {
    static CURRENT: Cell<Option<Id>> = const { Cell::new(None) };
}

/// Marks `id` as the running task until the guard is dropped.
pub(crate) fn enter(id: Id) -> impl Drop {
    struct Reset(Option<Id>);

    impl Drop for Reset {
        fn drop(&mut self) {
            // The thread-local may already be gone during thread teardown.
            let _ = CURRENT.try_with(|current| current.set(self.0));
        }
    }

    Reset(CURRENT.try_with(|current| current.replace(Some(id))).ok().flatten())
}

/// Returns the [`Id`] of the task that is currently running.
///
/// # Panics
///
/// Panics when called outside a spawned task, for example from the future
/// passed to [`Runtime::block_on`](crate::Runtime::block_on). Use
/// [`try_task_id`] to handle that case.
#[track_caller]
pub fn task_id() -> Id {
    try_task_id().expect("task_id called outside of a spawned task")
}

/// Returns the [`Id`] of the task that is currently running, or `None` when
/// called outside a spawned task.
pub fn try_task_id() -> Option<Id> {
    CURRENT.try_with(Cell::get).ok().flatten()
}
