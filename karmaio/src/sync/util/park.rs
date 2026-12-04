//! Runs futures to completion on a plain OS thread for the `blocking_*`
//! methods of the shared primitives.

use std::{
    future::Future,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread::{self, Thread},
};

/// Wakes a parked thread.
struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Returns a waker that unparks the current thread.
pub(crate) fn current_thread_waker() -> Waker {
    Waker::from(Arc::new(ThreadWaker(thread::current())))
}

/// Panics if the current thread is driving a karmaio runtime.
///
/// Blocking the runtime thread would stop every task on it, including the one
/// that would eventually unblock the caller.
#[track_caller]
fn assert_blocking_allowed(api: &str) {
    assert!(
        !crate::runtime::local::in_runtime_context(),
        "`{api}` cannot block the current thread from within a karmaio runtime. \
         Use the async method instead, or call it from `spawn_blocking` or a plain thread."
    );
}

/// Polls `future` on the current thread, parking between polls.
///
/// `api` names the public method for the panic message.
///
/// # Panics
///
/// Panics if the current thread is driving a karmaio runtime.
#[track_caller]
pub(crate) fn block_on<F: Future>(api: &str, future: F) -> F::Output {
    assert_blocking_allowed(api);

    let waker = current_thread_waker();
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);

    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        // Spurious wakeups only cost another poll.
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn block_on_returns_ready_value() {
        assert_eq!(block_on("test", async { 7 }), 7);
    }

    #[test]
    fn block_on_parks_until_woken_from_another_thread() {
        let mut waker_thread = None;
        let value = block_on(
            "test",
            std::future::poll_fn(|cx| {
                if waker_thread.is_some() {
                    return Poll::Ready(42);
                }
                let waker = cx.waker().clone();
                waker_thread = Some(thread::spawn(move || {
                    thread::sleep(Duration::from_millis(10));
                    waker.wake();
                }));
                Poll::Pending
            }),
        );
        assert_eq!(value, 42);
        waker_thread.unwrap().join().unwrap();
    }
}
