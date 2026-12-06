#![cfg(all(feature = "sync", feature = "macros"))]

#[path = "common/mock_task.rs"]
#[macro_use]
mod mock_task;

use mock_task::spawn;

flavor_tests! {
    use karmaio::stream::Stream;
    use sync::{broadcast, watch};

    #[test]
    fn watch_receivers_see_only_the_latest_value() {
        let (tx, mut rx) = watch::channel(0);
        let mut changed = spawn(async move {
            rx.changed().await.unwrap();
            *rx.borrow_and_update()
        });
        assert_pending!(changed.poll());

        tx.send(1).unwrap();
        tx.send(2).unwrap();
        assert!(changed.is_woken());
        assert_eq!(assert_ready!(changed.poll()), 2);
    }

    #[test]
    fn watch_changed_fails_once_the_sender_is_gone() {
        let (tx, mut rx) = watch::channel("a");
        tx.send_modify(|value| *value = "b");
        drop(tx);

        // A closed channel is reported, but the last value can still be read.
        assert!(rx.has_changed().is_err());
        assert_eq!(*rx.borrow_and_update(), "b");
        assert!(assert_ready!(spawn(rx.changed()).poll()).is_err());
    }

    #[test]
    fn broadcast_delivers_every_value_to_every_receiver() {
        let (tx, mut rx1) = broadcast::channel(4);
        let mut rx2 = tx.subscribe();
        assert_eq!(tx.send(1).unwrap(), 2);

        assert_eq!(rx1.try_recv(), Ok(1));
        assert_eq!(rx2.try_recv(), Ok(1));
        assert_eq!(rx1.try_recv(), Err(karmaio::sync::error::broadcast::TryRecvError::Empty));
    }

    #[test]
    fn broadcast_reports_lag_and_skips_ahead() {
        let (tx, mut rx) = broadcast::channel(2);
        for i in 0..5 {
            tx.send(i).unwrap();
        }
        assert_eq!(rx.try_recv(), Err(karmaio::sync::error::broadcast::TryRecvError::Lagged(3)));
        assert_eq!(rx.try_recv(), Ok(3));
        assert_eq!(rx.try_recv(), Ok(4));
    }

    #[test]
    fn broadcast_receiver_wakes_on_send() {
        let (tx, mut rx) = broadcast::channel(2);
        let mut recv = spawn(async move { rx.recv().await });
        assert_pending!(recv.poll());

        tx.send("hi").unwrap();
        assert!(recv.is_woken());
        assert_eq!(assert_ready!(recv.poll()), Ok("hi"));
    }

    #[karmaio::test]
    async fn broadcast_receivers_are_streams() {
        let (tx, mut rx) = broadcast::channel(4);
        for i in 0..3 {
            tx.send(i).unwrap();
        }
        drop(tx);

        let mut received = Vec::new();
        while let Some(value) = rx.next().await {
            received.push(value.unwrap());
        }
        assert_eq!(received, [0, 1, 2]);
    }
}
