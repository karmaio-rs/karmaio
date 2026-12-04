use std::{cell::UnsafeCell, task::Waker};

pub(crate) struct Trailer {
    pub(crate) waker: UnsafeCell<Option<Waker>>,
}

impl Trailer {
    pub(crate) fn set_waker(&self, waker: Option<Waker>) {
        // SAFETY: Callers only write the waker while the `JOIN_WAKER` bit is unset, so the task does
        // not read it concurrently.
        unsafe { *self.waker.get() = waker };
    }

    pub(crate) fn will_wake(&self, waker: &Waker) -> bool {
        // SAFETY: The join handle only calls this while it owns the waker slot, so nothing writes it.
        unsafe { (*self.waker.get()).as_ref() }.unwrap().will_wake(waker)
    }

    pub(crate) fn wake_join(&self) {
        // SAFETY: The task only reads the waker once `JOIN_WAKER` is set, which hands it read access.
        unsafe { (*self.waker.get()).as_ref() }
            .expect("waker missing")
            .wake_by_ref();
    }
}
