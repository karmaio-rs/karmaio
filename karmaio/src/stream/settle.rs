//! Settling the `next()` that loses a race, and keeping futures inside a
//! combinator. See the parent module's docs for the policy.

use std::{
    future::{Future, poll_fn},
    pin::{Pin, pin},
    task::{Context, Poll, ready},
};

use crate::{
    driver::{Handle, helpers::scopes},
    runtime::local::CURRENT_DRIVER,
    stream::Stream,
};

/// What a raced `next()` produced, kept in the combinator until it is
/// returned.
pub(crate) enum Stash<T> {
    Empty,
    Item(T),
    Ended,
}

impl<T> Stash<T> {
    /// Stores the output of `next()`.
    #[inline]
    pub(crate) fn put(&mut self, item: Option<T>) {
        *self = match item {
            Some(item) => Self::Item(item),
            None => Self::Ended,
        };
    }

    /// Takes a stored item. `Some(None)` reports a stored end, which stays
    /// stored.
    #[inline]
    pub(crate) fn take(&mut self) -> Option<Option<T>> {
        match std::mem::replace(self, Self::Empty) {
            Self::Empty => None,
            Self::Item(item) => Some(Some(item)),
            Self::Ended => {
                *self = Self::Ended;
                Some(None)
            }
        }
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    #[inline]
    pub(crate) fn has_item(&self) -> bool {
        matches!(self, Self::Item(_))
    }

    #[inline]
    pub(crate) fn is_ended(&self) -> bool {
        matches!(self, Self::Ended)
    }
}

/// A settle scope for one raced `next()`.
///
/// The I/O that `next()` submits while polled through [`Settle::poll`] is
/// attached to the scope, except I/O owned by drop-safe adapters. The scope is
/// created on first use and reused across races until it is canceled.
pub(crate) struct Settle {
    scope: Option<(scopes::ScopeId, Handle)>,
    canceled: bool,
}

impl Settle {
    #[inline]
    pub(crate) const fn new() -> Self {
        Self {
            scope: None,
            canceled: false,
        }
    }

    /// Starts a new race: drops a canceled scope so the next poll gets a
    /// fresh one.
    fn begin(&mut self) {
        if self.canceled {
            self.release();
            self.canceled = false;
        }
    }

    /// Polls `fut` with its I/O attached to the scope.
    pub(crate) fn poll<F: Future + ?Sized>(&mut self, fut: Pin<&mut F>, cx: &mut Context<'_>) -> Poll<F::Output> {
        if self.scope.is_none() && CURRENT_DRIVER.is_set() {
            let driver = CURRENT_DRIVER.with(Clone::clone);
            self.scope = Some((driver.insert_scope(), driver));
        }
        match &self.scope {
            Some((id, _)) => scopes::with_settle_scope(*id, || fut.poll(cx)),
            None => fut.poll(cx),
        }
    }

    /// Whether I/O attached to the scope is still in flight.
    fn has_in_flight(&self) -> bool {
        self.scope
            .as_ref()
            .is_some_and(|(id, driver)| driver.scope_in_flight(*id) > 0)
    }

    fn cancel(&mut self) {
        if !self.canceled
            && let Some((id, driver)) = &self.scope
        {
            driver.cancel_scope(*id);
            self.canceled = true;
        }
    }

    /// Polls a `next()` that lost its race. Returns `Ready(Some(item))` once
    /// it completes, or `Ready(None)` when it may be dropped.
    fn poll_loser<F: Future + ?Sized>(&mut self, fut: Pin<&mut F>, cx: &mut Context<'_>) -> Poll<Option<F::Output>> {
        if !self.has_in_flight() {
            return Poll::Ready(None);
        }
        self.cancel();
        match self.poll(fut, cx) {
            Poll::Ready(output) => Poll::Ready(Some(output)),
            Poll::Pending if self.has_in_flight() => Poll::Pending,
            Poll::Pending => Poll::Ready(None),
        }
    }

