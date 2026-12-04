// Verifies that the cooperative budget lets sibling tasks run while one task
// keeps finding work ready.

use std::{cell::Cell, rc::Rc};

use karmaio::runtime::{
    Runtime,
    coop::{consume_budget, has_budget_remaining, unconstrained},
};

#[test]
fn busy_task_yields_to_its_siblings() {
    let mut runtime = Runtime::new().expect("runtime start");
    runtime.block_on(async {
        let sibling_ran = Rc::new(Cell::new(false));

        let flag = Rc::clone(&sibling_ran);
        let busy = karmaio::runtime::spawn_local(async move {
            let mut iterations = 0u64;
            // `consume_budget` is always ready while budget remains, so
            // without forced yields this loop would never let the sibling run.
            while !flag.get() {
                consume_budget().await;
                iterations += 1;
            }
            iterations
        });

        let flag = Rc::clone(&sibling_ran);
        karmaio::runtime::spawn_local(async move { flag.set(true) });

        let iterations = busy.await.expect("busy task completes");
        assert!(sibling_ran.get());
        assert!(iterations >= 1);
    });
}

#[test]
fn tasks_start_with_budget_and_unconstrained_lifts_it() {
    let mut runtime = Runtime::new().expect("runtime start");
    runtime.block_on(async {
        assert!(has_budget_remaining());

        unconstrained(async {
            for _ in 0..10_000 {
                consume_budget().await;
                assert!(has_budget_remaining());
            }
        })
        .await;
    });
}
