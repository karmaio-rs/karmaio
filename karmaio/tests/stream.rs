//! Integration coverage for the stream combinators, constructors and
//! adapters, and for how racing combinators settle the `next()` that loses.

#![cfg(all(feature = "stream", feature = "macros"))]

use std::time::Duration;

use karmaio::stream::{self, Stream, StreamExt, TryStreamExt};
use karmaio::time::{Instant, sleep};

#[karmaio::test]
async fn single_pass_combinators_compose() {
    let items: Vec<_> = stream::iter(1..=20)
        .skip(2)
        .filter(|n| n % 2 == 1)
        .map(|n| n * 10)
        .take_while(|&n| n < 170)
        .enumerate()
        .collect()
        .await;
    assert_eq!(
        items,
        [(0, 30), (1, 50), (2, 70), (3, 90), (4, 110), (5, 130), (6, 150)]
    );

    let chunks: Vec<Vec<_>> = stream::iter(1..=7).chain(stream::once(8)).chunks(3).collect().await;
    assert_eq!(chunks, [vec![1, 2, 3], vec![4, 5, 6], vec![7, 8]]);

    let flat: Vec<_> = stream::iter([2, 0, 3])
        .flat_map(|n| stream::repeat(n).take(n))
        .collect()
        .await;
    assert_eq!(flat, [2, 2, 3, 3, 3]);

    let pairs: Vec<_> = stream::iter("abc".chars()).zip(stream::iter(1..)).collect().await;
    assert_eq!(pairs, [('a', 1), ('b', 2), ('c', 3)]);

    let mut numbers = stream::iter(1..=5).peekable();
    assert_eq!(numbers.peek().await, Some(&1));
    assert_eq!(numbers.next_if(|&n| n > 1).await, None);
    assert_eq!(numbers.next().await, Some(1));
    assert!(numbers.any(|n| n == 3).await);
    assert_eq!(numbers.fold(0, |sum, n| sum + n).await, 9);
}

#[karmaio::test]
async fn unfold_and_then_run_async_steps() {
    let squares: Vec<_> = stream::unfold(1u32, |n| async move { (n <= 4).then(|| (n * n, n + 1)) })
        .then(|n| async move {
            sleep(Duration::from_millis(1)).await;
            n + 1
        })
        .collect()
        .await;
    assert_eq!(squares, [2, 5, 10, 17]);

    let parsed: Result<Vec<u8>, _> = stream::iter(["1", "2", "x", "4"])
        .map(str::parse::<u8>)
        .try_collect()
        .await;
    assert!(parsed.is_err());

    let mut fallible = stream::iter([Ok(1), Err("boom"), Ok(3)]);
    assert_eq!(fallible.try_next().await, Ok(Some(1)));
    assert_eq!(fallible.try_next().await, Err("boom"));
    // Items after an error stay in the stream.
    assert_eq!(fallible.try_fold(0, |sum, n| Ok(sum + n)).await, Ok(3));
}

#[karmaio::test]
async fn buffered_keeps_order_and_buffer_unordered_does_not() {
    let delays = [30u64, 5, 15];
    let job = |ms: u64| async move {
        sleep(Duration::from_millis(ms)).await;
        ms
    };

    let ordered: Vec<_> = stream::iter(delays).map(job).buffered(3).collect().await;
    assert_eq!(ordered, delays);

    let unordered: Vec<_> = stream::iter(delays).map(job).buffer_unordered(3).collect().await;
    assert_eq!(unordered, [5, 15, 30]);

    let started = Instant::now();
    let done = stream::iter([20u64; 4]).map(job).buffer_unordered(2).count().await;
    assert_eq!(done, 4);
    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(40), "limit not applied: {elapsed:?}");
    assert!(
        elapsed < Duration::from_millis(80),
        "futures did not overlap: {elapsed:?}"
    );
}

#[karmaio::test]
async fn chunks_timeout_flushes_a_partial_chunk_at_the_deadline() {
    let slow = stream::iter([1, 2, 3, 4]).then(|n| async move {
        if n == 3 {
            sleep(Duration::from_millis(60)).await;
        }
        n
    });
    let chunks: Vec<_> = slow.chunks_timeout(3, Duration::from_millis(20)).collect().await;
    // Item 3 was still in progress when the first chunk's deadline passed. Its
    // future lives in `then`, so it finishes and opens the next chunk.
    assert_eq!(chunks, [vec![1, 2], vec![3, 4]]);
}

