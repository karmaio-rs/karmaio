// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

#![cfg(all(feature = "sync", feature = "macros"))]

#[path = "common/mock_task.rs"]
#[macro_use]
mod mock_task;

flavor_tests! {
    use sync::Semaphore;

    #[test]
    fn try_acquire() {
        let sem = Semaphore::new(1);
        {
            let p1 = sem.try_acquire();
            assert!(p1.is_ok());
            let p2 = sem.try_acquire();
            assert!(p2.is_err());
        }
        let p3 = sem.try_acquire();
        assert!(p3.is_ok());
    }

    #[karmaio::test]
    async fn acquire() {
        let sem = Ptr::new(Semaphore::new(1));
        let p1 = sem.try_acquire().unwrap();
        let sem_clone = sem.clone();
        let j = karmaio::runtime::spawn_local(async move {
            let _p2 = sem_clone.acquire().await;
        });
        drop(p1);
        j.await.unwrap();
    }

    #[test]
    fn try_acquire_many_owned() {
        let sem = Ptr::new(Semaphore::new(42));
        {
            let p1 = sem.clone().try_acquire_many_owned(42);
            assert!(p1.is_ok());
            let p2 = sem.clone().try_acquire_owned();
            assert!(p2.is_err());
        }
        let p3 = sem.clone().try_acquire_many_owned(32);
        assert!(p3.is_ok());
        let p4 = sem.clone().try_acquire_many_owned(10);
        assert!(p4.is_ok());
        assert!(sem.try_acquire_owned().is_err());
    }

    #[karmaio::test]
    async fn acquire_many_owned_waits_for_permits() {
        let semaphore = Ptr::new(Semaphore::new(42));
        let permit32 = semaphore.clone().try_acquire_many_owned(32).unwrap();
        let acquired = Ptr::new(sync::Notify::new());
        let notify = Ptr::clone(&acquired);
        let join_handle = karmaio::runtime::spawn_local(async move {
            let _permit10 = semaphore.clone().acquire_many_owned(10).await.unwrap();
            notify.notify_one();
            let _permit32 = semaphore.acquire_many_owned(32).await.unwrap();
        });
        acquired.notified().await;
        drop(permit32);
        join_handle.await.unwrap();
    }

    #[test]
    fn add_permits_closed() {
        for size in 0..4 {
            for add in 0..4 {
                let sem = Ptr::new(Semaphore::new(size));
                sem.close();
                sem.add_permits(add);
                assert_eq!(sem.available_permits(), size + add);
                assert!(sem.is_closed());
            }
        }
    }

    #[test]
    fn forget() {
        let sem = Ptr::new(Semaphore::new(1));
        {
            let p = sem.try_acquire().unwrap();
            assert_eq!(sem.available_permits(), 0);
            p.forget();
            assert_eq!(sem.available_permits(), 0);
        }
        assert_eq!(sem.available_permits(), 0);
        assert!(sem.try_acquire().is_err());
    }

    #[test]
    fn merge() {
        let sem = Ptr::new(Semaphore::new(3));
        {
            let mut p1 = sem.try_acquire().unwrap();
            assert_eq!(sem.available_permits(), 2);
            let p2 = sem.try_acquire_many(2).unwrap();
            assert_eq!(sem.available_permits(), 0);
            p1.merge(p2);
            assert_eq!(sem.available_permits(), 0);
        }
        assert_eq!(sem.available_permits(), 3);
    }

    #[test]
    #[should_panic]
    fn merge_unrelated_permits() {
        let sem1 = Ptr::new(Semaphore::new(3));
        let sem2 = Ptr::new(Semaphore::new(3));
        let mut p1 = sem1.try_acquire().unwrap();
        let p2 = sem2.try_acquire().unwrap();
        p1.merge(p2);
    }

    #[test]
    fn split() {
        let sem = Semaphore::new(5);
        let mut p1 = sem.try_acquire_many(3).unwrap();
        assert_eq!(sem.available_permits(), 2);
        assert_eq!(p1.num_permits(), 3);
        let mut p2 = p1.split(1).unwrap();
        assert_eq!(sem.available_permits(), 2);
        assert_eq!(p1.num_permits(), 2);
        assert_eq!(p2.num_permits(), 1);
        let p3 = p1.split(0).unwrap();
        assert_eq!(p3.num_permits(), 0);
        drop(p1);
        assert_eq!(sem.available_permits(), 4);
        let p4 = p2.split(1).unwrap();
        assert_eq!(p2.num_permits(), 0);
        assert_eq!(p4.num_permits(), 1);
        assert!(p2.split(1).is_none());
        drop(p2);
        assert_eq!(sem.available_permits(), 4);
        drop(p3);
        assert_eq!(sem.available_permits(), 4);
        drop(p4);
        assert_eq!(sem.available_permits(), 5);
    }

    #[test]
    #[should_panic]
    fn panic_when_exceeds_maxpermits() {
        let _ = Semaphore::new(Semaphore::MAX_PERMITS + 1);
    }

    #[test]
    fn close_wakes_all_waiters() {
        use std::task::{Wake, Waker};
        use std::future::Future;
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use std::task::{Context, Poll};

        // More waiters than are woken in one batch.
        const WAITERS: usize = 100;

        struct CountWakes(AtomicUsize);

        impl Wake for CountWakes {
            fn wake(self: std::sync::Arc<Self>) {
                self.wake_by_ref();
            }

            fn wake_by_ref(self: &std::sync::Arc<Self>) {
                self.0.fetch_add(1, SeqCst);
            }
        }

        let sem = Semaphore::new(0);
        let wakes = std::sync::Arc::new(CountWakes(AtomicUsize::new(0)));
        let waker = Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);

        let mut acquires: Vec<_> = (0..WAITERS).map(|_| Box::pin(sem.acquire())).collect();
        for acquire in &mut acquires {
            assert!(acquire.as_mut().poll(&mut cx).is_pending());
        }

        sem.close();
        assert_eq!(wakes.0.load(SeqCst), WAITERS);

        for acquire in &mut acquires {
            assert!(matches!(
                acquire.as_mut().poll(&mut cx),
                Poll::Ready(Err(_))
            ));
        }
    }
}

