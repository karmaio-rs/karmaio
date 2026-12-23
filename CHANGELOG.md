# Changelog

All notable changes to this project will be documented in this file.

The project follows [Semantic Versioning](https://semver.org/).
During the `0.1.0` alpha series, APIs and behavior may change between prereleases.

## [Unreleased]

### Added

- `net::tcp::TcpKeepalive` with `set_tcp_keepalive` on `TcpStream` and `TcpSocket`, to choose when TCP keepalive probes are sent.
- `buf::is_buffer_pool_empty` recognizes a Linux receive that failed because the runtime's buffer pool was empty.
- `AsFd` (Unix) and `AsSocket` (Windows) for the TCP, UDP and Unix socket types. With them, `socket2::SockRef` can set socket options that Karmaio does not wrap.

### Changed

- On Linux, managed and multishot receives that find the buffer pool empty fail with an error of kind `ResourceBusy` instead of the OS error `ENOBUFS`. Code that compared `raw_os_error` with `ENOBUFS` has to call `buf::is_buffer_pool_empty` instead. The runtime still leaves it to the caller what to do then.
- On Linux, the io_uring instance is set up for a single thread that collects its own completions, so the kernel no longer interrupts it for each one. This helps most with many busy connections. Kernels before 6.0 use the previous setup.
- Reads, writes and other operations cost less CPU time, most of all inside cancellation scopes and with timers running. Tracking an operation in a scope no longer hashes or allocates, and waking a task or sending a vectored message takes fewer allocations.
- On Linux, idle connections no longer slow down busy ones. Each turn of the driver used to look at every operation in flight.
- TLS streams send up to 64 KiB of records in one transport write. Before, every record needed a write of its own.

## [0.2.1] - 2026-12-10

Bug fixes for 0.2.0. One change affects how sockets share ports; see below.

### Changed

- `TcpListener::bind` and `UdpSocket::bind` no longer set `SO_REUSEPORT`, so binding a port that another socket holds fails with `AddrInUse`. To share a TCP port on purpose, call `TcpSocket::set_reuseport(true)` before binding. `SO_REUSEADDR` is now set only on TCP sockets, and not on Windows.

### Fixed

- `AsyncWrite::shutdown` on TCP and Unix streams returns `Ok(())` when the peer has already closed or reset the connection (`ENOTCONN`).
- On Windows, reads at the end of a file or from a pipe whose writer has closed return `Ok(0)`.

## [0.2.0] - 2026-12-06

0.2.0 reworks buffered and framed I/O and tidies the public API, so it contains breaking changes. See [Migrating from 0.1](#migrating-from-01).

### Added

- `sync` feature: `karmaio::sync` with mutexes, read-write locks, semaphores, notifications, barriers, once cells and `mpsc`, `oneshot`, `broadcast` and `watch` channels, each in a thread-safe `shared` and a single-threaded `local` flavour. Errors are in `sync::error`.
- `stream` feature: `karmaio::stream` with stream constructors, combinators (`map`, `filter`, `chain`, `zip`, `flatten`, `chunks`, `buffered`, `merge`, `timeout`, `throttle`, ...) and `TryStream`. `io::StreamReader` turns a stream of buffers into an `AsyncRead`.
- `net::lookup_host` and `net::ToSocketAddrs` resolve host names without blocking the runtime thread: with `GetAddrInfoExW` on Windows, and on the blocking pool elsewhere.
- `io::framed` (with `bytes`): the `Decoder` and `Encoder` traits, `LengthDelimitedCodec`, `LinesCodec` and `BytesCodec`, and the `FramedRead`, `FramedWrite` and `Framed` adapters.
- `Sink::feed` queues an item without flushing.
- I/O utilities: `read_to_end`, `read_to_string`, `read_until`, `read_line`, `lines`, `delimited`, `take`, `chain`, `copy`, `copy_bidirectional`, `empty`, `repeat`, and `stdin`, `stdout` and `stderr`.
- Tasks: `JoinSet`, `AbortHandle`, `AbortOnDropHandle`, `Id`, `task_id`, `try_task_id` and `yield_now`, plus `TaskTracker` (with `sync`) for graceful shutdown.
- Cooperative scheduling: every task gets a budget per poll, and `runtime::coop::{unconstrained, cooperative, consume_budget}` control it.
- `join!`, `try_join!` and `select!` (with `macros`).
- `WithCancellation::fail_fast` completes with `OperationCanceled` as soon as the token is cancelled.
- `BufReader` and `BufWriter` gain `into_parts`, `try_into_parts` and `is_reading`/`is_writing`.
- `buf::VectoredSliceMut`, returned by `IoVectoredBufMut::slice_mut`, to continue a vectored read part-way.

### Changed

- Dropping a `read`, `fill_buf`, `write`, `flush` or `shutdown` future on a `BufReader` or `BufWriter` part-way no longer loses work: the next call picks it up. `Lines`, `Delimited` and the framed adapters behave the same.
- `BufWriter` buffers vectored writes instead of flushing before each one.
- `SinkExt::send_all` feeds every item and flushes once.
- `JoinError` carries the task `Id`, and `JoinHandle` polls count against the coop budget.
- `CancellationToken::cancelled` returns `runtime::Cancelled`.
- `#![warn(missing_docs)]` is on, and the `buf`, `fs` and `net` modules are documented.
- **Breaking:** `TcpStream::connect`, `TcpListener::bind`, `UdpSocket::bind` and `UdpSocket::connect` accept any `net::ToSocketAddrs`, including host names, and try each address in turn. `TcpListener::bind` is now `async`.
- **Breaking:** The `tls` feature no longer selects a cryptographic provider or enables TLS 1.2, and `tls-rustls`, `tls-ring` and `tls-aws-lc-rs` are removed. Build Rustls configurations with `builder_with_provider` and a provider you depend on yourself, such as `rustls-graviola` or `rustls` with `aws-lc-rs`. Add `tls12` for TLS 1.2. `full` includes both. Rustls 0.23.48 deprecates its `ring` provider, which has no post-quantum key exchange.
- **Breaking:** `BufReader<R>` and `BufWriter<W>` require `R: AsyncRead + 'static` and `W: AsyncWrite + 'static`.
- **Breaking:** `BufReader::into_inner` and `BufWriter::into_inner` are replaced by `into_parts`, which also returns the unread or unwritten bytes. `get_ref` and `get_mut` return `Option`, `None` while an operation is in flight.
- **Breaking:** `AsyncBufReadExt::read_until` and `read_line` borrow the caller's buffer and return `io::Result<usize>`.
- **Breaking:** `AsyncWriteExt::write_all` and `fs::write` return `BufResult<(), B>`, and `fs::write` needs an owned buffer.
- **Breaking:** `write_u8` through `write_f64_le` take the value to write and return `io::Result<()>`. They used to write zeros.
- **Breaking:** `IoVectoredBufMut` no longer has a `SetLen` supertrait: implementors provide `set_region_init` and `set_init`. `slice_mut` returns `VectoredSliceMut`, and `VectoredSlice` is write-only.
- **Breaking:** `BufWriter::with_capacity` and `BufReader::with_capacity` panic on a zero capacity.
- **Breaking:** `Stream`, `Sink` and their extension traits live in `karmaio::stream` rather than `karmaio::io`, and `runtime::StreamExt` is gone.
- **Breaking:** `Command::stdin`, `stdout` and `stderr` take `std::process::Stdio`, and `process::command::StdioConfig` is removed.
- **Breaking:** The `builder`, `process::{child, command, stdio}` and `tls::{client, server}` modules, `runtime::local`, `runtime::blocking`, `BlockingPool`, `BlockingPoolHandle` and `scoped_thread_local!` are no longer public. Use the flat paths, such as `karmaio::RuntimeBuilder`, and `spawn_blocking`.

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

- **Breaking:** The `Framer`-based framed adapters (`Framed`, `FramedRead`, `FramedWrite`, `Framer`, `Decoder`, `Encoder`, and the provided framers and codecs). They are replaced by `io::framed`.
- **Breaking:** `BufReader`'s `AsyncWrite` passthrough and `BufWriter`'s `AsyncRead`/`AsyncBufRead` passthroughs. Split a duplex stream with `into_split()` and buffer each half.
- **Breaking:** The `sync::{local, shared}::{mpsc, oneshot, broadcast, watch}::error` modules. Import errors from `karmaio::sync::error`.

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
| `w.write_u32().await` | `w.write_u32(value).await?` |
| `bufs.slice(n)` as a read target | `bufs.slice_mut(n)` |
| `impl IoVectoredBufMut` with `SetLen::set_len` | implement `set_region_init(index, len)` and `set_init(len)` |
| `use karmaio::io::{Stream, StreamExt, Sink, SinkExt}` | `use karmaio::stream::{Stream, StreamExt, Sink, SinkExt}` |
| `features = ["tls"]` (selected `ring` and TLS 1.2) | `features = ["tls", "tls12"]`, plus a provider crate in your own `Cargo.toml`, passed with `builder_with_provider` |
| `features = ["tls-ring"]` or `["tls-aws-lc-rs"]` | `features = ["tls"]`, and enable the provider on your own `rustls` or `aws-lc-rs` dependency |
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

[Unreleased]: https://github.com/karmaio-rs/karmaio/compare/v0.2.1...HEAD
[0.2.1]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.2.1
[0.2.0]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.2.0
[0.1.1]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.1
[0.1.0-alpha.1]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.0-alpha.1
[0.1.0-alpha.2]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.0-alpha.2
[0.1.0-alpha.3]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.0-alpha.3
[0.1.0-alpha.4]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.0-alpha.4
[0.1.0]: https://github.com/karmaio-rs/karmaio/releases/tag/v0.1.0
