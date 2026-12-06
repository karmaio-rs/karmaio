#![cfg(all(feature = "sync", feature = "macros"))]

#[path = "common/mock_task.rs"]
#[macro_use]
mod mock_task;

use mock_task::spawn;

flavor_tests! {
    use karmaio::sync::error::oneshot::{RecvError, TryRecvError};
    use sync::oneshot;

    #[test]
    fn receiver_wakes_when_value_is_sent() {
        let (tx, rx) = oneshot::channel();
        let mut rx = spawn(rx);
        assert_pending!(rx.poll());

        assert!(tx.send(7).is_ok());
        assert!(rx.is_woken());
        assert_eq!(assert_ready!(rx.poll()), Ok(7));
    }

    #[test]
    fn dropping_the_sender_closes_the_receiver() {
        let (tx, rx) = oneshot::channel::<i32>();
        let mut rx = spawn(rx);
        assert_pending!(rx.poll());

        drop(tx);
        assert!(rx.is_woken());
        let result: Result<i32, RecvError> = assert_ready!(rx.poll());
        assert!(result.is_err());
    }

    #[test]
    fn try_recv_reports_empty_then_value_then_closed() {
        let (tx, mut rx) = oneshot::channel();
        assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
        tx.send(1).unwrap();
        assert_eq!(rx.try_recv(), Ok(1));
        assert_eq!(rx.try_recv(), Err(TryRecvError::Closed));
    }

    #[test]
    fn sender_learns_when_the_receiver_drops() {
        let (mut tx, rx) = oneshot::channel::<i32>();
        let mut closed = spawn(async move { tx.closed().await });
        assert_pending!(closed.poll());

        drop(rx);
        assert!(closed.is_woken());
        assert_ready!(closed.poll());
    }

    #[test]
    fn send_returns_the_value_when_the_receiver_is_gone() {
        let (tx, rx) = oneshot::channel();
        drop(rx);
        assert_eq!(tx.send(3), Err(3));
    }
}

mod shared_only {
    use karmaio::sync::shared::oneshot;

    #[test]
    fn blocking_recv_gets_a_value_sent_from_a_runtime() {
        let (tx, rx) = oneshot::channel();
        let receiver = std::thread::spawn(move || rx.blocking_recv());
        karmaio::Runtime::new().unwrap().block_on(async move {
            tx.send("hello").unwrap();
        });
        assert_eq!(receiver.join().unwrap(), Ok("hello"));
    }
}
