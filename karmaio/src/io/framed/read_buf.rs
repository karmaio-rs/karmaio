//! Completion reads into a framed reader's owned buffer.

use std::{io, mem};

use bytes::BytesMut;

use crate::{buf::IoBufExt, io::AsyncRead};

/// Default size of one read, and of the buffer a reader starts with.
pub(super) const DEFAULT_CAPACITY: usize = 8 * 1024;

/// Default ceiling on unread bytes a reader retains. Large enough for a
/// default `LengthDelimitedCodec` frame (8 MiB) plus read-ahead.
pub(super) const DEFAULT_MAX_BUFFER: usize = 16 * 1024 * 1024;

/// Bounds for one reader's buffer.
#[derive(Clone, Copy, Debug)]
pub(super) struct ReadLimits {
    /// Preferred size of one read.
    pub(super) capacity: usize,
    /// Hard ceiling on retained, undecoded bytes.
    pub(super) max_buffer: usize,
}

impl Default for ReadLimits {
    fn default() -> Self {
        Self {
            capacity: DEFAULT_CAPACITY,
            max_buffer: DEFAULT_MAX_BUFFER,
        }
    }
}

/// Appends one completion read to `buf` and returns the bytes read, 0 at end
/// of stream.
///
/// The buffer moves into the operation and comes back with its result, so a
/// read in flight never shares memory with the decoder. A read fills the
/// larger of `capacity` and the spare room a decoder reserved, without
/// exceeding `max_buffer`.
///
/// An empty buffer waits through the reader's managed receives when it has
/// them (Linux), so an idle connection holds no read buffer. Small managed
/// receives are copied so the pool slot returns immediately.
pub(super) async fn fill<R: AsyncRead>(
    reader: &mut R,
    mut buf: BytesMut,
    limits: ReadLimits,
) -> (io::Result<usize>, BytesMut) {
    let available = limits.max_buffer.saturating_sub(buf.len());
    if available == 0 {
        return (
            Err(io::Error::new(io::ErrorKind::InvalidData, "read buffer limit reached")),
            buf,
        );
    }

    if buf.is_empty() {
        // Drop an oversized allocation left by one large frame, so it is not
        // pinned for the life of the connection.
        if buf.capacity() > limits.capacity.saturating_mul(4) {
            buf = BytesMut::new();
        }

        #[cfg(all(target_os = "linux", feature = "net"))]
        if let Some(mut managed) = reader.managed_reader() {
            use crate::io::AsyncReadManaged;

            let target = limits.capacity.min(available);
            return match managed.read_managed(target).await {
                Ok(None) => (Ok(0), buf),
                Ok(Some(lease)) if lease.is_empty() || lease.len() > target => (
                    Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "managed receive returned a lease outside its requested range",
                    )),
                    buf,
                ),
                Ok(Some(lease)) => {
                    let count = lease.len();
                    let filled = if count <= limits.capacity / 4 {
                        BytesMut::from(&lease[..])
                    } else {
                        lease.into_bytes_mut()
                    };
                    (Ok(count), filled)
                }
                Err(error) => (Err(error), buf),
            };
        }
    }

    let start = buf.len();
    let spare = buf.capacity() - start;
    let target = available.min(limits.capacity.max(spare));
    buf.reserve(target);
    let (result, slice) = reader
        .read(mem::take(&mut buf).slice(start..start + target))
        .await
        .into_parts();
    buf = slice.into_inner();
    let result = match result {
        Ok(count) if count > target || buf.len() != start + count => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "reader reported an inconsistent initialized length",
        )),
        other => other,
    };
    (result, buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run<F: std::future::Future>(future: F) -> F::Output {
        crate::Runtime::new().unwrap().block_on(future)
    }

    #[test]
    fn reads_honor_reserved_room_and_the_ceiling() {
        run(async {
            let mut reader: &[u8] = &[7; 64];
            let limits = ReadLimits {
                capacity: 4,
                max_buffer: 24,
            };
            let mut buf = BytesMut::new();
            buf.reserve(16);
            let (result, mut buf) = fill(&mut reader, buf, limits).await;
            assert!(result.unwrap() >= 16, "a reservation enlarges the read");
            loop {
                let (result, returned) = fill(&mut reader, buf, limits).await;
                buf = returned;
                match result {
                    Ok(count) => assert!(count <= 4 || buf.len() <= 24),
                    Err(error) => {
                        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
                        break;
                    }
                }
            }
            assert_eq!(buf.len(), 24, "reads stop at the ceiling and keep the retained bytes");
        });
    }

    #[test]
    fn end_of_stream_reads_zero() {
        run(async {
            let mut reader: &[u8] = b"";
            let (result, buf) = fill(&mut reader, BytesMut::new(), ReadLimits::default()).await;
            assert_eq!(result.unwrap(), 0);
            assert!(buf.is_empty());
        });
    }
}
