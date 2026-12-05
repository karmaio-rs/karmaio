use std::{
    cell::UnsafeCell,
    pin::Pin,
    task::{Context, Poll},
};

use crate::{
    runtime::Schedule,
    task::{join, state::State, vtable::VTable},
};

use super::{Id, header::Header, trailer::Trailer};

pub(crate) enum Stage<F: Future> {
    Running(F),
    Finished(join::Result<F::Output>),
    Consumed,
}

#[repr(C)]
pub(super) struct InternalTask<F: Future, S: Schedule> {
    pub(super) header: Header,
    pub(super) scheduler: S,
    pub(super) future: UnsafeCell<Stage<F>>,
    pub(super) trailer: Trailer,
}

impl<F: Future, S: Schedule> InternalTask<F, S> {
    #[must_use]
    pub(super) fn new(future: F, scheduler: S) -> Box<Self> {
        Box::new(Self {
            header: Header {
                state: State::new(),
                vtable: VTable::new::<F, S>(),
                id: Id::next(),
            },
            scheduler,
            future: UnsafeCell::new(Stage::Running(future)),
            trailer: Trailer {
                waker: UnsafeCell::new(Option::None),
            },
        })
    }

    // Functions related to managing the future
    fn set_stage(&self, stage: Stage<F>) {
        // SAFETY: The callers' contract (see `drop_future_or_output` and `store_output`) guarantees
        // exclusive access to the stage.
        unsafe { *self.future.get() = stage };
    }

    pub(crate) fn poll(&self, mut cx: Context<'_>) -> Poll<F::Output> {
        // SAFETY: Only the thread that transitioned the task to running polls it, so its access to
        // the stage is exclusive.
        let Stage::Running(future) = (unsafe { &mut *self.future.get() }) else {
            unreachable!("error: unexpected stage");
        };
        // SAFETY: The future lives in the task allocation and is never moved before it is dropped.
        let res = unsafe { Pin::new_unchecked(future) }.poll(&mut cx);

        if res.is_ready() {
            self.drop_future_or_output();
        }

        res
    }

    /// Drop the future
    ///
    /// # Safety
    ///
    /// The caller must ensure it is safe to mutate the `stage` field.
    pub(crate) fn drop_future_or_output(&self) {
        // Safety: the caller ensures mutual exclusion to the field.
        self.set_stage(Stage::Consumed);
    }

    /// Store the task output
    ///
    /// # Safety
    ///
    /// The caller must ensure it is safe to mutate the `stage` field.
    pub(crate) fn store_output(&self, output: join::Result<F::Output>) {
        // Safety: the caller ensures mutual exclusion to the field.
        self.set_stage(Stage::Finished(output));
    }

    /// Take the task output
    ///
    /// # Safety
    ///
    /// The caller must ensure it is safe to mutate the `stage` field.
    pub(crate) fn take_output(&self) -> join::Result<F::Output> {
        // SAFETY: The caller ensures mutual exclusion to the field.
        match std::mem::replace(unsafe { &mut *self.future.get() }, Stage::Consumed) {
            Stage::Finished(output) => output,
            _ => panic!("error: JoinHandle polled after completion"),
        }
    }
}
