//! `join!`, `try_join!` and `select!`.

#![cfg(feature = "macros")]

use std::{cell::Cell, future::pending, rc::Rc};

use karmaio::runtime::{spawn_local, yield_now};

/// Sets its flag when dropped.
struct DropFlag(Rc<Cell<bool>>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

#[karmaio::test]
async fn join_runs_futures_concurrently() {
    let step = Cell::new(0);
    let wait_for = async |n| {
        while step.get() != n {
            yield_now().await;
        }
        step.set(n + 1);
        n
    };
    // Each future waits for the other, so this only completes concurrently.
    assert_eq!(karmaio::join!(wait_for(1), wait_for(0), wait_for(2)), (1, 0, 2));
}

#[karmaio::test]
async fn try_join_returns_first_error_and_drops_the_rest() {
    let dropped = Rc::new(Cell::new(false));
    let guard = DropFlag(Rc::clone(&dropped));
    let stuck = async move {
        let _guard = guard;
        pending::<Result<(), &str>>().await
    };
    let result = karmaio::try_join!(stuck, async { Err::<(), _>("failed") });
    assert_eq!(result, Err("failed"));
    assert!(dropped.get());
    assert_eq!(
        karmaio::try_join!(async { Ok::<_, ()>(1) }, async { Ok(2) }),
        Ok((1, 2))
    );
}

#[karmaio::test]
async fn select_drops_losing_branches() {
    let dropped = Rc::new(Cell::new(false));
    let guard = DropFlag(Rc::clone(&dropped));
    let value = karmaio::select! {
        _ = async move { let _guard = guard; pending::<()>().await } => 0,
        n = async { 7 } => n,
    };
    assert_eq!(value, 7);
    assert!(dropped.get());
}

#[karmaio::test]
async fn select_skips_disabled_and_mismatched_branches() {
    let enabled = false;
    let value = karmaio::select! {
        biased;
        n = async { 1 }, if enabled => n,
        Some(n) = async { None::<i32> } => n,
        Some(n) = async { yield_now().await; Some(4) } => n,
    };
    assert_eq!(value, 4);

    // Locals named like the expansion's internals stay the caller's.
    let (__disabled, __branch, __cx) = (1, 2, 3);
    let value = karmaio::select! {
        Ok(n) = async { Err::<i32, ()>(()) } => n,
        else => -(__disabled + __branch + __cx),
    };
    assert_eq!(value, -6);
}

#[karmaio::test]
async fn select_handlers_control_the_enclosing_loop() {
    let mut rounds = 0;
    let result: Result<i32, &str> = async {
        loop {
            rounds += 1;
            karmaio::select! {
                n = async { rounds } => {
                    if n < 3 {
                        continue;
                    }
                    Err("stop")?;
                }
            }
        }
    }
    .await;
    assert_eq!((result, rounds), (Err("stop"), 3));
}

#[karmaio::test]
async fn select_loop_on_ready_branches_yields_to_siblings() {
    let done = Rc::new(Cell::new(false));
    spawn_local({
        let done = Rc::clone(&done);
        async move { done.set(true) }
    });
    let looper = spawn_local(async move {
        // Never awaits a pending future: only the coop budget makes it yield.
        while !done.get() {
            karmaio::select! {
                _ = async {} => {}
            }
        }
    });
    looper.await.unwrap();
}
