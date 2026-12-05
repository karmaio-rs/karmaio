# Changelog

All notable changes to this project will be documented in this file.

The project follows [Semantic Versioning](https://semver.org/).
During the `0.1.0` alpha series, APIs and behavior may change between prereleases.

## [Unreleased]

### Added

- `net::lookup_host` and the `net::ToSocketAddrs` trait resolve host names without blocking the runtime thread: with `GetAddrInfoExW` on Windows, and on the blocking pool elsewhere.
- `io::framed::Decoder` and `io::framed::Encoder` (with `bytes`).
- `io::framed::LengthDelimitedCodec`, `LinesCodec` and `BytesCodec`.
- `io::framed::FramedRead`, `FramedWrite` and `Framed` (with `bytes`): framed adapters on completion I/O.
- `Sink::feed` queues an item without flushing, so callers can queue many items and flush once.
- `runtime::JoinSet`, `AbortHandle`, `AbortOnDropHandle`, `Id`, `task_id`, `try_task_id` and `yield_now`.
- `runtime::TaskTracker` (with `sync`) for graceful shutdown.
- `join!`, `try_join!` and `select!` (with `macros`).
- `WithCancellation::fail_fast`: complete with `OperationCanceled` as soon as the token is cancelled.
- `BufReader` and `BufWriter`: `into_parts`, `try_into_parts` and `is_reading`/`is_writing`, plus `Debug` impls.
- `buf::VectoredSliceMut`, returned by `IoVectoredBufMut::slice_mut`, to continue a vectored read part-way.

### Changed

- `SinkExt::send_all` feeds every item and flushes once, instead of sending each item.
- `JoinError` carries the task `Id`, and `JoinHandle` polls count against the coop budget.
- `BufReader` and `BufWriter` keep their refill or write-out inside the adapter: dropping a `read`, `fill_buf`, `write`, `flush` or `shutdown` future part-way leaves the work for the next call instead of losing it.
- `BufWriter` buffers vectored writes instead of flushing before each one.
- `Lines` and `Delimited` keep a partial line across dropped `next()` calls and errors.
- Integer read and write helpers (`read_u32`, `write_u16_le`, ...) no longer allocate.
- **Breaking:** See [Migrating from 0.1](#migrating-from-01) for the API changes below.
  - `TcpStream::connect`, `TcpListener::bind`, `UdpSocket::bind` and `UdpSocket::connect` accept any `net::ToSocketAddrs`, including host names, and try each address it resolves to. `TcpListener::bind` is now `async`.
  - `BufReader<R>` and `BufWriter<W>` require `R: AsyncRead + 'static` and `W: AsyncWrite + 'static` to be used.
  - `BufReader::into_inner` and `BufWriter::into_inner` are replaced by `into_parts`, which also returns the unread or unwritten bytes.
  - `get_ref` and `get_mut` on `BufReader` and `BufWriter` return `Option`, `None` while an operation is in flight.
  - `AsyncBufReadExt::read_until` and `read_line` borrow the caller's buffer and return `io::Result<usize>`.
  - `AsyncWriteExt::write_all` returns `BufResult<(), B>`.
  - `IoVectoredBufMut` no longer has a `SetLen` supertrait: implementors provide `set_region_init` and `set_init`. `slice_mut` returns `VectoredSliceMut`.
  - `VectoredSlice` (from `IoVectoredBuf::slice`) is write-only.
  - `BufWriter::with_capacity` and `BufReader::with_capacity` panic on a zero capacity.

### Fixed

- `BufReader::fill_buf` returned stale bytes from earlier reads after a short read.
- `BufWriter` wrote data twice when a flush was retried after a partial write.
- `FramedWrite` dropped the unwritten bytes of a failed write, and a later `flush()` reported success.
- Vectored reads through `IoVectoredBuf::slice` or `owned_iter` could mark unwritten bytes as initialized, exposing uninitialized memory to safe code.
- `write_all` reported a zero-byte write as `UnexpectedEof`; it now reports `WriteZero`, and a writer that reports more bytes than it was given as `InvalidData`.
- Read, write, positional and socket operations truncated buffer lengths over 4 GiB modulo 2^32; they now clamp to a short operation.
- `AsyncWrite for Box<T>` no longer requires `T: Unpin`.
- `IoBufMut for BytesMut` derived its pointer through `Deref`, which only covers the initialized bytes, then wrote into the spare capacity (undefined behaviour under Stacked Borrows).

### Removed

- **Breaking:** The `Framer`-based framed adapters (`Framed`, `FramedRead`, `FramedWrite`, `Framer`, `Decoder`, `Encoder`, and the provided framers and codecs). They are replaced by the `io::framed` module.
- **Breaking:** `BufReader`'s `AsyncWrite` passthrough and `BufWriter`'s `AsyncRead`/`AsyncBufRead` passthroughs. Split a duplex stream with `into_split()` and buffer each half.

### Migrating from 0.1

| 0.1 | 0.2 |
| --- | --- |
| `BufReader::new(&mut stream)` | `BufReader::new(stream)` or `BufReader::new(read_half)`; the inner reader must be `'static` |
| `let r = reader.into_inner();` | `let (r, unread) = reader.into_parts().await;` |
| `let w = writer.into_inner();` | `writer.flush().await?; let (w, _) = writer.into_parts().await;` |
| `reader.get_ref()` | `reader.get_ref().expect("no refill in flight")`, after the last call has completed |
| `BufWriter::new(stream)` used for reads too | `let (r, w) = stream.into_split(); (BufReader::new(r), BufWriter::new(w))` |
| `let (res, line) = r.read_line(String::new()).await.into_parts();` | `let mut line = String::new(); let n = r.read_line(&mut line).await?;` |
| `let (res, buf) = r.read_until(b';', Vec::new()).await.into_parts();` | `let mut buf = Vec::new(); let n = r.read_until(b';', &mut buf).await?;` |
| `let n = w.write_all(buf).await.0?;` | `w.write_all(buf).await.0?;` (the count is always the buffer's length); match `WriteZero` instead of `UnexpectedEof` |
| `bufs.slice(n)` as a read target | `bufs.slice_mut(n)` |
| `impl IoVectoredBufMut` with `SetLen::set_len` | implement `set_region_init(index, len)` and `set_init(len)` |
| `TcpListener::bind(addr)?` | `TcpListener::bind(addr).await?` |
| `UdpSocket::bind("127.0.0.1:0".parse()?)` | `UdpSocket::bind("127.0.0.1:0")`, or name the parsed type: `parse::<SocketAddr>()` |

## [0.1.1] - 2026-11-30

### Added

- `PooledBuf::into_vec` and `PooledBuf::into_bytes_mut` (with `bytes`) take a received buffer out of the pool without copying.
- `AsyncRead::managed_reader` exposes managed receives to generic code on Linux.

## [0.1.0] - 2026-09-08

### Added

- Added completion-native owned splitting for TLS streams with role-specific read and write halves.

### Changed

- Moved the transport-neutral `ReuniteOwned`, `ReuniteError`, and `ReuniteErrorKind` API to `karmaio::io`

## [0.1.0-alpha.4] - 2026-09-05

### Added

- Rustls 0.23 client and server TLS streams behind the `tls` feature.
- Cancellation through `runtime::{CancellationSource, CancellationToken, FutureExt}`.
- `FramedReadParts`, `FramedWriteParts`, and `FramedParts` to take apart and rebuild framed adapters.

### Changed

- Dropping a one-shot I/O future requests platform cancellation before detaching.
- Dropping a framed `next()` or `send()` future no longer loses the transport or the in-flight operation.
- **Breaking:** `Framer::enclose` returns `io::Result<()>`.

### Removed

- **Breaking:** `Canceller`, `CancelHandle`, `AsyncReadCancellable`, `AsyncWriteCancellable`, and the `*_cancellable` I/O methods. Use `with_cancellation(token)` instead.

## [0.1.0-alpha.3] - 2026-08-21

### Added

- Owned stream splitting for TCP and Unix streams via `split` APIs, allowing independent read/write halves without borrowing.
- Cancellable I/O for sockets: cancel in-flight TCP, UDP, and Unix socket operations across all driver backends (io_uring, IOCP, kqueue).
- Added a Vectored write-all API including cancellation support.

### Changed

- Socket receive/send driver ops now support cancellation on all platforms.

### Added

- Optional `bytes` feature with `IoBuf` impls for `bytes::Bytes` / `bytes::BytesMut` and `IoBufMut` / `SetLen` for `bytes::BytesMut`.
- Optional `memmap2` feature with `IoBuf` impls for `memmap2::Mmap` / `memmap2::MmapMut` and `IoBufMut` / `SetLen` for `memmap2::MmapMut`.

## [0.1.0-alpha.1] - 2026-08-15

### Added

- A multithreaded, share-nothing asynchronous runtime with io_uring, IOCP, and kqueue backends.
- Runtime task spawning, blocking work, timers, and asynchronous I/O traits.
- Feature-gated filesystem, networking, process, signal, and attribute-macro APIs.
- Linux io_uring managed-buffer and multishot accept/receive APIs.

[Unreleased]: https://github.com/karmaio-rs/karmaio/compare/v0.1.1...HEAD
[0.1.1]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.1
[0.1.0-alpha.1]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.0-alpha.1
[0.1.0-alpha.2]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.0-alpha.2
[0.1.0-alpha.3]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.0-alpha.3
[0.1.0-alpha.4]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.0-alpha.4
[0.1.0]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.0
