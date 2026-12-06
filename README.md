# karmaio

[![Crates.io](https://img.shields.io/crates/v/karmaio.svg)](https://crates.io/crates/karmaio)
[![Documentation](https://docs.rs/karmaio/badge.svg)](https://docs.rs/karmaio)
[![License](https://img.shields.io/crates/l/karmaio.svg)](#license)

A fast, completion-based, share-nothing asynchronous runtime for Rust.

karmaio is built around how modern kernels do I/O. Instead of waiting for a socket to become ready and then trying
the call again, it submits the operation up front and is told when it has finished. That is how io_uring and IOCP
work natively, and karmaio uses them on Linux and Windows, with kqueue on macOS and the BSDs.

## Design

- **Completion-based I/O.** The kernel owns your buffer while an operation is in flight, so I/O methods take the
  buffer by value and give it back with the result. There are no readiness polls, and no hidden copy through an
  internal buffer.
- **Share-nothing.** A runtime is single-threaded, and scales by running one per thread. Tasks stay on the thread
  they were spawned on, so they do not need to be `Send` or `Sync`, and the hot path takes no locks. When threads
  need to talk, `sync::shared` has channels and locks that work across them.
- **Explicit cancellation.** Dropping a future abandons the operation. If you need the buffer back, or need the
  kernel to stop, cancel through a token and await the same future. Neither is hidden from you.
- **Everything io_uring offers.** On Linux, multishot accept and receive, and a provided-buffer pool, are available
  as regular APIs.
- **Pay for what you use.** No features are on by default, and the filesystem, networking, processes, signals, TLS
  and the rest are opt-in.
- **Batteries for protocols.** Buffered and framed adapters, streams and sinks, and TLS over Rustls with no global
  provider are built on the same owned-buffer model.

## Quick start

```toml
[dependencies]
karmaio = { version = "0.2", features = ["macros", "net"] }
```

```rust
use karmaio::io::{AsyncRead, AsyncWriteExt};
use karmaio::net::tcp::TcpStream;

#[karmaio::main]
async fn main() -> std::io::Result<()> {
    let mut stream = TcpStream::connect("example.com:80").await?;

    // The buffer goes in, and comes back alongside the result.
    stream.write_all(b"GET / HTTP/1.0\r\nHost: example.com\r\n\r\n".to_vec()).await.0?;
    let (result, buf) = stream.read(Vec::with_capacity(4096)).await.into_parts();

    println!("read {} bytes", result?);
    println!("{}", String::from_utf8_lossy(&buf));
    Ok(())
}
```

The [API documentation](https://docs.rs/karmaio) covers the feature flags and every module.

## Repository

| Path                           | Contents                                                         |
| ------------------------------ | ---------------------------------------------------------------- |
| [`karmaio/`](karmaio)          | The runtime                                                      |
| [`karmaio-macros/`](karmaio-macros) | Procedural macros behind the `macros` feature               |
| [`examples/`](examples)        | Runnable examples: TCP, UDP, TLS, files, processes, signals, ... |

Run an example from the repository root:

```sh
cargo run -p karmaio-examples --example echo_tcp
```

## Platform support

| Platform                   | Driver   | Notes                                           |
| -------------------------- | -------- | ----------------------------------------------- |
| Linux                      | io_uring | Multishot accept and receive need kernel 6.12+. |
| Windows                    | IOCP     |                                                 |
| macOS, FreeBSD, other BSDs | kqueue   |                                                 |

The minimum supported Rust version is 1.95.

## Status

karmaio is before 1.0, and APIs can still change between minor releases. Every release lists what changed, and how to
migrate, in the [changelog](CHANGELOG.md).

## Contributing

Issues and pull requests are welcome. Please open an issue first for anything large, so we can agree on the approach.

## License

Licensed under either of the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT license](LICENSE-MIT), at your
option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you,
as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
