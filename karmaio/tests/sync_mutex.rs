// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

#![cfg(all(feature = "sync", feature = "macros"))]

#[path = "common/mock_task.rs"]
#[macro_use]
mod mock_task;

use mock_task::{now_or_never, spawn};

flavor_tests! {
    use sync::Mutex;

    #[test]
    fn straight_execution() {
        let l = Mutex::new(100);

        {
            let mut t = spawn(l.lock());
            let mut g = assert_ready!(t.poll());
            assert_eq!(&*g, &100);
            *g = 99;
        }
        {
            let mut t = spawn(l.lock());
            let mut g = assert_ready!(t.poll());
            assert_eq!(&*g, &99);
            *g = 98;
        }
        {
            let mut t = spawn(l.lock());
            let g = assert_ready!(t.poll());
            assert_eq!(&*g, &98);
        }
    }

    #[test]
    fn straight_execution_owned() {
        let l = Ptr::new(Mutex::new(100));

        {
            let mut t = spawn(l.clone().lock_owned());
            let mut g = assert_ready!(t.poll());
            assert_eq!(&*g, &100);
            *g = 99;
        }
        {
            let mut t = spawn(l.clone().lock_owned());
            let mut g = assert_ready!(t.poll());
            assert_eq!(&*g, &99);
            *g = 98;
        }
        {
            let mut t = spawn(l.lock_owned());
            let g = assert_ready!(t.poll());
            assert_eq!(&*g, &98);
        }
    }

    #[test]
    fn readiness() {
        let l1 = Ptr::new(Mutex::new(100));
        let l2 = Ptr::clone(&l1);
        let mut t1 = spawn(l1.lock());
        let mut t2 = spawn(l2.lock());

        let g = assert_ready!(t1.poll());

        // We can't now acquire the lease since it's already held in g
        assert_pending!(t2.poll());

        // But once g unlocks, we can acquire it
        drop(g);
        assert!(t2.is_woken());
        let _t2 = assert_ready!(t2.poll());
    }

    /// Ensure a mutex is unlocked if a future holding the lock
    /// is aborted prematurely.
    #[karmaio::test]
    async fn aborted_future_1() {
        use std::time::Duration;
        use karmaio::time::{interval, timeout};

        let m1: Ptr<Mutex<usize>> = Ptr::new(Mutex::new(0));
        {
            let m2 = m1.clone();
            // Try to lock mutex in a future that is aborted prematurely
            timeout(Duration::from_millis(1u64), async move {
                let iv = interval(Duration::from_millis(1000));
                let mut iv = std::pin::pin!(iv);
                let _g = m2.lock().await;
                iv.as_mut().tick().await;
                iv.as_mut().tick().await;
            })
            .await
            .unwrap_err();
        }
        // This should succeed as there is no lock left for the mutex.
        timeout(Duration::from_millis(1u64), async move {
            let _g = m1.lock().await;
        })
        .await
        .expect("Mutex is locked");
    }

    #[test]
    fn try_lock() {
        let m: Mutex<usize> = Mutex::new(0);
        {
            let g1 = m.try_lock();
            assert!(g1.is_ok());
            let g2 = m.try_lock();
            assert!(g2.is_err());
        }
        let g3 = m.try_lock();
        assert!(g3.is_ok());
    }

    #[test]
    fn try_lock_owned() {
        let m: Ptr<Mutex<usize>> = Ptr::new(Mutex::new(0));
        {
            let g1 = m.clone().try_lock_owned();
            assert!(g1.is_ok());
            let g2 = m.clone().try_lock_owned();
            assert!(g2.is_err());
        }
        let g3 = m.try_lock_owned();
        assert!(g3.is_ok());
    }

    #[karmaio::test]
    async fn mutex_fifo_with_coop_budget() {
        let m = Ptr::new(Mutex::new(()));

        let mut t0 = spawn(m.clone().lock_owned());
        let g0 = assert_ready!(t0.poll());

        let m_a = Ptr::clone(&m);
        let mut t_a = spawn(async move {
            while now_or_never(karmaio::runtime::coop::consume_budget()).is_some() {}
            m_a.lock_owned().await
        });
        assert_pending!(t_a.poll());

        let mut t_b = spawn(m.clone().lock_owned());
        assert_pending!(t_b.poll());

        drop(g0);

        assert!(t_a.is_woken());
        assert!(!t_b.is_woken());
    }

    #[karmaio::test]
    async fn mutex_coop_drop_after_take_permit() {
        let m = Ptr::new(Mutex::new(()));
        let m_a = Ptr::clone(&m);
        let mut t_a = spawn(async move {
            while now_or_never(karmaio::runtime::coop::consume_budget()).is_some() {}
            m_a.lock_owned().await
        });
        assert_pending!(t_a.poll());
        drop(t_a);
        assert!(m.try_lock().is_ok());
    }
}
