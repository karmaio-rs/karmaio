# karmaio

[![Crates.io](https://img.shields.io/crates/v/karmaio.svg)](https://crates.io/crates/karmaio)
[![Documentation](https://docs.rs/karmaio/badge.svg)](https://docs.rs/karmaio)
[![License](https://img.shields.io/crates/l/karmaio.svg)](#license)

A fast, completion-based, share-nothing asynchronous runtime for Rust.

karmaio hands I/O to the operating system and gets the result back when it completes, rather than waiting for a
socket to become ready and then trying again. It uses io_uring on Linux, IOCP on Windows, and kqueue on macOS and
the BSDs. Each runtime lives on its own thread and shares nothing with the others, so tasks do not need to be `Send`.

## Example

```rust,ignore
use karmaio::io::{AsyncRead, AsyncWriteExt};
use karmaio::net::tcp::TcpListener;
use karmaio::runtime::spawn_local;

#[karmaio::main]
async fn main() -> std::io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:8080").await?;

    loop {
        let (mut socket, _) = listener.accept().await?;

        spawn_local(async move {
            let mut buf = vec![0; 4096];

            loop {
                // Completion I/O owns the buffer while the operation is in flight, and hands it back with the result.
                let (result, returned) = socket.read(buf).await.into_parts();
                buf = returned;

                match result {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {
                        let (result, returned) = socket.write_all(buf).await.into_parts();
                        buf = returned;
                        if result.is_err() {
                            return;
                        }
                        buf.clear();
                    }
                }
            }
        });
    }
}
```

More examples are in [`examples/`](https://github.com/karmaio-rs/karmaio/tree/main/examples).

## Installation

```toml
[dependencies]
karmaio = { version = "0.2", features = ["macros", "net"] }
```

Nothing is enabled by default. Turn on what you need, or use `full` for everything.

| Feature   | Enables                                                          |
| --------- | ---------------------------------------------------------------- |
| `fs`      | Filesystem                                                       |
| `net`     | TCP, UDP and Unix sockets, and host name resolution              |
| `process` | Child processes                                                  |
| `signal`  | Ctrl-C and Unix signals                                          |
| `sync`    | Mutexes, semaphores, notifications and channels                  |
| `stream`  | Stream combinators and constructors                              |
| `macros`  | `#[karmaio::main]`, `#[karmaio::test]`, `join!` and `select!`    |
| `tls`     | Rustls TLS, with the crypto provider chosen by the application   |
| `tls12`   | TLS 1.2 support, in addition to `tls`                            |
| `bytes`   | `bytes` buffer support, and the `io::framed` codecs              |
| `memmap2` | `memmap2` buffer support                                         |
| `full`    | All of the above                                                 |

## Platform support

| Platform                   | Driver   | Notes                                           |
| -------------------------- | -------- | ----------------------------------------------- |
| Linux                      | io_uring | Multishot accept and receive need kernel 6.12+. |
| Windows                    | IOCP     |                                                 |
| macOS, FreeBSD, other BSDs | kqueue   |                                                 |

The minimum supported Rust version is 1.95.

## License

Licensed under either of the [Apache License, Version 2.0](https://github.com/karmaio-rs/karmaio/blob/main/LICENSE-APACHE) or the [MIT license](https://github.com/karmaio-rs/karmaio/blob/main/LICENSE-MIT), at your
option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you,
as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
