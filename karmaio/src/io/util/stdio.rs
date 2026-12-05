//! Standard input, output and error of the current process.
//!
//! Standard streams can be terminals, pipes, sockets or regular files, and on
//! Windows console handles cannot be attached to a completion port. Rather
//! than special-casing each kind, these handles run the standard library's
//! blocking calls on the runtime's blocking pool. They never change the
//! streams' blocking mode, which is shared with other processes.

use std::io::{self, Read, Write};

use crate::{
    buf::{BufResult, IoBuf, IoBufMut},
    io::{AsyncRead, AsyncWrite},
    runtime::{JoinError, JoinHandle, spawn_blocking},
};

/// Largest number of bytes moved by one blocking call.
const MAX_CHUNK: usize = 64 * 1024;

/// A handle to the standard input of the current process.
///
/// Created by [`stdin`].
///
/// Each read runs on the blocking pool. A read that is dropped before it
/// completes is not lost: the next read on the same handle picks up its
/// bytes. Separate handles keep separate buffers, so concurrent readers on
/// different handles may each receive part of the input.
#[derive(Debug, Default)]
pub struct Stdin {
    pending: Option<JoinHandle<io::Result<Vec<u8>>>>,
    buffered: Vec<u8>,
    position: usize,
}

/// Creates a handle to the standard input of the current process.
///
/// The handle can be created anywhere, but reading from it must happen
/// inside a karmaio runtime.
#[inline]
pub fn stdin() -> Stdin {
    Stdin::default()
}

impl AsyncRead for Stdin {
    async fn read<B: IoBufMut>(&mut self, mut buf: B) -> BufResult<usize, B> {
        let capacity = buf.as_uninit().len();
        if capacity == 0 {
            // Safety: reporting zero bytes initializes nothing.
            unsafe { buf.set_len(0) };
            return BufResult(Ok(0), buf);
        }

        if self.position == self.buffered.len() {
            let pending = self.pending.get_or_insert_with(|| {
                let len = capacity.min(MAX_CHUNK);
                spawn_blocking(move || {
                    let mut bytes = vec![0; len];
                    let read = io::stdin().lock().read(&mut bytes)?;
                    bytes.truncate(read);
                    Ok(bytes)
                })
            });
            // The handle stays in `pending` until it completes, so a dropped
            // read leaves its bytes for the next one.
            let result = flatten(pending.await);
            self.pending = None;
            match result {
                Ok(bytes) => {
                    self.buffered = bytes;
                    self.position = 0;
                }
                Err(error) => return BufResult(Err(error), buf),
            }
        }

        let available = &self.buffered[self.position..];
        let len = available.len().min(capacity);
        // Safety: `len` fits in the buffer's capacity, and the source is a
        // separate allocation owned by this handle.
        unsafe {
            buf.as_uninit()
                .as_mut_ptr()
                .cast::<u8>()
                .copy_from_nonoverlapping(available.as_ptr(), len);
            buf.set_len(len);
        }
        self.position += len;
        BufResult(Ok(len), buf)
    }
}

/// A handle to the standard output of the current process.
///
/// Created by [`stdout`].
///
/// A write copies up to 64 KiB of the buffer, hands the copy to the blocking
/// pool and reports those bytes as written straight away, so the caller's
/// buffer is returned without waiting for the terminal or pipe. The next
/// write, [`flush`](AsyncWrite::flush) or [`shutdown`](AsyncWrite::shutdown)
/// waits for the previous chunk and returns its error, if it failed. Call
/// `flush` before exiting to be sure everything was written. Shutting down
/// only flushes; it never closes the process's stream.
#[derive(Debug)]
pub struct Stdout {
    writer: BlockingWriter,
}

/// Creates a handle to the standard output of the current process.
///
/// Output goes through the standard library's [`std::io::stdout`] and is
/// flushed after every chunk, so it interleaves with `println!` in write
/// order. The handle can be created anywhere, but writing to it must happen
/// inside a karmaio runtime.
#[inline]
pub fn stdout() -> Stdout {
    Stdout {
        writer: BlockingWriter::new(|bytes| {
            let mut out = io::stdout().lock();
            out.write_all(bytes)?;
            out.flush()
        }),
    }
}

/// A handle to the standard error of the current process.
///
/// Created by [`stderr`]. Writes behave as they do on [`Stdout`].
#[derive(Debug)]
pub struct Stderr {
    writer: BlockingWriter,
}

/// Creates a handle to the standard error of the current process.
///
/// Output goes through the standard library's [`std::io::stderr`], so it
/// interleaves with `eprintln!` in write order. The handle can be created
/// anywhere, but writing to it must happen inside a karmaio runtime.
#[inline]
pub fn stderr() -> Stderr {
    Stderr {
        writer: BlockingWriter::new(|bytes| io::stderr().lock().write_all(bytes)),
    }
}

macro_rules! forward_write {
    ($($ty:ty),*) => {
        $(
            impl AsyncWrite for $ty {
                #[inline]
                async fn write<B: IoBuf>(&mut self, buf: B) -> BufResult<usize, B> {
                    self.writer.write(buf).await
                }

                #[inline]
                async fn flush(&mut self) -> io::Result<()> {
                    self.writer.wait().await
                }

                #[inline]
                async fn shutdown(&mut self) -> io::Result<()> {
                    self.writer.wait().await
                }
            }
        )*
    };
}

forward_write!(Stdout, Stderr);

/// Writes chunks on the blocking pool, one at a time and in order.
#[derive(Debug)]
struct BlockingWriter {
    write_all: fn(&[u8]) -> io::Result<()>,
    pending: Option<JoinHandle<io::Result<()>>>,
}

impl BlockingWriter {
    fn new(write_all: fn(&[u8]) -> io::Result<()>) -> Self {
        Self {
            write_all,
            pending: None,
        }
    }

    async fn write<B: IoBuf>(&mut self, buf: B) -> BufResult<usize, B> {
        if let Err(error) = self.wait().await {
            return BufResult(Err(error), buf);
        }

        let bytes = buf.as_init();
        let len = bytes.len().min(MAX_CHUNK);
        if len > 0 {
            let chunk = bytes[..len].to_vec();
            let write_all = self.write_all;
            self.pending = Some(spawn_blocking(move || write_all(&chunk)));
        }
        BufResult(Ok(len), buf)
    }

    /// Waits for the chunk in flight, if any, and returns its result.
    async fn wait(&mut self) -> io::Result<()> {
        let Some(pending) = self.pending.as_mut() else {
            return Ok(());
        };
        // The handle stays in `pending` until it completes, so a dropped wait
        // is resumed by the next one.
        let result = flatten(pending.await);
        self.pending = None;
        result
    }
}

/// Unwraps a blocking task's result, resuming its panic if it had one.
fn flatten<T>(result: Result<io::Result<T>, JoinError>) -> io::Result<T> {
    match result {
        Ok(result) => result,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        Err(error) => Err(io::Error::other(error.to_string())),
    }
}
