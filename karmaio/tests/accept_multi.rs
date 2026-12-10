//! Incoming-connection stream tests (Linux only; multishot accept under the hood).
//!
//! Requires Linux 6.12+. The suite does not probe the kernel version.

#![cfg(all(target_os = "linux", feature = "net", feature = "macros"))]

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use karmaio::io::{AsyncReadExt, AsyncWriteExt};
use karmaio::net::tcp::{TcpListener, TcpStream};
use karmaio::net::unix::UnixListener;
use karmaio::runtime::{CancellationSource, is_operation_canceled, spawn_local};
use karmaio::stream::{Stream, StreamExt};

#[karmaio::test]
async fn tcp_incoming_accepts_multiple_clients() {
    let listener = TcpListener::bind("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    let clients = thread::spawn(move || {
        let mut streams = Vec::new();
        for i in 0..4u8 {
            let mut stream = std::net::TcpStream::connect(addr).expect("connect");
            stream.write_all(&[i]).expect("write");
            streams.push(stream);
        }
        streams
    });

    let mut incoming = listener.incoming().expect("incoming");
    let mut got = Vec::new();
    for _ in 0..4 {
        let (mut stream, peer) = incoming.next().await.expect("item").expect("accept ok");
        assert_eq!(peer.ip().to_string(), "127.0.0.1");
        let (res, buf) = stream.read_exact(vec![0u8; 1]).await.into_parts();
        res.expect("read");
        got.push(buf[0]);
        stream.write_all(b"ok".to_vec()).await.0.expect("write");
    }

    got.sort_unstable();
    assert_eq!(got, vec![0, 1, 2, 3]);

    let mut client_streams = clients.join().expect("client thread");
    for stream in &mut client_streams {
        let mut buf = [0u8; 2];
        stream.read_exact(&mut buf).expect("client read");
        assert_eq!(&buf, b"ok");
    }
}

#[karmaio::test]
async fn unix_incoming_accepts_multiple_clients() {
    let dir = std::env::temp_dir();
    let path: PathBuf = dir.join(format!("karmaio-incoming-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);

    let listener = UnixListener::bind(&path).expect("bind unix");
    let client_path = path.clone();

    let clients = thread::spawn(move || {
        let mut streams = Vec::new();
        for i in 0..3u8 {
            let mut stream = StdUnixStream::connect(&client_path).expect("connect unix");
            stream.write_all(&[i]).expect("write");
            streams.push(stream);
        }
        streams
    });

    let mut incoming = listener.incoming().expect("incoming");
    let mut got = Vec::new();
    for _ in 0..3 {
        let mut stream = incoming.next().await.expect("item").expect("accept ok");
        let (res, buf) = stream.read_exact(vec![0u8; 1]).await.into_parts();
        res.expect("read");
        got.push(buf[0]);
    }

    got.sort_unstable();
    assert_eq!(got, vec![0, 1, 2]);
    let _ = clients.join().expect("client thread");
    let _ = std::fs::remove_file(&path);
}

#[karmaio::test]
async fn tcp_incoming_drop_cancels_and_oneshot_still_works() {
    let listener = TcpListener::bind("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    {
        let mut incoming = listener.incoming().expect("incoming");
        let connector = thread::spawn(move || std::net::TcpStream::connect(addr).expect("connect"));

        let (stream, _) = incoming.next().await.expect("item").expect("accept ok");
        drop(stream);
        drop(incoming);
        let _ = connector.join().expect("connector");
    }

    // After cancelling the incoming stream, oneshot accept should still work.
    let connector = thread::spawn(move || {
        let mut stream = std::net::TcpStream::connect(addr).expect("connect after cancel");
        stream.write_all(b"x").expect("write");
        stream
    });

    let (mut stream, _) = listener.accept().await.expect("oneshot accept");
    let (res, buf) = stream.read_exact(vec![0u8; 1]).await.into_parts();
    res.expect("read");
    assert_eq!(buf[0], b'x');
    let _ = connector.join().expect("connector");
}

#[karmaio::test]
async fn tcp_incoming_cancelled_before_first_poll_does_not_submit() {
    let listener = TcpListener::bind("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .await
        .unwrap();
    let source = CancellationSource::new();
    source.cancel();

    let mut incoming = listener.incoming().expect("incoming").with_cancellation(source.token());
    let error = match incoming.next().await.expect("cancellation item") {
        Ok(_) => panic!("cancelled stream submitted an accept"),
        Err(error) => error,
    };
    assert!(is_operation_canceled(&error), "{error:?}");
    assert!(incoming.next().await.is_none());
}

#[karmaio::test]
async fn tcp_incoming_pending_next_observes_token_cancellation() {
    let listener = TcpListener::bind("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .await
        .unwrap();
    let source = CancellationSource::new();
    let token = source.token();
    let mut incoming = listener.incoming().expect("incoming").with_cancellation(token);
    spawn_local(async move {
        karmaio::time::sleep(Duration::from_millis(20)).await;
        source.cancel();
    });

    let error = match incoming.next().await.expect("cancellation item") {
        Ok(_) => panic!("pending stream accepted without a client"),
        Err(error) => error,
    };
    assert!(is_operation_canceled(&error), "{error:?}");
    assert!(incoming.next().await.is_none());
}

#[karmaio::test]
async fn tcp_incoming_with_spawned_handlers() {
    let listener = TcpListener::bind("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    let server = spawn_local(async move {
        let mut incoming = listener.incoming().expect("incoming");
        for expected in 0..2u8 {
            let (mut stream, _) = incoming.next().await.expect("item").expect("accept");
            let (res, buf) = stream.read_exact(vec![0u8; 1]).await.into_parts();
            res.expect("read");
            assert_eq!(buf[0], expected);
            stream.write_all(vec![expected + 10]).await.0.expect("echo");
        }
    });

    for i in 0..2u8 {
        let mut client = TcpStream::connect(addr).await.expect("connect");
        client.write_all(vec![i]).await.0.expect("write");
        let (res, buf) = client.read_exact(vec![0u8; 1]).await.into_parts();
        res.expect("read");
        assert_eq!(buf[0], i + 10);
    }

    server.await.expect("server task");
}

#[karmaio::test(multishot_accept_capacity = 1)]
async fn tcp_incoming_capacity_closes_overflow_and_ends_stream() {
    let listener = TcpListener::bind("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    let mut incoming = listener.incoming().expect("incoming");

    let clients = thread::spawn(move || {
        (0..4)
            .filter_map(|_| std::net::TcpStream::connect(addr).ok())
            .collect::<Vec<_>>()
    });

    // Drive the ring without consuming accepts so the pending limit is hit.
    karmaio::time::sleep(Duration::from_millis(50)).await;

    let (accepted, _) = incoming.next().await.expect("queued accept").expect("accept ok");
    drop(accepted);
    let error = match incoming.next().await.expect("capacity item") {
        Ok(_) => panic!("capacity must terminate the request"),
        Err(error) => error,
    };
    assert_eq!(error.kind(), std::io::ErrorKind::ResourceBusy);
    assert!(incoming.next().await.is_none());

    drop(clients.join().expect("client thread"));
}