#[karmaio::test]
async fn timeout_keeps_a_stored_future_running_across_calls() {
    let mut slow = stream::iter([40u64, 1])
        .then(|ms| async move {
            sleep(Duration::from_millis(ms)).await;
            ms
        })
        .timeout(Duration::from_millis(25));

    assert!(slow.next().await.unwrap().is_err());
    // The 40 ms step was never restarted: it completes exactly once.
    assert_eq!(slow.next().await.unwrap(), Ok(40));
    assert_eq!(slow.next().await.unwrap(), Ok(1));
    assert!(slow.next().await.is_none());
}

#[karmaio::test]
async fn take_until_stops_when_the_future_completes() {
    let ticks = karmaio::time::interval(Duration::from_millis(5));
    let taken = ticks.take_until(sleep(Duration::from_millis(28))).count().await;
    // Windows timers fire on a system tick of about 15.6 ms, so a 5 ms interval produces fewer ticks there. The upper
    // bound still shows that the stream ended when the future completed.
    let at_least = if cfg!(windows) { 2 } else { 5 };
    assert!((at_least..=7).contains(&taken), "took {taken} ticks");
}

#[karmaio::test]
async fn throttle_spaces_items() {
    let started = Instant::now();
    let n = stream::iter(0..4).throttle(Duration::from_millis(10)).count().await;
    assert_eq!(n, 4);
    assert!(started.elapsed() >= Duration::from_millis(30));
}

#[cfg(feature = "sync")]
mod channels {
    use super::*;
    use karmaio::runtime::spawn_local;
    use karmaio::sync::local::{mpsc, watch};

    #[karmaio::test]
    async fn merge_interleaves_and_loses_nothing() {
        let (a_tx, a_rx) = mpsc::unbounded_channel();
        let (b_tx, b_rx) = mpsc::unbounded_channel();
        spawn_local(async move {
            for n in 0..50 {
                a_tx.send(n).unwrap();
                if n % 7 == 0 {
                    sleep(Duration::from_millis(1)).await;
                }
            }
        });
        spawn_local(async move {
            for n in 100..150 {
                b_tx.send(n).unwrap();
                if n % 5 == 0 {
                    sleep(Duration::from_millis(1)).await;
                }
            }
        });

        let mut merged: Vec<_> = a_rx.merge(b_rx).collect().await;
        merged.sort_unstable();
        assert_eq!(merged, (0..50).chain(100..150).collect::<Vec<_>>());
    }

    #[karmaio::test]
    async fn select_all_rotates_and_drops_ended_streams() {
        let mut set = stream::select_all([
            stream::iter(vec![1, 2, 3]),
            stream::iter(vec![10]),
            stream::iter(vec![]),
        ]);
        let mut seen = Vec::new();
        while let Some(n) = set.next().await {
            seen.push(n);
        }
        assert_eq!(seen, [1, 10, 2, 3]);
        assert!(set.is_empty());
    }

    #[karmaio::test]
    async fn timeout_on_a_channel_neither_hangs_nor_loses_items() {
        let (tx, rx) = mpsc::unbounded_channel::<u32>();
        let mut rx = rx.timeout(Duration::from_millis(5));
        assert!(rx.next().await.unwrap().is_err());
        tx.send(7).unwrap();
        assert_eq!(rx.next().await.unwrap(), Ok(7));
        drop(tx);
        assert!(rx.next().await.is_none());
    }

    #[karmaio::test]
    async fn watch_receiver_yields_unseen_values() {
        let (tx, rx) = watch::channel(0);
        spawn_local(async move {
            for n in 1..=3 {
                sleep(Duration::from_millis(2)).await;
                tx.send(n).unwrap();
            }
        });
        assert_eq!(rx.collect::<Vec<_>>().await, [1, 2, 3]);
    }
}

#[cfg(feature = "net")]
mod io {
    use super::*;
    use karmaio::buf::BufResult;
    use karmaio::net::udp::UdpSocket;
    use karmaio::runtime::is_operation_canceled;

