// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

//! Cooperative scheduling budget.
//!
//! A task that keeps finding work ready, for example a loop over a channel
//! that always has a message, never returns `Pending` on its own and would
//! starve every other task on the runtime. To prevent this, each task poll
//! gets a budget of operations. Karmaio's synchronization primitives spend one
//! unit each time they complete. When the budget runs out they return
//! `Pending` and immediately wake the task, so it yields to the scheduler and
//! runs again on a later turn.
//!
//! Code outside a runtime (plain threads, `spawn_blocking` closures and the
//! `blocking_*` methods) has no budget and is never forced to yield.
//!
//! Use [`unconstrained`] to opt a future out of budgeting, and
//! [`consume_budget`] to add a yield point to your own CPU-bound loops.

use std::{
    cell::Cell,
    future::{Future, poll_fn},
    marker::PhantomData,
    pin::Pin,
    task::{Context, Poll, ready},
};

/// Operations a task may complete in one poll before it is forced to yield.
const INITIAL_BUDGET: u8 = 128;

thread_local! {
    static BUDGET: Cell<Budget> = const { Cell::new(Budget::unconstrained()) };
}

/// The remaining budget. `None` means unconstrained.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
struct Budget(Option<u8>);

impl Budget {
    const fn initial() -> Self {
        Self(Some(INITIAL_BUDGET))
    }

    const fn unconstrained() -> Self {
        Self(None)
    }

    const fn is_unconstrained(self) -> bool {
        self.0.is_none()
    }

    fn has_remaining(self) -> bool {
        self.0.is_none_or(|budget| budget > 0)
    }

    /// Spends one unit. Returns `false` when the budget is exhausted.
    fn decrement(&mut self) -> bool {
        match &mut self.0 {
            Some(0) => false,
            Some(remaining) => {
                *remaining -= 1;
                true
            }
            None => true,
        }
    }
}

/// Runs `f` with a fresh task budget, restoring the previous budget after.
///
/// The scheduler calls this around every task poll.
#[inline]
pub(crate) fn budget<R>(f: impl FnOnce() -> R) -> R {
    with_budget(Budget::initial(), f)
}

/// Runs `f` without a budget, restoring the previous budget after.
#[inline]
fn with_unconstrained<R>(f: impl FnOnce() -> R) -> R {
    with_budget(Budget::unconstrained(), f)
}

#[inline]
fn with_budget<R>(budget: Budget, f: impl FnOnce() -> R) -> R {
    /// Restores the previous budget even if `f` panics.
    struct ResetGuard(Option<Budget>);

    impl Drop for ResetGuard {
        fn drop(&mut self) {
            if let Some(prev) = self.0 {
                // The thread-local may already be destroyed during thread exit.
                let _ = BUDGET.try_with(|cell| cell.set(prev));
            }
        }
    }

    let _guard = ResetGuard(BUDGET.try_with(|cell| cell.replace(budget)).ok());
    f()
}

/// Returns `true` if the current task has budget left, or if it runs without
/// a budget.
///
/// This lets a future skip work that would only be thrown away because the
/// next budget-aware operation is going to yield anyway.
#[inline]
pub fn has_budget_remaining() -> bool {
    BUDGET.try_with(|cell| cell.get().has_remaining()).unwrap_or(true)
}

/// Proof that one unit of budget was spent.
///
/// Dropping it refunds the unit, unless [`RestoreOnPending::made_progress`]
/// was called. Operations call `made_progress` right before returning
/// `Ready`, so a poll that ends up `Pending` costs nothing.
#[derive(Debug)]
#[must_use]
pub(crate) struct RestoreOnPending {
    /// The budget to restore on drop. Unconstrained means "do not restore".
    budget: Cell<Budget>,
    /// Budgets are per thread, so the guard must not move across threads.
    _not_send: PhantomData<*mut ()>,
}

impl RestoreOnPending {
    const fn new(budget: Budget) -> Self {
        Self {
            budget: Cell::new(budget),
            _not_send: PhantomData,
        }
    }

    /// Keeps the unit spent: the operation completed.
    #[inline]
    pub(crate) fn made_progress(&self) {
        self.budget.set(Budget::unconstrained());
    }
}

impl Drop for RestoreOnPending {
    fn drop(&mut self) {
        let budget = self.budget.get();
        if !budget.is_unconstrained() {
            let _ = BUDGET.try_with(|cell| cell.set(budget));
        }
    }
}

