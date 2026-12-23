use std::{
    future::Future,
    marker::PhantomData,
    pin::Pin,
    task::{Context, Poll, Waker},
    time::Instant,
};

use crate::runtime::local::CURRENT_TIMER;

/// Key identifying a registered timer entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TimerKey {
    deadline: Instant,
    key: u64,
    _local_marker: PhantomData<*const ()>,
}

/// Timer wheel state for the current runtime thread.
pub(crate) struct Timer {
    key: u64,
    wheel: std::collections::BTreeMap<TimerKey, Waker>,
    /// The time up to which expired timers have been removed.
    expired_until: Option<Instant>,
}

impl Timer {
    pub(crate) fn new() -> Self {
        Self {
            key: 0,
            wheel: std::collections::BTreeMap::default(),
            expired_until: None,
        }
    }

    /// Insert a new timer. Returns `None` if the deadline is already in the past.
    pub(crate) fn insert(&mut self, deadline: Instant) -> Option<TimerKey> {
        if deadline <= Instant::now() {
            return None;
        }

        let key = TimerKey {
            deadline,
            key: self.key,
            _local_marker: PhantomData,
        };
        self.wheel.insert(key, Waker::noop().clone());
        self.key += 1;

        Some(key)
    }

    pub(crate) fn cancel(&mut self, key: &TimerKey) {
        self.wheel.remove(key);
    }

    /// Returns the duration until the next timer expires, if any.
    pub(crate) fn min_timeout(&self) -> Option<std::time::Duration> {
        self.wheel.first_key_value().map(|(key, _)| {
            let now = Instant::now();
            key.deadline.saturating_duration_since(now)
        })
    }

    /// Wake all timers that have reached their deadline.
    pub(crate) fn wake(&mut self) {
        let now = Instant::now();
        self.expired_until = Some(now);

        // Pop expired entries from the front of the sorted BTreeMap one at a time.
        // This avoids the allocation that `split_off` + `replace` would require on every tick.
        // For small-to-moderate timer counts (typical in a thread-per-core runtime) this is efficient;
        // the BTreeMap's `pop_first` is O(log n) per entry but k (expired count) is usually small relative to n (total timers).
        loop {
            let expired = self.wheel.keys().next().is_some_and(|key| key.deadline <= now);
            if !expired {
                break;
            }

            if let Some((_, waker)) = self.wheel.pop_first() {
                waker.wake();
            }
        }
    }

    pub(crate) fn clear(&mut self) {
        self.wheel.clear();
    }

    /// Polls a timer. `last` is the waker of its last poll.
    pub(crate) fn poll_timer(&mut self, cx: &mut Context<'_>, key: &TimerKey, last: &mut Option<Waker>) -> Poll<()> {
        // Most polls come from something else in the same task. A timer that is
        // not due is still in the wheel, with the same waker, so skip the search.
        if self.expired_until.is_none_or(|expired| key.deadline > expired)
            && last.as_ref().is_some_and(|last| last.will_wake(cx.waker()))
        {
            return Poll::Pending;
        }
        // An expired timer has left the wheel.
        let Some(registered) = self.wheel.get_mut(key) else {
            return Poll::Ready(());
        };
        if !cx.waker().will_wake(registered) {
            *registered = cx.waker().clone();
        }
        *last = Some(cx.waker().clone());
        Poll::Pending
    }
}

pub(crate) fn with_timer<F, R>(f: F) -> R
where
    F: FnOnce(&mut Timer) -> R,
{
    CURRENT_TIMER.with(|timer| f(&mut timer.borrow_mut()))
}

fn with_timer_or_panic<F, R>(f: F) -> R
where
    F: FnOnce(&mut Timer) -> R,
{
    assert!(
        CURRENT_TIMER.is_set(),
        "time utilities must be used from within a karmaio runtime"
    );
    with_timer(f)
}

/// Internal future used by [`super::sleep_until`].
///
/// Timer futures are tied to the current runtime thread and are neither `Send`
/// nor `Sync`.
pub(crate) struct TimerFuture {
    key: TimerKey,
    waker: Option<Waker>,
    _local: PhantomData<*const ()>,
}

impl TimerFuture {
    pub(crate) fn new(key: TimerKey) -> Self {
        Self {
            key,
            waker: None,
            _local: PhantomData,
        }
    }
}

impl Future for TimerFuture {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        with_timer_or_panic(|timer| timer.poll_timer(cx, &this.key, &mut this.waker))
    }
}

impl Drop for TimerFuture {
    fn drop(&mut self) {
        if CURRENT_TIMER.is_set() {
            with_timer(|timer| timer.cancel(&self.key));
        }
    }
}

pub(crate) async fn create_timer(deadline: Instant) {
    let key = with_timer_or_panic(|timer| timer.insert(deadline));
    if let Some(key) = key {
        TimerFuture::new(key).await;
    }
}

macro_rules! assert_not_impl {
    ($x:ty, $($t:path),+ $(,)*) => {
        const _: fn() -> () = || {
            struct Check<T: ?Sized>(T);
            trait AmbiguousIfImpl<A> {
                fn some_item() {}
            }
            impl<T: ?Sized> AmbiguousIfImpl<()> for Check<T> {}
            impl<T: ?Sized $(+ $t)*> AmbiguousIfImpl<u8> for Check<T> {}

            <Check::<$x> as AmbiguousIfImpl<_>>::some_item()
        };
    };
}

assert_not_impl!(TimerFuture, Send);
assert_not_impl!(TimerFuture, Sync);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_polled_timer_follows_a_new_waker_and_completes_once_expired() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        struct Count(AtomicUsize);
        impl std::task::Wake for Count {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        let counts = [(); 2].map(|()| Arc::new(Count(AtomicUsize::new(0))));
        let wakers = counts.each_ref().map(|count| Waker::from(Arc::clone(count)));

        let mut timer = Timer::new();
        let deadline = Instant::now() + std::time::Duration::from_millis(5);
        let key = timer.insert(deadline).unwrap();
        let mut last = None;
        for waker in [&wakers[0], &wakers[0], &wakers[1], &wakers[1]] {
            let mut cx = Context::from_waker(waker);
            assert!(timer.poll_timer(&mut cx, &key, &mut last).is_pending());
            timer.wake();
        }
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        timer.wake();
        assert_eq!(counts.each_ref().map(|count| count.0.load(Ordering::Relaxed)), [0, 1]);
        let mut cx = Context::from_waker(&wakers[1]);
        assert!(timer.poll_timer(&mut cx, &key, &mut last).is_ready());
    }

    #[test]
    fn min_timeout_returns_nearest_deadline() {
        let mut runtime = Timer::new();
        assert_eq!(runtime.min_timeout(), None);

        let now = Instant::now();
        runtime.insert(now + std::time::Duration::from_secs(1));
        runtime.insert(now + std::time::Duration::from_secs(10));

        let min_timeout = runtime.min_timeout().unwrap().as_secs_f32();
        assert!(min_timeout < 1.);
    }
}
