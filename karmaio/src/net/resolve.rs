//! Resolving host names to socket addresses without blocking the runtime
//! thread.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
};

use crate::runtime::is_operation_canceled;

#[cfg(not(windows))]
mod blocking;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
use blocking::resolve_host;
#[cfg(windows)]
use windows::resolve_host;

/// A value that names one or more socket addresses.
///
/// This is the asynchronous counterpart of [`std::net::ToSocketAddrs`], and is
/// implemented for the same types:
///
/// - [`SocketAddr`], [`SocketAddrV4`] and [`SocketAddrV6`].
/// - `(IpAddr, u16)`, `(Ipv4Addr, u16)` and `(Ipv6Addr, u16)`.
/// - `(&str, u16)` and `(String, u16)`: a host name or IP address, and a port.
/// - `str` and [`String`]: `"host:port"`.
/// - `[SocketAddr]`, and references to any of the above.
///
/// Addresses, including strings that spell out an IP address, are used as they
/// are. Only host names are looked up; see [`lookup_host`] for how.
///
/// This trait is sealed: it cannot be implemented outside karmaio. To use
/// another resolver, resolve first and pass the resulting [`SocketAddr`]s.
pub trait ToSocketAddrs: sealed::Resolve {}

mod sealed {
    use std::{io, net::SocketAddr};

    // The trait cannot be named outside this module, and karmaio's futures are
    // not required to be `Send`.
    #[allow(async_fn_in_trait)]
    pub trait Resolve {
        async fn resolve(&self) -> io::Result<Addrs>;
    }

    /// The addresses a value resolved to. A single address needs no allocation.
    pub enum Addrs {
        One(std::option::IntoIter<SocketAddr>),
        Many(std::vec::IntoIter<SocketAddr>),
    }

    impl Addrs {
        pub(super) fn one(addr: SocketAddr) -> Self {
            Self::One(Some(addr).into_iter())
        }

        pub(super) fn many(addrs: Vec<SocketAddr>) -> Self {
            Self::Many(addrs.into_iter())
        }
    }

    impl Iterator for Addrs {
        type Item = SocketAddr;

        #[inline]
        fn next(&mut self) -> Option<SocketAddr> {
            match self {
                Self::One(addrs) => addrs.next(),
                Self::Many(addrs) => addrs.next(),
            }
        }

        #[inline]
        fn size_hint(&self) -> (usize, Option<usize>) {
            match self {
                Self::One(addrs) => addrs.size_hint(),
                Self::Many(addrs) => addrs.size_hint(),
            }
        }
    }
}

use sealed::{Addrs, Resolve};

/// Resolve `host` to its socket addresses, in the order the system prefers
/// them.
///
/// Host names are looked up with the system resolver, so the hosts file and the
/// system's DNS configuration apply. On Windows the lookup is asynchronous
/// (`GetAddrInfoExW`). Elsewhere it runs on the runtime's blocking pool, which
/// it shares with other blocking work.
///
/// # Cancellation
///
/// A lookup is not a driver operation, so
/// [`with_cancellation`](crate::runtime::FutureExt::with_cancellation) alone
/// does not interrupt it. Use a [timeout](crate::time::timeout), or
/// [`fail_fast`](crate::runtime::WithCancellation::fail_fast), to stop waiting.
/// Dropping the future cancels the query on Windows. Elsewhere the system call
/// cannot be interrupted: it finishes on its pool thread, and dropping the
/// runtime waits for it.
///
/// # Errors
///
/// Returns an error if a `"host:port"` string is malformed or the system cannot
/// resolve the host name.
///
/// # Panics
///
/// On platforms other than Windows, looking up a host name panics outside a
/// karmaio runtime.
///
/// ```no_run
/// # async fn example() -> std::io::Result<()> {
/// for addr in karmaio::net::lookup_host("example.com:443").await? {
///     println!("{addr}");
/// }
/// # Ok(())
/// # }
/// ```
pub async fn lookup_host<A: ToSocketAddrs>(host: A) -> io::Result<impl Iterator<Item = SocketAddr> + use<A>> {
    host.resolve().await
}

