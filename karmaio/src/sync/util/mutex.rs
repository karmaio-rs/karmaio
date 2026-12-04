use std::sync::{self, MutexGuard};

/// A `std::sync::Mutex` that ignores poisoning.
///
/// The primitives only hold this lock around short bookkeeping sections that
/// keep their state consistent even if user code panics elsewhere, so a
/// poisoned lock carries no extra information. Wakers always run after the
/// lock is released.
#[derive(Debug, Default)]
pub(crate) struct Mutex<T: ?Sized>(sync::Mutex<T>);

impl<T> Mutex<T> {
    #[inline]
    pub(crate) const fn new(value: T) -> Self {
        Self(sync::Mutex::new(value))
    }
}

impl<T: ?Sized> Mutex<T> {
    #[inline]
    pub(crate) fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(sync::PoisonError::into_inner)
    }
}
