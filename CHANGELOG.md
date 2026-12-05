# Changelog

All notable changes to this project will be documented in this file.

The project follows [Semantic Versioning](https://semver.org/).
During the `0.1.0` alpha series, APIs and behavior may change between prereleases.

## [Unreleased]

### Added

- `io::framed::Decoder` and `io::framed::Encoder` (with `bytes`).
- `io::framed::LengthDelimitedCodec`, `LinesCodec` and `BytesCodec`.
- `io::framed::FramedRead`, `FramedWrite` and `Framed` (with `bytes`): framed adapters on completion I/O.
- `Sink::feed` queues an item without flushing, so callers can queue many items and flush once.
- `runtime::JoinSet`, `AbortHandle`, `AbortOnDropHandle`, `Id`, `task_id`, `try_task_id` and `yield_now`.
- `runtime::TaskTracker` (with `sync`) for graceful shutdown.
- `join!`, `try_join!` and `select!` (with `macros`).
- `WithCancellation::fail_fast`: complete with `OperationCanceled` as soon as the token is cancelled.

### Changed

- `SinkExt::send_all` feeds every item and flushes once, instead of sending each item.
- `JoinError` carries the task `Id`, and `JoinHandle` polls count against the coop budget.

### Removed

- **Breaking:** The `Framer`-based framed adapters (`Framed`, `FramedRead`, `FramedWrite`, `Framer`, `Decoder`, `Encoder`, and the provided framers and codecs). They are replaced by the `io::framed` module.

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
