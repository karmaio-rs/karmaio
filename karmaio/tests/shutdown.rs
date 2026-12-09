//! `AsyncWrite::shutdown` after the peer has reset or closed the connection.
//!
//! A peer that closes its socket with unread data makes its kernel send a RST.
//! A later `shutdown(2)` on this side then fails with `ENOTCONN` on Linux and
//! macOS. `AsyncWrite::shutdown` reports that as success, as tokio does.

#![cfg(all(feature = "macros", feature = "net"))]

use std::{io::ErrorKind, net::Shutdown, net::SocketAddr};

use karmaio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use karmaio::net::tcp::{TcpListener, TcpStream};
use karmaio::runtime::spawn_local;

/// Connects to a peer that reads one byte, then closes with the rest unread so
/// its kernel resets the connection. Returns once this side has seen the reset.
async fn reset_by_peer() -> TcpStream {
    let listener = TcpListener::bind("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    let server = spawn_local(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        // Read part of the request so the rest is known to be queued, unread.
        let (res, _) = socket.read(vec![0u8; 1]).await.into_parts();
        assert_eq!(res.unwrap(), 1);
        drop(socket);
    });

    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(b"unread data".to_vec()).await.unwrap();
    server.await.unwrap();

    // Wait for the RST. Reading consumes the pending socket error.
    let (res, _) = stream.read(vec![0u8; 16]).await.into_parts();
    match res {
        Err(err) => assert_eq!(err.kind(), ErrorKind::ConnectionReset, "{err:?}"),
        Ok(n) => assert_eq!(n, 0),
    }
    stream
}

#[karmaio::test]
async fn tcp_shutdown_after_peer_reset_is_ok() {
    let mut stream = reset_by_peer().await;

    // The raw shutdown(2) really fails here, so the test exercises the mapping.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    assert_eq!(
        stream.shutdown(Shutdown::Write).unwrap_err().kind(),
        ErrorKind::NotConnected
    );

    AsyncWrite::shutdown(&mut stream).await.unwrap();
    AsyncWrite::shutdown(&mut &stream).await.unwrap();
}

#[karmaio::test]
async fn tcp_owned_write_half_shutdown_after_peer_reset_is_ok() {
    let stream = reset_by_peer().await;
    let (_read, mut write) = stream.into_split();
    write.shutdown().await.unwrap();
}

#[cfg(unix)]
#[karmaio::test]
async fn unix_shutdown_after_peer_close_is_ok() {
    use karmaio::net::unix::UnixStream;

    let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
    let mut ours = UnixStream::from_std(ours).unwrap();
    ours.write_all(b"unread data".to_vec()).await.unwrap();
    drop(theirs);

    let (res, _) = ours.read(vec![0u8; 16]).await.into_parts();
    match res {
        Err(err) => assert_eq!(err.kind(), ErrorKind::ConnectionReset, "{err:?}"),
        Ok(n) => assert_eq!(n, 0),
    }

    AsyncWrite::shutdown(&mut ours).await.unwrap();
    let (_read, mut write) = ours.into_split();
    write.shutdown().await.unwrap();
}