/// Run `attempt` on each address `addr` resolves to, returning the first
/// success, or else the last error.
///
/// A canceled attempt ends the search: the caller asked to stop.
pub(crate) async fn each_addr<A: ToSocketAddrs, T>(
    addr: A,
    mut attempt: impl AsyncFnMut(SocketAddr) -> io::Result<T>,
) -> io::Result<T> {
    let mut last_error = None;

    for addr in addr.resolve().await? {
        match attempt(addr).await {
            Ok(value) => return Ok(value),
            Err(error) if is_operation_canceled(&error) => return Err(error),
            Err(error) => last_error = Some(error),
        }
    }

    Err(last_error.unwrap_or_else(|| invalid_input("could not resolve to any address")))
}

fn invalid_input(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

macro_rules! impl_for_addr {
    ($($ty:ty),* $(,)?) => {
        $(
            impl ToSocketAddrs for $ty {}

            impl Resolve for $ty {
                #[inline]
                async fn resolve(&self) -> io::Result<Addrs> {
                    Ok(Addrs::one(SocketAddr::from(*self)))
                }
            }
        )*
    };
}

impl_for_addr!(
    SocketAddr,
    SocketAddrV4,
    SocketAddrV6,
    (IpAddr, u16),
    (Ipv4Addr, u16),
    (Ipv6Addr, u16),
);

impl ToSocketAddrs for (&str, u16) {}

impl Resolve for (&str, u16) {
    async fn resolve(&self) -> io::Result<Addrs> {
        let (host, port) = *self;
        match host.parse::<IpAddr>() {
            Ok(ip) => Ok(Addrs::one(SocketAddr::new(ip, port))),
            Err(_) => resolve_host(host, port).await.map(Addrs::many),
        }
    }
}

impl ToSocketAddrs for (String, u16) {}

impl Resolve for (String, u16) {
    #[inline]
    async fn resolve(&self) -> io::Result<Addrs> {
        (self.0.as_str(), self.1).resolve().await
    }
}

impl ToSocketAddrs for str {}

impl Resolve for str {
    async fn resolve(&self) -> io::Result<Addrs> {
        if let Ok(addr) = self.parse::<SocketAddr>() {
            return Ok(Addrs::one(addr));
        }

        let (host, port) = self
            .rsplit_once(':')
            .ok_or_else(|| invalid_input("invalid socket address"))?;
        let port = port.parse().map_err(|_| invalid_input("invalid port value"))?;
        (host, port).resolve().await
    }
}

impl ToSocketAddrs for String {}

impl Resolve for String {
    #[inline]
    async fn resolve(&self) -> io::Result<Addrs> {
        self.as_str().resolve().await
    }
}

impl ToSocketAddrs for [SocketAddr] {}

impl Resolve for [SocketAddr] {
    #[inline]
    async fn resolve(&self) -> io::Result<Addrs> {
        Ok(Addrs::many(self.to_vec()))
    }
}

impl<T: ToSocketAddrs + ?Sized> ToSocketAddrs for &T {}

impl<T: Resolve + ?Sized> Resolve for &T {
    #[inline]
    async fn resolve(&self) -> io::Result<Addrs> {
        (**self).resolve().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        pin::pin,
        task::{Context, Poll, Waker},
    };

    // Addresses must resolve on the first poll, with no runtime behind them.
    fn resolve_now(addr: impl ToSocketAddrs) -> io::Result<Vec<SocketAddr>> {
        let mut context = Context::from_waker(Waker::noop());
        match pin!(lookup_host(addr)).poll(&mut context) {
            Poll::Ready(result) => result.map(Iterator::collect),
            Poll::Pending => panic!("an address needed a lookup"),
        }
    }

    #[test]
    fn addresses_resolve_without_a_lookup() {
        let v4 = SocketAddr::from((Ipv4Addr::LOCALHOST, 80));
        let v6 = SocketAddr::from((Ipv6Addr::LOCALHOST, 80));

        assert_eq!(resolve_now(v4).unwrap(), [v4]);
        assert_eq!(resolve_now("127.0.0.1:80").unwrap(), [v4]);
        assert_eq!(resolve_now(String::from("[::1]:80")).unwrap(), [v6]);
        assert_eq!(resolve_now(("::1", 80)).unwrap(), [v6]);
        assert_eq!(resolve_now(&[v4, v6][..]).unwrap(), [v4, v6]);
    }

    #[test]
    fn malformed_strings_are_invalid_input() {
        for addr in ["localhost", "localhost:http", "localhost:65536"] {
            let error = resolve_now(addr).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{addr}");
        }
    }
}
