#![cfg(all(feature = "macros", feature = "net"))]

//! Setting options through `socket2::SockRef`, which borrows any socket that
//! implements `AsFd` (Unix) or `AsSocket` (Windows).

use std::io;

use karmaio::net::{
    tcp::{TcpListener, TcpSocket, TcpStream},
    udp::UdpSocket,
};
use socket2::SockRef;

#[karmaio::test]
async fn sock_ref_sets_options_on_tcp_sockets() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    assert_eq!(SockRef::from(&listener).local_addr()?.as_socket(), Some(addr));

    let stream = TcpStream::connect(addr).await?;
    assert!(!SockRef::from(&stream).keepalive()?);
    SockRef::from(&stream).set_keepalive(true)?;
    assert!(SockRef::from(&stream).keepalive()?);

    let socket = TcpSocket::new_v4()?;
    SockRef::from(&socket).set_keepalive(true)?;
    assert!(SockRef::from(&socket).keepalive()?);

    // Borrowing the socket must not close it.
    assert_eq!(stream.peer_addr()?, addr);
    Ok(())
}

#[karmaio::test]
async fn sock_ref_sets_options_on_udp_sockets() -> io::Result<()> {
    let socket = UdpSocket::bind("127.0.0.1:0").await?;
    SockRef::from(&socket).set_broadcast(true)?;
    assert!(SockRef::from(&socket).broadcast()?);
    Ok(())
}

#[cfg(unix)]
#[karmaio::test]
async fn sock_ref_reads_options_of_unix_sockets() -> io::Result<()> {
    use karmaio::net::unix::{UnixListener, UnixSocket, UnixStream};
    use socket2::{Domain, Type};

    let path = std::env::temp_dir().join(format!("karmaio-sock-ref-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);

    let listener = UnixListener::bind(&path)?;
    let stream = UnixStream::connect(&path).await?;
    let socket = UnixSocket::new()?;
    std::fs::remove_file(&path)?;

    for socket in [SockRef::from(&listener), SockRef::from(&stream), SockRef::from(&socket)] {
        assert_eq!(socket.local_addr()?.domain(), Domain::UNIX);
        assert_eq!(socket.r#type()?, Type::STREAM);
    }
    Ok(())
}
