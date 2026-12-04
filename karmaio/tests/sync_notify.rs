// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

#![cfg(all(feature = "sync", feature = "macros"))]

#[path = "common/mock_task.rs"]
#[macro_use]
mod mock_task;

use mock_task::spawn;

flavor_tests! {
    use sync::Notify;

    #[test]
    fn notify_notified_one() {
        let notify = Notify::new();
        let mut notified = spawn(async { notify.notified().await });

        notify.notify_one();
        assert_ready!(notified.poll());
    }

    #[test]
    fn notify_multi_notified_one() {
        let notify = Notify::new();
        let mut notified1 = spawn(async { notify.notified().await });
        let mut notified2 = spawn(async { notify.notified().await });

        // add two waiters into the queue
        assert_pending!(notified1.poll());
        assert_pending!(notified2.poll());

        // should wakeup the first one
        notify.notify_one();
        assert_ready!(notified1.poll());
        assert_pending!(notified2.poll());
    }

    #[test]
    fn notified_multi_notify() {
        let notify = Notify::new();
        let mut notified1 = spawn(async { notify.notified().await });
        let mut notified2 = spawn(async { notify.notified().await });

        assert_pending!(notified1.poll());
        assert_pending!(notified2.poll());

        notify.notify_one();
        assert!(notified1.is_woken());
        assert!(!notified2.is_woken());

        assert_ready!(notified1.poll());
        assert_pending!(notified2.poll());
    }

    #[test]
    fn notified_multi_notify_drop_one() {
        let notify = Notify::new();
        let mut notified1 = spawn(async { notify.notified().await });
        let mut notified2 = spawn(async { notify.notified().await });

        assert_pending!(notified1.poll());
        assert_pending!(notified2.poll());

        notify.notify_one();

        assert!(notified1.is_woken());
        assert!(!notified2.is_woken());

        drop(notified1);

        assert!(notified2.is_woken());
        assert_ready!(notified2.poll());
    }

    #[test]
    fn test_enable_consumes_permit() {
        let notify = Notify::new();

        // Add a permit.
        notify.notify_one();

        let mut future1 = spawn(notify.notified());
        future1.enter(|_, fut| assert!(fut.enable()));

        let mut future2 = spawn(notify.notified());
        future2.enter(|_, fut| assert!(!fut.enable()));
    }

    #[test]
    fn test_waker_update() {
        use std::{future::Future, task::Context};

        let notify = Notify::new();
        let mut future = spawn(notify.notified());

        future.enter(|_, fut| assert_pending!(fut.poll(&mut Context::from_waker(std::task::Waker::noop()))));

        assert_pending!(future.poll());
        notify.notify_one();

        assert!(future.is_woken());
    }

    #[test]
    fn unpolled_future_completed_by_notify_waiters_preserves_notify_one_permit() {
        use mock_task::now_or_never;

        let notify = Notify::new();
        let notified1 = notify.notified();
        notify.notify_waiters();
        notify.notify_one();
        assert!(now_or_never(notified1).is_some());
        let notified2 = notify.notified();
        assert!(now_or_never(notified2).is_some());
    }
}

/// Tests that need threads, `Send` wakers or `blocking_*` methods.
mod shared_only {
    use karmaio::sync::shared as sync;
    use std::sync::Arc as Ptr;
    use sync::Notify;

    #[test]
    fn notify_in_drop_after_wake() {
        use std::{
            future::Future,
            task::{Wake, Waker},
        };

        let notify = Ptr::new(Notify::new());

        struct NotifyOnDrop(Ptr<Notify>);

        #[allow(clippy::manual_noop_waker, reason = "the test needs the waker's `Drop` side effect")]
        impl Wake for NotifyOnDrop {
            fn wake(self: Ptr<Self>) {}
        }

        impl Drop for NotifyOnDrop {
            fn drop(&mut self) {
                self.0.notify_waiters();
            }
        }

        let mut fut = Box::pin(async {
            notify.notified().await;
        });

        {
            let waker = Waker::from(Ptr::new(NotifyOnDrop(notify.clone())));
            let mut cx = std::task::Context::from_waker(&waker);
            assert!(fut.as_mut().poll(&mut cx).is_pending());
        }

        // Now, notifying **should not** deadlock
        notify.notify_waiters();
    }
}
