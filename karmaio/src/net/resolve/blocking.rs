//! Host name lookup with the blocking system resolver, run on the blocking
//! pool.

use std::{
    io,
    net::{SocketAddr, ToSocketAddrs},
};

pub(super) async fn resolve_host(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    let host = host.to_owned();
    let lookup = move || (host.as_str(), port).to_socket_addrs().map(Iterator::collect);

    match crate::runtime::spawn_blocking(lookup).await {
        Ok(result) => result,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(error) => Err(io::Error::other(error.to_string())),
    }
}
