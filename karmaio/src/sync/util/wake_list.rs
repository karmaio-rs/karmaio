// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

use std::{mem::MaybeUninit, ptr, task::Waker};

const NUM_WAKERS: usize = 32;

/// A fixed-capacity batch of wakers.
///
/// Primitives collect wakers while holding their internal lock and wake them
/// after releasing it, so a waker that re-enters the primitive cannot
/// deadlock and lock hold times stay short.
///
/// # Invariants
///
/// The first `curr` elements of `inner` are initialized.
pub(crate) struct WakeList {
    inner: [MaybeUninit<Waker>; NUM_WAKERS],
    curr: usize,
}

impl WakeList {
    pub(crate) const fn new() -> Self {
        Self {
            inner: [const { MaybeUninit::uninit() }; NUM_WAKERS],
            curr: 0,
        }
    }

    /// Returns `true` if another waker fits in the batch.
    #[inline]
    pub(crate) fn can_push(&self) -> bool {
        self.curr < NUM_WAKERS
    }

    /// Adds a waker to the batch.
    ///
    /// The caller must check [`WakeList::can_push`] first.
    pub(crate) fn push(&mut self, val: Waker) {
        debug_assert!(self.can_push());

        self.inner[self.curr].write(val);
        self.curr += 1;
    }

    /// Wakes every waker in the batch and leaves the batch empty.
    ///
    /// If a waker panics, the remaining wakers are dropped (not woken) and the
    /// panic propagates.
    pub(crate) fn wake_all(&mut self) {
        struct DropGuard {
            start: *mut Waker,
            end: *mut Waker,
        }

        impl Drop for DropGuard {
            fn drop(&mut self) {
                // SAFETY: both pointers point into the same array with
                // `start <= end`.
                let len = unsafe { self.end.offset_from_unsigned(self.start) };
                let slice = ptr::slice_from_raw_parts_mut(self.start, len);
                // SAFETY: every element in `start..end` is initialized and is
                // owned by the guard.
                unsafe { ptr::drop_in_place(slice) };
            }
        }

        debug_assert!(self.curr <= NUM_WAKERS);

        let mut guard = {
            let start = self.inner.as_mut_ptr().cast::<Waker>();
            // SAFETY: `curr <= NUM_WAKERS`, so the result is in bounds or one
            // past the end of the array.
            let end = unsafe { start.add(self.curr) };
            // Ownership of the initialized wakers moves to the guard.
            self.curr = 0;
            DropGuard { start, end }
        };

        while !ptr::eq(guard.start, guard.end) {
            // SAFETY: `start != end`, so `start` points at an initialized waker
            // that the guard owns. Advancing `start` transfers it to us.
            let waker = unsafe { ptr::read(guard.start) };
            // SAFETY: the result is in bounds or one past the end.
            guard.start = unsafe { guard.start.add(1) };
            // If this panics, `guard` drops the remaining wakers.
            waker.wake();
        }
    }
}

impl Default for WakeList {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for WakeList {
    fn drop(&mut self) {
        let slice = ptr::slice_from_raw_parts_mut(self.inner.as_mut_ptr().cast::<Waker>(), self.curr);
        // SAFETY: the first `curr` elements are initialized.
        unsafe { ptr::drop_in_place(slice) };
    }
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        task::Wake,
    };

    use super::*;

    struct Counter(AtomicUsize);

    impl Wake for Counter {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn wakes_every_pushed_waker_once() {
        let counter = Arc::new(Counter(AtomicUsize::new(0)));
        let mut list = WakeList::new();
        while list.can_push() {
            list.push(Waker::from(counter.clone()));
        }

        list.wake_all();
        assert_eq!(counter.0.load(Ordering::Relaxed), NUM_WAKERS);
        assert!(list.can_push());

        // Dropping a partially filled list releases the remaining wakers.
        list.push(Waker::from(counter.clone()));
        drop(list);
        assert_eq!(Arc::strong_count(&counter), 1);
    }
}
