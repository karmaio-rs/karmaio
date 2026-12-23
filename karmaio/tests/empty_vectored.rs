//! Vectored socket writes without any bytes behave the same on every platform.

#![cfg(all(feature = "net", feature = "macros"))]

use std::time::Duration;

use karmaio::io::AsyncWrite;
use karmaio::net::{tcp::TcpStream, udp::UdpSocket};

#[karmaio::test]
async fn a_stream_write_of_empty_segments_writes_nothing() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut stream = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    for segments in [vec![Vec::new(), Vec::new()], Vec::<Vec<u8>>::new()] {
        assert_eq!(stream.write_vectored(segments).await.0.unwrap(), 0);
    }
}

#[karmaio::test]
async fn an_empty_vectored_datagram_is_sent() {
    let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = Some(peer.local_addr().unwrap());

    let sent = socket.sendmsg(vec![Vec::<u8>::new()], address, None::<Vec<u8>>).await;
    assert_eq!(sent.0.unwrap().0, 0);
    assert_eq!(peer.recv(&mut [0; 8]).unwrap(), 0);
}
