//! A slot that keeps an adapter's in-flight operation inside the adapter.

use std::{
    fmt,
    future::{Future, poll_fn},
    mem,
    pin::Pin,
    task::{Context, Poll},
};

type BoxedOp<T, O> = Pin<Box<dyn Future<Output = (T, O)>>>;

/// Holds an adapter's state while idle, or the operation that owns it while
/// busy.
///
/// Starting an operation moves the idle state (for example a reader and its
/// buffer) into a boxed future. That future lives in the slot, not in the
/// caller's future, so a caller that is dropped part-way leaves the operation
/// in flight; the next call settles it first and gets the state back. Nothing
/// the operation received is lost.
pub(crate) enum OpSlot<T, O> {
    Idle(T),
    Busy(BoxedOp<T, O>),
    /// Only reachable if starting an operation panicked.
    Poisoned,
}

impl<T, O> OpSlot<T, O> {
    #[inline]
    pub(crate) fn new(state: T) -> Self {
        Self::Idle(state)
    }

    /// Returns `true` while an operation is in flight.
    #[inline]
    pub(crate) fn is_busy(&self) -> bool {
        matches!(self, Self::Busy(_))
    }

    /// Returns the idle state, or `None` while an operation is in flight.
    #[inline]
    pub(crate) fn idle(&self) -> Option<&T> {
        match self {
            Self::Idle(state) => Some(state),
            _ => None,
        }
    }

    /// Returns the idle state mutably, or `None` while an operation is in
    /// flight.
    #[inline]
    pub(crate) fn idle_mut(&mut self) -> Option<&mut T> {
        match self {
            Self::Idle(state) => Some(state),
            _ => None,
        }
    }

    /// Returns the idle state, or the slot unchanged while an operation is in
    /// flight.
    pub(crate) fn into_idle(self) -> Result<T, Self> {
        match self {
            Self::Idle(state) => Ok(state),
            slot => Err(slot),
        }
    }

    /// Moves the idle state into the operation built by `op`.
    ///
    /// # Panics
    ///
    /// Panics if an operation is already in flight; settle it first.
    pub(crate) fn start<F>(&mut self, op: impl FnOnce(T) -> F)
    where
        F: Future<Output = (T, O)> + 'static,
    {
        let Self::Idle(state) = mem::replace(self, Self::Poisoned) else {
            panic!("operation started while another is in flight");
        };
        *self = Self::Busy(Box::pin(op(state)));
    }

    /// Drives an in-flight operation to completion and restores the idle
    /// state. Returns `Ready(None)` at once when the slot is already idle.
    pub(crate) fn poll_settle(&mut self, cx: &mut Context<'_>) -> Poll<Option<O>> {
        match self {
            Self::Idle(_) => Poll::Ready(None),
            Self::Busy(op) => {
                // The operation lives in the slot and survives a dropped caller,
                // so stream combinators must not cancel it to settle a race.
                let (state, output) =
                    std::task::ready!(crate::driver::helpers::scopes::drop_safe(|| op.as_mut().poll(cx)));
                *self = Self::Idle(state);
                Poll::Ready(Some(output))
            }
            Self::Poisoned => panic!("adapter used after an operation failed to start"),
        }
    }

    /// Settles any in-flight operation, returning its output.
    pub(crate) async fn settle(&mut self) -> Option<O> {
        poll_fn(|cx| self.poll_settle(cx)).await
    }
}

impl<T, O> fmt::Debug for OpSlot<T, O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Idle(_) => "Idle",
            Self::Busy(_) => "Busy",
            Self::Poisoned => "Poisoned",
        })
    }
}

#[cfg(test)]
mod tests {
    use std::task::Waker;

    use super::*;

    #[test]
    fn a_dropped_caller_leaves_the_operation_for_the_next_call() {
        let mut slot = OpSlot::<Vec<u8>, usize>::new(Vec::new());
        slot.start(|mut state| async move {
            let mut yielded = false;
            poll_fn(|cx| {
                if yielded {
                    Poll::Ready(())
                } else {
                    yielded = true;
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
            })
            .await;
            state.push(7);
            (state, 1)
        });

        let mut cx = Context::from_waker(Waker::noop());
        {
            // A caller polls once and is dropped before the operation ends.
            let mut settle = std::pin::pin!(slot.settle());
            assert!(settle.as_mut().poll(&mut cx).is_pending());
        }
        assert!(slot.is_busy());

        assert_eq!(slot.poll_settle(&mut cx), Poll::Ready(Some(1)));
        assert_eq!(slot.idle(), Some(&vec![7]));
    }
}
