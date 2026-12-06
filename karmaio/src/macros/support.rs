//! Runtime support for the code `join!`, `try_join!` and `select!` expand to.
//!
//! Re-exported as the hidden `karmaio::__private` module. Nothing here is
//! public API.

use std::{
    cell::Cell,
    future::{Future, IntoFuture},
    hash::{BuildHasher, RandomState},
    pin::Pin,
    task::{Context, Poll},
};

pub use std::task::ready;

pub use karmaio_macros::{join, select, try_join};

/// A future, then its output once it has completed, then nothing once the
/// output is taken.
pub enum MaybeDone<F: Future> {
    /// The future has not completed yet.
    Pending(F),
    /// The future completed and its output is waiting to be taken.
    Done(F::Output),
    /// The output has been taken.
    Taken,
}

impl<F: Future> MaybeDone<F> {
    /// Wraps a future that has not been polled yet.
    pub fn new(future: impl IntoFuture<IntoFuture = F>) -> Self {
        Self::Pending(future.into_future())
    }

    /// Polls the future if it has not completed yet. `Ready` once the output
    /// is stored.
    pub fn poll_done(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // SAFETY: the future is pinned in place: it is never moved out of
        // `Pending` and is only dropped in place when replaced by `Done`. The
        // output is not structurally pinned and may move.
        let this = unsafe { self.get_unchecked_mut() };
        if let Self::Pending(future) = this {
            // SAFETY: see above; `future` stays where it is until dropped.
            let output = ready!(unsafe { Pin::new_unchecked(future) }.poll(cx));
            *this = Self::Done(output);
        }
        Poll::Ready(())
    }

    /// Takes the output of a completed future.
    ///
    /// # Panics
    ///
    /// Panics if the future has not completed or its output was taken.
    pub fn take_output(self: Pin<&mut Self>) -> F::Output {
        // SAFETY: only `Done` is replaced, and its output is not pinned.
        let this = unsafe { self.get_unchecked_mut() };
        match std::mem::replace(this, Self::Taken) {
            Self::Done(output) => output,
            _ => panic!("joined future has no output to take"),
        }
    }
}

impl<F, T, E> MaybeDone<F>
where
    F: Future<Output = Result<T, E>>,
{
    /// Takes the error of a future that completed with one.
    pub fn take_err(self: Pin<&mut Self>) -> Option<E> {
        // SAFETY: only `Done` is replaced, and its output is not pinned.
        let this = unsafe { self.get_unchecked_mut() };
        if !matches!(this, Self::Done(Err(_))) {
            return None;
        }
        match std::mem::replace(this, Self::Taken) {
            Self::Done(Err(error)) => Some(error),
            _ => unreachable!(),
        }
    }

    /// Takes the value of a future that completed successfully.
    ///
    /// # Panics
    ///
    /// Panics unless the future completed with `Ok`.
    pub fn take_ok(self: Pin<&mut Self>) -> T {
        match self.take_output() {
            Ok(value) => value,
            Err(_) => panic!("joined future failed after its error was checked"),
        }
    }
}

/// Returns `Pending`, after scheduling a wake-up, when the current task's coop
/// budget is used up, so a `select!` loop over always-ready branches still
/// yields.
pub fn poll_budget(cx: &mut Context<'_>) -> Poll<()> {
    if crate::runtime::coop::has_budget_remaining() {
        Poll::Ready(())
    } else {
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

/// Returns a pseudo-random number in `0..n`, for picking the branch `select!`
/// polls first. Not suitable for anything that needs real randomness.
pub fn random_below(n: u32) -> u32 {
    thread_local! {
        static STATE: Cell<u64> = Cell::new(RandomState::new().hash_one(0u8) | 1);
    }
    STATE.with(|state| {
        // xorshift64
        let mut x = state.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        state.set(x);
        // Maps the high 32 bits onto `0..n` without a division.
        (((x >> 32) * u64::from(n)) >> 32) as u32
    })
}

#[cfg(test)]
mod tests {
    use super::random_below;

    #[test]
    fn random_below_stays_in_range_and_varies() {
        let draws: Vec<u32> = (0..64).map(|_| random_below(4)).collect();
        assert!(draws.iter().all(|&n| n < 4));
        assert!(draws.iter().any(|&n| n != draws[0]));
        assert_eq!(random_below(1), 0);
    }
}
