//! Copies standard input to standard output.
//!
//! Try it with `printf 'hello\n' | cargo run --example copy_stdio`.

use karmaio::io::{copy, stdin, stdout};

#[karmaio::main]
async fn main() -> std::io::Result<()> {
    let copied = copy(&mut stdin(), &mut stdout()).await?;
    eprintln!("copied {copied} bytes");
    Ok(())
}