    fn release(&mut self) {
        if let Some((id, driver)) = self.scope.take() {
            driver.remove_scope(id);
        }
    }
}

impl Drop for Settle {
    fn drop(&mut self) {
        self.release();
    }
}

/// Races `stream.next()` against `other`.
///
/// Returns `None` once `next()` completes, with its output in `stash`.
/// Returns `Some` with the output of `other` if it completes first, after
/// settling `next()`; anything `next()` yields while settling goes to `stash`.
pub(crate) async fn race_next<S, O>(
    stream: &mut S,
    stash: &mut Stash<S::Item>,
    settle: &mut Settle,
    mut other: impl FnMut(&mut Context<'_>) -> Poll<O>,
) -> Option<O>
where
    S: Stream + ?Sized,
{
    settle.begin();
    let mut next = pin!(stream.next());
    let mut won = None;
    poll_fn(|cx| {
        if won.is_none() {
            if let Poll::Ready(item) = settle.poll(next.as_mut(), cx) {
                stash.put(item);
                return Poll::Ready(None);
            }
            won = Some(ready!(other(cx)));
        }
        if let Some(item) = ready!(settle.poll_loser(next.as_mut(), cx)) {
            stash.put(item);
        }
        Poll::Ready(won.take())
    })
    .await
}

/// One `next()` in a [`race_all`].
pub(crate) struct Racer<'a, T> {
    next: Option<Pin<&'a mut (dyn Future<Output = Option<T>> + 'a)>>,
    stash: &'a mut Stash<T>,
    settle: &'a mut Settle,
}

impl<'a, T> Racer<'a, T> {
    pub(crate) fn new(
        next: Pin<&'a mut (dyn Future<Output = Option<T>> + 'a)>,
        stash: &'a mut Stash<T>,
        settle: &'a mut Settle,
    ) -> Self {
        settle.begin();
        Self {
            next: Some(next),
            stash,
            settle,
        }
    }
}

/// Polls every racer, in slice order, until one yields an item, then settles
/// the rest. Every output lands in its racer's stash. Returns once each racer
/// has an output or was dropped; without an item, that means every stream
/// ended.
pub(crate) async fn race_all<T>(racers: &mut [Racer<'_, T>]) {
    let mut won = false;
    poll_fn(|cx| {
        for racer in racers.iter_mut() {
            let Some(next) = racer.next.as_mut() else { continue };
            let output = if won {
                match racer.settle.poll_loser(next.as_mut(), cx) {
                    Poll::Ready(output) => output,
                    Poll::Pending => continue,
                }
            } else {
                match racer.settle.poll(next.as_mut(), cx) {
                    Poll::Ready(output) => Some(output),
                    Poll::Pending => continue,
                }
            };
            racer.next = None;
            if let Some(item) = output {
                won |= item.is_some();
                racer.stash.put(item);
            }
        }
        if won {
            // Racers polled before the winner in this pass still need settling.
            for racer in racers.iter_mut() {
                let Some(next) = racer.next.as_mut() else { continue };
                if let Poll::Ready(output) = racer.settle.poll_loser(next.as_mut(), cx) {
                    racer.next = None;
                    if let Some(item) = output {
                        racer.stash.put(item);
                    }
                }
            }
        }
        if racers.iter().all(|racer| racer.next.is_none()) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await
}

/// A future kept inside a combinator, so a dropped `next()` leaves it to
/// finish on the following call. The allocation is reused for each new
/// future.
pub(crate) struct FutSlot<F> {
    fut: Option<Pin<Box<F>>>,
    busy: bool,
}

impl<F: Future> FutSlot<F> {
    #[inline]
    pub(crate) const fn new() -> Self {
        Self { fut: None, busy: false }
    }

    #[inline]
    pub(crate) fn is_busy(&self) -> bool {
        self.busy
    }

    /// Stores `fut` as the future in progress.
    ///
    /// # Panics
    ///
    /// Panics if a future is already in progress.
    pub(crate) fn set(&mut self, fut: F) {
        assert!(!self.busy, "future started while another is in progress");
        match &mut self.fut {
            Some(slot) => slot.as_mut().set(fut),
            None => self.fut = Some(Box::pin(fut)),
        }
        self.busy = true;
    }

    /// Polls the future in progress. Its I/O outlives a dropped `next()`, so
    /// settle scopes skip it.
    pub(crate) fn poll(&mut self, cx: &mut Context<'_>) -> Poll<F::Output> {
        assert!(self.busy, "no future in progress");
        let fut = self.fut.as_mut().expect("busy slot holds a future");
        let output = ready!(scopes::drop_safe(|| fut.as_mut().poll(cx)));
        self.busy = false;
        Poll::Ready(output)
    }

    pub(crate) async fn run(&mut self) -> F::Output {
        poll_fn(|cx| self.poll(cx)).await
    }
}