    /// A stream that runs its own receive inside `next()`, so dropping
    /// `next()` would lose the receive.
    struct RawRecv(UdpSocket);

    impl Stream for RawRecv {
        type Item = std::io::Result<Vec<u8>>;

        async fn next(&mut self) -> Option<Self::Item> {
            let BufResult(result, buf) = self.0.recv(Vec::with_capacity(64)).await;
            Some(result.map(|n| buf[..n].to_vec()))
        }
    }

    /// Losing a race must cancel that receive and wait for it, not drop it.
    #[karmaio::test]
    async fn timeout_settles_a_raw_receive_instead_of_dropping_it() {
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = receiver.local_addr().unwrap();
        let mut datagrams = RawRecv(receiver).timeout(Duration::from_millis(10));

        assert!(datagrams.next().await.unwrap().is_err(), "expected the timer to win");
        // The receive was canceled and settled; its outcome comes next.
        let settled = datagrams.next().await.unwrap().unwrap();
        assert!(is_operation_canceled(&settled.unwrap_err()));

        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        sender.send_to(b"ping".to_vec(), addr).await.0.unwrap();
        assert_eq!(datagrams.next().await.unwrap().unwrap().unwrap(), b"ping");
    }

    /// A step future kept in `unfold` survives the timeout: its receive is
    /// neither canceled nor restarted.
    #[karmaio::test]
    async fn timeout_leaves_an_unfold_step_running() {
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = receiver.local_addr().unwrap();
        let datagrams = stream::unfold(receiver, |socket| async move {
            let BufResult(result, buf) = socket.recv(Vec::with_capacity(64)).await;
            Some((result.map(|n| buf[..n].to_vec()), socket))
        });
        let mut datagrams = datagrams.timeout(Duration::from_millis(10));

        assert!(datagrams.next().await.unwrap().is_err());
        assert!(datagrams.next().await.unwrap().is_err());
        let sender = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        sender.send_to(b"ping".to_vec(), addr).await.0.unwrap();
        assert_eq!(datagrams.next().await.unwrap().unwrap().unwrap(), b"ping");
    }

    /// An adapter that keeps its read in flight is left alone: the timeout
    /// does not cancel it, and no error item appears.
    #[cfg(feature = "bytes")]
    #[karmaio::test]
    async fn timeout_leaves_a_drop_safe_reader_untouched() {
        use karmaio::io::{
            AsyncWriteExt,
            framed::{BytesCodec, FramedRead},
        };
        use karmaio::net::tcp::{TcpListener, TcpStream};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (client, accepted) = karmaio::join!(TcpStream::connect(addr), listener.accept());
        let mut client = client.unwrap();
        let (server, _) = accepted.unwrap();

        let mut chunks = FramedRead::new(server, BytesCodec::new()).timeout(Duration::from_millis(10));
        assert!(chunks.next().await.unwrap().is_err());
        assert!(chunks.next().await.unwrap().is_err());
        client.write_all(b"hello".to_vec()).await.0.unwrap();
        assert_eq!(&chunks.next().await.unwrap().unwrap().unwrap()[..], b"hello");
    }
}

#[karmaio::test]
async fn stream_reader_reads_across_chunks_and_fails_on_error_items() {
    use std::io::{Error, ErrorKind};

    use karmaio::buf::IoBuf;
    use karmaio::io::{AsyncBufRead, AsyncReadExt, StreamReader};

    let chunks = stream::iter([
        Ok(b"ab".to_vec()),
        Ok(Vec::new()),
        Ok(b"cd".to_vec()),
        Err(Error::from(ErrorKind::ConnectionReset)),
        Ok(b"ef".to_vec()),
    ]);
    let mut reader = StreamReader::new(chunks);
    assert_eq!(reader.fill_buf().await.unwrap(), b"ab");
    reader.consume(1);
    let (result, read) = reader.read_to_end(Vec::new()).await.into_parts();
    assert_eq!(result.unwrap_err().kind(), ErrorKind::ConnectionReset);
    assert_eq!(read, b"bcd");

    // The error was a stream item: reading on picks up after it.
    reader.consume(0);
    assert_eq!(reader.fill_buf().await.unwrap(), b"ef");
    reader.consume(1);
    let (_, rest) = reader.into_inner();
    assert_eq!(rest.unwrap().as_init(), b"f");
}
