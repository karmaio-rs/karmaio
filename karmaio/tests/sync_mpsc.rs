#![cfg(all(feature = "sync", feature = "macros"))]

#[path = "common/mock_task.rs"]
#[macro_use]
mod mock_task;

use mock_task::spawn;

flavor_tests! {
    use karmaio::stream::Stream;
    use karmaio::sync::error::mpsc::{TryRecvError, TrySendError};
    use sync::mpsc;

    #[test]
    fn bounded_send_waits_for_capacity() {
        let (tx, mut rx) = mpsc::channel(1);
        assert_ready!(spawn(tx.send(1)).poll()).unwrap();

        let mut second = spawn(tx.send(2));
        assert_pending!(second.poll());

        assert_eq!(rx.try_recv(), Ok(1));
        assert!(second.is_woken());
        assert_ready!(second.poll()).unwrap();
        assert_eq!(rx.try_recv(), Ok(2));
    }

    #[test]
    fn receiver_wakes_when_a_message_arrives() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut recv = spawn(async move { rx.recv().await });
        assert_pending!(recv.poll());

        tx.send("hi").unwrap();
        assert!(recv.is_woken());
        assert_eq!(assert_ready!(recv.poll()), Some("hi"));
    }

    #[test]
    fn recv_drains_the_buffer_then_returns_none_once_senders_are_gone() {
        let (tx, mut rx) = mpsc::channel(4);
        let tx2 = tx.clone();
        tx.try_send(1).unwrap();
        tx2.try_send(2).unwrap();
        drop((tx, tx2));

        assert_eq!(rx.try_recv(), Ok(1));
        assert_eq!(rx.try_recv(), Ok(2));
        assert_eq!(rx.try_recv(), Err(TryRecvError::Disconnected));
        assert_eq!(assert_ready!(spawn(rx.recv()).poll()), None);
    }

    #[test]
    fn try_send_reports_full_and_closed() {
        let (tx, mut rx) = mpsc::channel(1);
        tx.try_send(1).unwrap();
        assert!(matches!(tx.try_send(2), Err(TrySendError::Full(2))));

        rx.close();
        assert!(matches!(tx.try_send(3), Err(TrySendError::Closed(3))));
        // Closing still lets the receiver drain what was sent before.
        assert_eq!(rx.try_recv(), Ok(1));
    }

    #[test]
    fn a_reserved_permit_holds_capacity_until_used() {
        let (tx, mut rx) = mpsc::channel(1);
        let permit = tx.try_reserve().unwrap();
        assert!(matches!(tx.try_send(1), Err(TrySendError::Full(1))));

        permit.send(2);
        assert_eq!(rx.try_recv(), Ok(2));
        assert_eq!(tx.capacity(), 1);
    }

    #[test]
    fn weak_senders_do_not_keep_the_channel_open() {
        let (tx, mut rx) = mpsc::channel::<i32>(1);
        let weak = tx.downgrade();
        assert!(weak.upgrade().is_some());

        drop(tx);
        assert!(weak.upgrade().is_none());
        assert_eq!(rx.try_recv(), Err(TryRecvError::Disconnected));
    }

    #[test]
    fn recv_many_takes_up_to_the_limit() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        for i in 0..5 {
            tx.send(i).unwrap();
        }
        let mut buffer = Vec::new();
        assert_eq!(assert_ready!(spawn(rx.recv_many(&mut buffer, 3)).poll()), 3);
        assert_eq!(buffer, [0, 1, 2]);
    }

    #[karmaio::test]
    async fn receivers_are_streams() {
        let (tx, mut rx) = mpsc::channel(8);
        karmaio::runtime::spawn_local(async move {
            for i in 0..3 {
                tx.send(i).await.unwrap();
            }
        });

        let mut received = Vec::new();
        while let Some(value) = rx.next().await {
            received.push(value);
        }
        assert_eq!(received, [0, 1, 2]);
    }
}

mod shared_only {
    use karmaio::sync::shared::mpsc;

    #[test]
    fn blocking_send_and_recv_bridge_threads_and_runtimes() {
        let (to_runtime, mut from_thread) = mpsc::channel(1);
        let (to_thread, mut from_runtime) = mpsc::channel(1);

        let thread = std::thread::spawn(move || {
            for i in 0..100 {
                to_runtime.blocking_send(i).unwrap();
                assert_eq!(from_runtime.blocking_recv(), Some(i * 2));
            }
        });
        karmaio::Runtime::new().unwrap().block_on(async move {
            while let Some(i) = from_thread.recv().await {
                to_thread.send(i * 2).await.unwrap();
            }
        });
        thread.join().unwrap();
    }
}