/// Spends one unit of budget, or wakes the task and returns `Pending` when the
/// budget is exhausted.
///
/// Call this before doing the work of a leaf operation. On success, call
/// [`RestoreOnPending::made_progress`] if the operation returns `Ready`.
#[inline]
pub(crate) fn poll_proceed(cx: &mut Context<'_>) -> Poll<RestoreOnPending> {
    BUDGET
        .try_with(|cell| {
            let previous = cell.get();
            let mut budget = previous;
            if budget.decrement() {
                cell.set(budget);
                Poll::Ready(RestoreOnPending::new(previous))
            } else {
                // Yield: the scheduler queues the task behind its siblings.
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        })
        .unwrap_or_else(|_| Poll::Ready(RestoreOnPending::new(Budget::unconstrained())))
}

/// Spends one unit of the current task's budget, yielding first if the budget
/// is exhausted.
///
/// Add it to long CPU-bound loops that do not otherwise await karmaio
/// operations, so they still let other tasks run.
///
/// ```
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// let mut sum = 0u64;
/// for i in 0..10_000u64 {
///     sum += i;
///     karmaio::runtime::coop::consume_budget().await;
/// }
/// # assert_eq!(sum, 49_995_000);
/// # });
/// ```
pub async fn consume_budget() {
    let mut status = Poll::Pending;
    poll_fn(move |cx| {
        if status.is_ready() {
            return status;
        }
        status = poll_proceed(cx).map(|restore| restore.made_progress());
        status
    })
    .await;
}

/// Future returned by [`unconstrained`].
#[derive(Debug)]
#[must_use = "futures do nothing unless polled"]
pub struct Unconstrained<F> {
    inner: F,
}

impl<F: Future> Future for Unconstrained<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // SAFETY: `inner` is structurally pinned: it is never moved out of
        // `self` and `Unconstrained` has no `Drop` impl.
        let inner = unsafe { self.map_unchecked_mut(|this| &mut this.inner) };
        with_unconstrained(|| inner.poll(cx))
    }
}

/// Runs `inner` without a coop budget, so karmaio primitives it awaits are
/// never forced to yield.
///
/// Use it sparingly: an unconstrained future that always finds work ready
/// starves the other tasks on its runtime.
pub fn unconstrained<F: Future>(inner: F) -> Unconstrained<F> {
    Unconstrained { inner }
}

/// Future returned by [`cooperative`].
#[derive(Debug)]
#[must_use = "futures do nothing unless polled"]
pub struct Coop<F> {
    inner: F,
}

impl<F: Future> Future for Coop<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let restore = ready!(poll_proceed(cx));
        // SAFETY: `inner` is structurally pinned: it is never moved out of
        // `self` and `Coop` has no `Drop` impl.
        let inner = unsafe { self.map_unchecked_mut(|this| &mut this.inner) };
        let output = ready!(inner.poll(cx));
        restore.made_progress();
        Poll::Ready(output)
    }
}

/// Makes `inner` spend one unit of budget each time it completes, and yield
/// first when the budget is exhausted.
///
/// Use it to make a future from another library take part in cooperative
/// scheduling.
pub fn cooperative<F: Future>(inner: F) -> Coop<F> {
    Coop { inner }
}

#[cfg(test)]
mod tests {
    use std::task::Waker;

    use super::*;

    fn current() -> Budget {
        BUDGET.with(Cell::get)
    }

    fn proceed() -> Poll<RestoreOnPending> {
        poll_proceed(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn unconstrained_outside_a_budget() {
        assert!(current().is_unconstrained());
        let restore = proceed();
        assert!(restore.is_ready());
        drop(restore);
        assert!(current().is_unconstrained());
    }

    #[test]
    fn spent_units_are_refunded_unless_progress_was_made() {
        budget(|| {
            assert_eq!(current(), Budget::initial());

            let Poll::Ready(restore) = proceed() else {
                panic!("budget available")
            };
            assert_eq!(current().0, Some(INITIAL_BUDGET - 1));
            drop(restore);
            assert_eq!(current(), Budget::initial(), "no progress: refunded");

            let Poll::Ready(restore) = proceed() else {
                panic!("budget available")
            };
            restore.made_progress();
            drop(restore);
            assert_eq!(current().0, Some(INITIAL_BUDGET - 1), "progress: kept");
        });
        assert!(current().is_unconstrained(), "budget restored after the scope");
    }

    #[test]
    fn exhausted_budget_forces_a_yield() {
        budget(|| {
            for _ in 0..INITIAL_BUDGET {
                let Poll::Ready(restore) = proceed() else {
                    panic!("budget available")
                };
                restore.made_progress();
            }
            assert!(!has_budget_remaining());
            assert!(proceed().is_pending());

            // `unconstrained` lifts the limit for its scope only.
            with_unconstrained(|| assert!(proceed().is_ready()));
            assert!(proceed().is_pending());
        });
    }
}
