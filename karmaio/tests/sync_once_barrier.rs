#![cfg(all(feature = "sync", feature = "macros"))]

#[path = "common/mock_task.rs"]
#[macro_use]
mod mock_task;

use mock_task::spawn;

flavor_tests! {
    use sync::{Barrier, OnceCell, SetOnce};

    #[test]
    fn once_cell_runs_the_initializer_once() {
        let cell = OnceCell::new();
        assert_eq!(*assert_ready!(spawn(cell.get_or_init(|| async { 1 })).poll()), 1);
        assert_eq!(*assert_ready!(spawn(cell.get_or_init(|| async { 2 })).poll()), 1);
        assert!(cell.set(3).is_err());
    }

    #[test]
    fn once_cell_retries_after_a_failed_initializer() {
        let cell = OnceCell::new();
        let failed = assert_ready!(spawn(cell.get_or_try_init(|| async { Err::<u32, _>("no") })).poll());
        assert_eq!(failed, Err("no"));
        assert!(!cell.initialized());

        let ok = assert_ready!(spawn(cell.get_or_try_init(|| async { Ok::<_, &str>(7) })).poll());
        assert_eq!(ok, Ok(&7));
    }

    #[test]
    fn concurrent_initializers_wait_for_the_first() {
        let cell = OnceCell::new();
        let mut first = spawn(cell.get_or_init(std::future::pending::<u32>));
        assert_pending!(first.poll());

        let mut second = spawn(cell.get_or_init(|| async { 2 }));
        assert_pending!(second.poll());

        // Cancelling the first initializer lets the second one run.
        drop(first);
        assert!(second.is_woken());
        assert_eq!(*assert_ready!(second.poll()), 2);
    }

    #[test]
    fn set_once_wakes_waiters() {
        let once = SetOnce::new();
        let mut wait = spawn(once.wait());
        assert_pending!(wait.poll());

        once.set(5).unwrap();
        assert!(wait.is_woken());
        assert_eq!(*assert_ready!(wait.poll()), 5);
        assert!(once.set(6).is_err());
    }

    #[test]
    fn barrier_releases_everyone_and_elects_one_leader() {
        let barrier = Barrier::new(3);
        let mut waiters: Vec<_> = (0..3).map(|_| spawn(barrier.wait())).collect();
        assert_pending!(waiters[0].poll());
        assert_pending!(waiters[1].poll());

        let last = assert_ready!(waiters[2].poll());
        let mut leaders = usize::from(last.is_leader());
        for waiter in &mut waiters[..2] {
            assert!(waiter.is_woken());
            leaders += usize::from(assert_ready!(waiter.poll()).is_leader());
        }
        assert_eq!(leaders, 1);
    }
}
