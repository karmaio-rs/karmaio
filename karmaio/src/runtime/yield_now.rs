use std::{future::poll_fn, task::Poll};

/// Yields execution back to the runtime.
///
/// The current task is suspended and becomes runnable again only after the
/// runtime has polled its I/O driver, so siblings and freshly completed I/O
/// get a turn before the task resumes. Use it in long-running loops that
/// rarely wait on anything.
///
/// Outside a runtime, the task is woken immediately.
///
/// ```
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// for _ in 0..3 {
///     // ... a slice of CPU-bound work ...
///     karmaio::runtime::yield_now().await;
/// }
/// # });
/// ```
pub async fn yield_now() {
    let mut yielded = false;
    poll_fn(|cx| {
        if yielded {
            return Poll::Ready(());
        }
        yielded = true;
        crate::runtime::local::defer(cx.waker());
        Poll::Pending
    })
    .await;
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use super::yield_now;
    use crate::runtime::{Runtime, spawn_local};

    #[test]
    fn yield_lets_a_sibling_task_run() {
        Runtime::new().unwrap().block_on(async {
            let ran = Rc::new(Cell::new(false));
            let yielder = spawn_local({
                let ran = Rc::clone(&ran);
                async move {
                    assert!(!ran.get());
                    yield_now().await;
                    ran.get()
                }
            });
            let sibling = spawn_local({
                let ran = Rc::clone(&ran);
                async move { ran.set(true) }
            });
            sibling.await.unwrap();
            assert!(yielder.await.unwrap());
        });
    }

    #[test]
    fn yield_loop_does_not_starve_timers() {
        Runtime::new().unwrap().block_on(async {
            let timer = spawn_local(crate::time::sleep(std::time::Duration::from_millis(5)));
            while !timer.is_finished() {
                yield_now().await;
            }
        });
    }
}
