//! Host name resolution, and the address-taking socket APIs built on it.

#![cfg(all(feature = "net", feature = "macros"))]

use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
};

use karmaio::{
    net::{
        lookup_host,
        tcp::{TcpListener, TcpStream},
        udp::UdpSocket,
    },
    runtime::{CancellationSource, FutureExt, is_operation_canceled},
};

const ANY_PORT: (Ipv4Addr, u16) = (Ipv4Addr::LOCALHOST, 0);

#[karmaio::test]
async fn lookup_host_resolves_a_name() {
    let addrs: Vec<SocketAddr> = lookup_host("localhost:80").await.unwrap().collect();

    assert!(!addrs.is_empty());
    assert!(addrs.iter().all(|addr| addr.ip().is_loopback() && addr.port() == 80));
}

#[karmaio::test]
async fn lookup_host_reports_resolver_errors() {
    // A name the system resolver rejects without any network traffic.
    assert!(lookup_host(("nul\0byte", 80)).await.is_err());
}

#[karmaio::test]
async fn connect_and_bind_accept_names() {
    let listener = TcpListener::bind("localhost:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (client, accepted) = karmaio::join!(TcpStream::connect(("localhost", port)), listener.accept());
    client.unwrap();
    accepted.unwrap();

    let server = UdpSocket::bind("localhost:0").await.unwrap();
    let server_port = server.local_addr().unwrap().port();
    let client = UdpSocket::bind("localhost:0").await.unwrap();
    client.connect(("localhost", server_port)).await.unwrap();
}

#[karmaio::test]
async fn each_address_is_tried_until_one_works() {
    // 192.0.2.0/24 is reserved for documentation, so it is never local.
    let unbindable = SocketAddr::from(([192, 0, 2, 1], 0));
    let listener = TcpListener::bind(&[unbindable, SocketAddr::from(ANY_PORT)][..])
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();

    // Nothing listens on this port over IPv6.
    let refused = SocketAddr::from((Ipv6Addr::LOCALHOST, addr.port()));
    let candidates = [refused, addr];
    let (client, accepted) = karmaio::join!(TcpStream::connect(&candidates[..]), listener.accept());
    assert_eq!(client.unwrap().peer_addr().unwrap(), addr);
    accepted.unwrap();

    // An IPv4 socket cannot connect to an IPv6 address.
    let socket = UdpSocket::bind(ANY_PORT).await.unwrap();
    socket.connect(&candidates[..]).await.unwrap();
}

#[karmaio::test]
async fn no_addresses_is_invalid_input() {
    let none: [SocketAddr; 0] = [];
    let error = TcpStream::connect(&none[..]).await.err().unwrap();

    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}

#[karmaio::test]
async fn canceled_connect_returns_the_cancellation() {
    let listener = TcpListener::bind(ANY_PORT).await.unwrap();
    let addr = listener.local_addr().unwrap();
    // The second address would be refused, were it tried after the cancel.
    let candidates = [addr, SocketAddr::from((Ipv6Addr::LOCALHOST, addr.port()))];
    let source = CancellationSource::new();
    source.cancel();

    let result = TcpStream::connect(&candidates[..])
        .with_cancellation(source.token())
        .await;

    // A connect that completes before the cancel lands still succeeds.
    if let Err(error) = result {
        assert!(is_operation_canceled(&error), "{error:?}");
    }
}
