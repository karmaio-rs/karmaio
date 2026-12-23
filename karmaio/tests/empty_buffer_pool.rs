//! What receives report when the runtime's buffer pool is empty (Linux only).
//!
//! Every test runs with a pool of one buffer that cannot grow, and holds its
//! lease. Requires Linux 6.12+. The suite does not probe the kernel version.

#![cfg(all(target_os = "linux", feature = "net", feature = "macros"))]

use std::{
    io::{self, Write},
    net::SocketAddr,
};

use karmaio::buf::{PooledBuf, is_buffer_pool_empty};
use karmaio::io::{AsyncRead, AsyncReadManaged};
use karmaio::net::{
    tcp::{TcpListener, TcpStream},
    udp::UdpSocket,
    unix::UnixStream,
};
use karmaio::stream::Stream;

const ANY_PORT: &str = "127.0.0.1:0";

async fn tcp_pair() -> (TcpStream, std::net::TcpStream) {
    let listener = TcpListener::bind(ANY_PORT.parse::<SocketAddr>().unwrap())
        .await
        .unwrap();
    let peer = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    (listener.accept().await.unwrap().0, peer)
}

/// A socket that is connected to its peer.
async fn udp_pair() -> (UdpSocket, std::net::UdpSocket) {
    let peer = std::net::UdpSocket::bind(ANY_PORT).unwrap();
    let socket = UdpSocket::bind(ANY_PORT.parse::<SocketAddr>().unwrap()).await.unwrap();
    socket.connect(peer.local_addr().unwrap()).await.unwrap();
    peer.connect(socket.local_addr().unwrap()).unwrap();
    (socket, peer)
}

/// Takes the only buffer of the pool.
async fn hold_the_buffer() -> PooledBuf {
    let (stream, mut peer) = tcp_pair().await;
    peer.write_all(b"held").unwrap();
    stream.recv_managed(0).await.unwrap().unwrap()
}

fn assert_pool_empty<T>(result: io::Result<T>) {
    let error = result.err().expect("no buffer is free");
    assert!(is_buffer_pool_empty(&error), "{error:?}");
    assert_eq!(error.kind(), io::ErrorKind::ResourceBusy);
}

#[karmaio::test(buffer_pool_size = 1)]
async fn a_stream_receive_names_the_empty_pool_and_leaves_the_input() {
    let lease = hold_the_buffer().await;
    let (mut stream, mut peer) = tcp_pair().await;
    peer.write_all(b"input").unwrap();
    assert_pool_empty(stream.recv_managed(0).await);
    assert_pool_empty(stream.managed_reader().unwrap().read_managed(0).await);

    // The caller can bring its own buffer,
    let (result, own) = stream.read(Vec::with_capacity(2)).await.into_parts();
    assert_eq!((result.unwrap(), &own[..]), (2, &b"in"[..]));
    // or recycle the lease and receive again.
    assert_eq!(lease[..], *b"held");
    drop(lease);
    assert_eq!(stream.recv_managed(0).await.unwrap().unwrap()[..], *b"put");
}

#[karmaio::test(buffer_pool_size = 1)]
async fn a_unix_stream_receive_names_the_empty_pool() {
    let lease = hold_the_buffer().await;
    let (stream, mut peer) = std::os::unix::net::UnixStream::pair().unwrap();
    let stream = UnixStream::from_std(stream).unwrap();
    peer.write_all(b"input").unwrap();
    assert_pool_empty(stream.recv_managed(0).await);
    drop(lease);
    assert_eq!(stream.recv_managed(0).await.unwrap().unwrap()[..], *b"input");
}

#[karmaio::test(buffer_pool_size = 1)]
async fn a_multishot_stream_receive_ends_when_the_pool_is_empty() {
    let lease = hold_the_buffer().await;
    let (stream, mut peer) = tcp_pair().await;
    peer.write_all(b"input").unwrap();
    let mut receives = stream.recv_multi().unwrap();
    assert_pool_empty(receives.next().await.unwrap());
    assert!(receives.next().await.is_none());

    drop(lease);
    let mut receives = stream.recv_multi().unwrap();
    assert_eq!(receives.next().await.unwrap().unwrap()[..], *b"input");
}

#[karmaio::test(buffer_pool_size = 1)]
async fn datagram_receives_name_the_empty_pool_and_keep_the_datagram() {
    let lease = hold_the_buffer().await;
    let (socket, peer) = udp_pair().await;
    peer.send(b"datagram").unwrap();
    assert_pool_empty(socket.recv_managed(0).await);
    assert_pool_empty(socket.recv_from_managed(0).await);

    drop(lease);
    let datagram = socket.recv_from_managed(0).await.unwrap();
    assert_eq!(datagram.buffer[..], *b"datagram");
    assert_eq!(datagram.peer, Some(peer.local_addr().unwrap()));
}

#[karmaio::test(buffer_pool_size = 1)]
async fn multishot_datagram_receives_end_when_the_pool_is_empty() {
    let lease = hold_the_buffer().await;
    let (socket, peer) = udp_pair().await;
    peer.send(b"datagram").unwrap();
    {
        let mut receives = socket.recv_multi().unwrap();
        assert_pool_empty(receives.next().await.unwrap());
        assert!(receives.next().await.is_none());
        let mut receives = socket.recv_from_multi().unwrap();
        assert_pool_empty(receives.next().await.unwrap());
        assert!(receives.next().await.is_none());
    }

    drop(lease);
    let mut receives = socket.recv_from_multi().unwrap();
    assert_eq!(receives.next().await.unwrap().unwrap().buffer[..], *b"datagram");
}

#[test]
fn other_errors_are_not_mistaken_for_an_empty_pool() {
    // `ENOBUFS` from other operations is not about the pool, and `ResourceBusy`
    // has other causes.
    assert!(!is_buffer_pool_empty(&io::Error::from_raw_os_error(libc::ENOBUFS)));
    assert!(!is_buffer_pool_empty(&io::ErrorKind::ResourceBusy.into()));
}
