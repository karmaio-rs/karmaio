use std::time::Duration;

/// When the OS probes an idle TCP connection to find out whether the peer is still there.
///
/// A connection whose peer has vanished without closing it, for example because it lost power or a firewall forgot
/// the connection, otherwise stays open. Once the probes go unanswered, operations on it fail, usually with
/// [`TimedOut`](std::io::ErrorKind::TimedOut).
///
/// Anything left unset uses the OS default, which is often two hours before the first probe.
///
/// # Examples
///
/// ```no_run
/// use karmaio::net::tcp::{TcpKeepalive, TcpStream};
/// use std::time::Duration;
///
/// # async fn example() -> std::io::Result<()> {
/// let stream = TcpStream::connect("example.com:80").await?;
/// let keepalive = TcpKeepalive::new()
///     .with_time(Duration::from_secs(15))
///     .with_interval(Duration::from_secs(15))
///     .with_retries(3);
/// stream.set_tcp_keepalive(&keepalive)?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug)]
pub struct TcpKeepalive {
    inner: socket2::TcpKeepalive,
}

impl TcpKeepalive {
    /// Creates a configuration that uses the OS defaults.
    pub const fn new() -> Self {
        Self {
            inner: socket2::TcpKeepalive::new(),
        }
    }

    /// Sets how long the connection must be idle before the first probe.
    ///
    /// Most systems count in whole seconds. This has no effect on OpenBSD.
    pub const fn with_time(self, time: Duration) -> Self {
        Self {
            inner: self.inner.with_time(time),
        }
    }

    /// Sets the time between probes that are not answered.
    ///
    /// Most systems count in whole seconds. This has no effect on OpenBSD.
    pub const fn with_interval(self, interval: Duration) -> Self {
        #[cfg(target_os = "openbsd")]
        let inner = {
            let _ = interval;
            self.inner
        };
        #[cfg(not(target_os = "openbsd"))]
        let inner = self.inner.with_interval(interval);
        Self { inner }
    }

    /// Sets how many probes may go unanswered before the connection fails.
    ///
    /// Windows supports this since Windows 10 version 1703. This has no effect on OpenBSD.
    pub const fn with_retries(self, retries: u32) -> Self {
        #[cfg(target_os = "openbsd")]
        let inner = {
            let _ = retries;
            self.inner
        };
        #[cfg(not(target_os = "openbsd"))]
        let inner = self.inner.with_retries(retries);
        Self { inner }
    }

    pub(super) fn apply(&self, socket: &socket2::Socket) -> std::io::Result<()> {
        socket.set_tcp_keepalive(&self.inner)
    }
}

impl Default for TcpKeepalive {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::tcp::{TcpListener, TcpSocket, TcpStream};

    #[test]
    fn keepalive_enables_probes_with_the_given_timing() {
        crate::Runtime::new().unwrap().block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let stream = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
            let socket = TcpSocket::new_v4().unwrap();
            assert!(!stream.inner.handle.keepalive().unwrap());

            let keepalive = TcpKeepalive::new()
                .with_time(Duration::from_secs(15))
                .with_interval(Duration::from_secs(7))
                .with_retries(3);
            stream.set_tcp_keepalive(&keepalive).unwrap();
            socket.set_tcp_keepalive(&keepalive).unwrap();

            for handle in [&stream.inner.handle, &socket.inner.handle] {
                assert!(handle.keepalive().unwrap());
                #[cfg(not(any(windows, target_os = "openbsd")))]
                {
                    assert_eq!(handle.tcp_keepalive_time().unwrap(), Duration::from_secs(15));
                    assert_eq!(handle.tcp_keepalive_interval().unwrap(), Duration::from_secs(7));
                    assert_eq!(handle.tcp_keepalive_retries().unwrap(), 3);
                }
            }
        });
    }
}