/// Tests that need threads, `Send` wakers or `blocking_*` methods.
mod shared_only {
    use karmaio::sync::shared as sync;
    use std::sync::Arc as Ptr;
    use sync::Semaphore;

    #[test]
    fn close_wakes_waiters_outside_lock() {
        use std::future::Future;
        use std::task::Context;
        use std::task::{Wake, Waker};

        struct ReleaseOnWake(Ptr<Semaphore>);

        impl Wake for ReleaseOnWake {
            fn wake(self: Ptr<Self>) {
                self.wake_by_ref();
            }

            fn wake_by_ref(self: &Ptr<Self>) {
                self.0.add_permits(1);
            }
        }

        let sem = Ptr::new(Semaphore::new(0));

        let mut fut = Box::pin(async {
            let _ = sem.acquire().await;
        });

        let waker = Waker::from(Ptr::new(ReleaseOnWake(sem.clone())));
        let mut cx = Context::from_waker(&waker);
        assert!(fut.as_mut().poll(&mut cx).is_pending());

        // The waker releases a permit when it is woken. This shouldn't deadlock.
        sem.close();
        assert_eq!(sem.available_permits(), 1);
    }

    #[test]
    fn blocking_acquire_waits_for_permit() {
        let sem = Ptr::new(Semaphore::new(0));

        let sem2 = sem.clone();
        let handle = std::thread::spawn(move || {
            // Blocks until a permit becomes available.
            let _permit = sem2.blocking_acquire().unwrap();
        });

        sem.add_permits(1);

        handle.join().unwrap();
    }

    #[test]
    fn blocking_acquire_closed() {
        let sem = Ptr::new(Semaphore::new(1));
        sem.close();
        assert!(sem.blocking_acquire().is_err());
        assert!(sem.blocking_acquire_many(2).is_err());
        assert!(sem.clone().blocking_acquire_owned().is_err());
        assert!(sem.clone().blocking_acquire_many_owned(2).is_err());
    }

    #[karmaio::test]
    #[should_panic = "cannot block the current thread from within a karmaio runtime"]
    async fn blocking_acquire_in_async_context() {
        let sem = Semaphore::new(1);
        // Calling a blocking method from an async context must panic.
        let _permit = sem.blocking_acquire();
    }
}
