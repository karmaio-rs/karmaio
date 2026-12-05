//! Integration coverage for the general-purpose I/O utilities.

#![cfg(feature = "macros")]

use std::io;

use karmaio::buf::{BufResult, IoBuf};
use karmaio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, Stream, copy,
    copy_bidirectional, empty, repeat, stderr, stdout,
};

#[karmaio::test]
async fn read_to_end_appends_until_eof() {
    let mut reader = repeat(7).take(20_000);
    let (result, bytes) = reader.read_to_end(b"head".to_vec()).await.into_parts();

    assert_eq!(result.unwrap(), 20_000);
    assert_eq!(&bytes[..4], b"head");
    assert!(bytes[4..].iter().all(|&byte| byte == 7));
    assert_eq!(bytes.len(), 20_004);
}

#[karmaio::test]
async fn read_to_string_restores_buffer_on_invalid_utf8() {
    let mut reader: &[u8] = b"ok \xff";
    let (result, text) = reader.read_to_string(String::from("kept")).await.into_parts();

    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert_eq!(text, "kept");
}

#[karmaio::test]
async fn take_limits_reads_and_buffered_reads() {
    let mut limited = (b"hello world".as_slice()).take(5);
    let (result, buf) = limited.read(Vec::with_capacity(64)).await.into_parts();
    assert_eq!(result.unwrap(), 5);
    assert_eq!(buf, b"hello");
    let (result, _) = limited.read(Vec::with_capacity(64)).await.into_parts();
    assert_eq!(result.unwrap(), 0, "the limit reports EOF");

    let mut buffered = BufReader::new(b"abcdef".as_slice()).take(4);
    assert_eq!(buffered.fill_buf().await.unwrap(), b"abcd");
    buffered.consume(3);
    assert_eq!(buffered.fill_buf().await.unwrap(), b"d");
    assert_eq!(buffered.limit(), 1);
    assert_eq!(buffered.into_inner().buffer(), b"def");
}

#[karmaio::test]
async fn chain_reads_both_readers_in_order() {
    let mut chained = b"ab".as_slice().chain(b"cd".as_slice());
    let (result, _) = chained.read(Vec::new()).await.into_parts();
    assert_eq!(result.unwrap(), 0, "an empty buffer does not end the first reader");

    let (result, bytes) = chained.read_to_end(Vec::new()).await.into_parts();
    assert_eq!(result.unwrap(), 4);
    assert_eq!(bytes, b"abcd");

    // Buffered reads cross from one reader to the other.
    let reader = BufReader::new(b"one\ntw".as_slice()).chain(BufReader::new(b"o\nthree".as_slice()));
    let lines = collect_ok(reader.lines()).await;
    assert_eq!(lines, ["one", "two", "three"]);
}

#[karmaio::test]
async fn read_until_and_read_line_stop_at_the_delimiter() {
    let mut reader = BufReader::with_capacity(2, b"key=value;rest".as_slice());
    let (result, segment) = reader.read_until(b';', Vec::new()).await.into_parts();
    assert_eq!(result.unwrap(), 10);
    assert_eq!(segment, b"key=value;");
    let (result, rest) = reader.read_until(b';', Vec::new()).await.into_parts();
    assert_eq!(result.unwrap(), 4);
    assert_eq!(rest, b"rest");

    let mut reader = BufReader::new(b"first\nbad \xff\n".as_slice());
    let (result, line) = reader.read_line(String::from("> ")).await.into_parts();
    assert_eq!(result.unwrap(), 6);
    assert_eq!(line, "> first\n");
    let (result, line) = reader.read_line(String::from("kept")).await.into_parts();
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    assert_eq!(line, "kept");
    let (result, _) = reader.read_line(String::new()).await.into_parts();
    assert_eq!(result.unwrap(), 0, "the invalid line was consumed");
}

#[karmaio::test]
async fn lines_and_delimited_strip_terminators() {
    let lines = collect_ok(BufReader::new(b"a\r\nb\n\nc".as_slice()).lines()).await;
    assert_eq!(lines, ["a", "b", "", "c"]);

    let segments = collect_ok(BufReader::new(b"x\0yz\0".as_slice()).delimited(0)).await;
    assert_eq!(segments, [b"x".to_vec(), b"yz".to_vec()]);
}

#[karmaio::test]
async fn empty_reads_eof_and_accepts_every_write() {
    let mut sink = empty();
    let (result, _) = sink.read(Vec::with_capacity(8)).await.into_parts();
    assert_eq!(result.unwrap(), 0);

    let (result, _) = sink.write_all(vec![1u8; 100]).await.into_parts();
    assert_eq!(result.unwrap(), 100);
}

