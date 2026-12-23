//! Managed async reads that return runtime pool buffers.

use crate::buf::IoBuf;
use std::io;

/// Asynchronously reads into a runtime-provided buffer.
///
/// Unlike [`crate::io::AsyncRead`], the application does not supply a buffer.
/// The implementation selects one from the runtime pool and returns a lease
/// (`PooledBuf` on Linux).
///
/// # Buffer ownership
///
/// Returned buffers are **leases**. Drop or explicitly release them promptly so
/// the pool can reuse slots. Holding many leases without recycling can exhaust
/// the pool and cause later receives to fail. On Linux,
/// `karmaio::buf::is_buffer_pool_empty` recognizes that error. The input is still
/// there then, so the caller can recycle leases and receive again, or read into a
/// buffer of its own.
///
/// # Platform
///
/// On Linux this maps to io_uring buffer selection (and related multishot APIs).
/// Other platforms may leave the trait unimplemented or unavailable.
#[allow(async_fn_in_trait)]
pub trait AsyncReadManaged {
    /// Filled buffer type returned by managed reads.
    type Buffer: IoBuf;

    /// Read some bytes and return a pool buffer lease.
    ///
    /// - `Ok(None)` is analogous to reading zero bytes / EOF on a stream.
    /// - If `len == 0`, implementations should use the full pool buffer size.
    /// - If `len > 0`, at most `min(len, buffer_size)` bytes are received.
    async fn read_managed(&mut self, len: usize) -> io::Result<Option<Self::Buffer>>;
}

impl<B: ?Sized + AsyncReadManaged> AsyncReadManaged for &mut B {
    type Buffer = B::Buffer;

    #[inline]
    async fn read_managed(&mut self, len: usize) -> io::Result<Option<Self::Buffer>> {
        (**self).read_managed(len).await
    }
}

/// A borrowed handle for managed receives on a socket reader.
///
/// Obtained from [`crate::io::AsyncRead::managed_reader`]. Each receive
/// returns a [`crate::buf::PooledBuf`] lease from the runtime's pool; the
/// handle itself allocates nothing.
#[cfg(all(target_os = "linux", feature = "net"))]
#[cfg_attr(docsrs, doc(cfg(all(target_os = "linux", feature = "net"))))]
#[derive(Debug)]
pub struct ManagedReader<'a> {
    socket: &'a crate::driver::helpers::socket::Socket,
}

#[cfg(all(target_os = "linux", feature = "net"))]
impl<'a> ManagedReader<'a> {
    pub(crate) fn new(socket: &'a crate::driver::helpers::socket::Socket) -> Self {
        Self { socket }
    }
}

#[cfg(all(target_os = "linux", feature = "net"))]
impl AsyncReadManaged for ManagedReader<'_> {
    type Buffer = crate::buf::PooledBuf;

    #[inline]
    async fn read_managed(&mut self, len: usize) -> io::Result<Option<Self::Buffer>> {
        self.socket.recv_managed(len).await
    }
}