#[karmaio::test]
async fn copy_moves_every_byte_and_flushes() {
    let source: Vec<u8> = (0..50_000u32).map(|i| i as u8).collect();
    let mut reader = source.as_slice();
    let mut writer = FlushTracking::default();

    assert_eq!(copy(&mut reader, &mut writer).await.unwrap(), 50_000);
    assert_eq!(writer.bytes, source);
    assert!(writer.flushed);
    assert!(!writer.shut_down, "copy leaves the writer open");
}

#[karmaio::test]
async fn copy_bidirectional_reports_both_directions() {
    let a = (b"ping".as_slice(), empty());
    let b = (b"pong!".as_slice(), empty());

    assert_eq!(copy_bidirectional(a, b).await.unwrap(), (4, 5));
}

#[karmaio::test]
async fn copy_bidirectional_returns_the_first_error() {
    // `b` never reaches EOF, so only the failing write can end the copy.
    let a = (repeat(1), empty());
    let b = (repeat(2), FailingWriter);

    let error = copy_bidirectional(a, b).await.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
}

#[cfg(feature = "net")]
#[karmaio::test]
async fn copy_bidirectional_proxies_tcp_with_half_close() {
    use std::net::SocketAddr;

    use karmaio::net::tcp::{TcpListener, TcpStream};
    use karmaio::runtime::spawn_local;

    let any: SocketAddr = "127.0.0.1:0".parse().unwrap();

    // The upstream server uppercases everything it receives until EOF.
    let upstream = TcpListener::bind(any).unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let server = spawn_local(async move {
        let (mut socket, _) = upstream.accept().await.unwrap();
        let (result, request) = socket.read_to_end(Vec::new()).await.into_parts();
        result.unwrap();
        let (result, _) = socket.write_all(request.to_ascii_uppercase()).await.into_parts();
        result.unwrap();
    });

    let proxy = TcpListener::bind(any).unwrap();
    let proxy_addr = proxy.local_addr().unwrap();
    let relay = spawn_local(async move {
        let (inbound, _) = proxy.accept().await.unwrap();
        let outbound = TcpStream::connect(upstream_addr).await.unwrap();
        copy_bidirectional(inbound, outbound).await.unwrap()
    });

    let mut client = TcpStream::connect(proxy_addr).await.unwrap();
    let (result, _) = client.write_all(b"hello proxy".to_vec()).await.into_parts();
    result.unwrap();
    client.shutdown(std::net::Shutdown::Write).unwrap();
    let (result, reply) = client.read_to_end(Vec::new()).await.into_parts();
    result.unwrap();

    assert_eq!(reply, b"HELLO PROXY");
    assert_eq!(relay.await.unwrap(), (11, 11));
    server.await.unwrap();
}

#[karmaio::test]
async fn stdout_and_stderr_accept_writes_and_flush() {
    let mut out = stdout();
    let (result, _) = out.write_all(b"karmaio stdout\n".to_vec()).await.into_parts();
    assert_eq!(result.unwrap(), 15);
    out.flush().await.unwrap();

    let mut err = stderr();
    let (result, _) = err.write_all(b"karmaio stderr\n".to_vec()).await.into_parts();
    assert_eq!(result.unwrap(), 15);
    err.shutdown().await.unwrap();
}

async fn collect_ok<T>(mut stream: impl Stream<Item = io::Result<T>>) -> Vec<T> {
    let mut items = Vec::new();
    while let Some(item) = stream.next().await {
        items.push(item.unwrap());
    }
    items
}

#[derive(Default)]
struct FlushTracking {
    bytes: Vec<u8>,
    flushed: bool,
    shut_down: bool,
}

impl AsyncWrite for FlushTracking {
    async fn write<B: IoBuf>(&mut self, buf: B) -> BufResult<usize, B> {
        // Accept at most 1000 bytes per call to exercise partial writes.
        let len = buf.as_init().len().min(1000);
        self.bytes.extend_from_slice(&buf.as_init()[..len]);
        BufResult(Ok(len), buf)
    }

    async fn flush(&mut self) -> io::Result<()> {
        self.flushed = true;
        Ok(())
    }

    async fn shutdown(&mut self) -> io::Result<()> {
        self.shut_down = true;
        Ok(())
    }
}

struct FailingWriter;

impl AsyncWrite for FailingWriter {
    async fn write<B: IoBuf>(&mut self, buf: B) -> BufResult<usize, B> {
        BufResult(Err(io::ErrorKind::BrokenPipe.into()), buf)
    }

    async fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }

    async fn shutdown(&mut self) -> io::Result<()> {
        Ok(())
    }
}
