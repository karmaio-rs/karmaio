//! Framed reader, writer and connection over in-memory and TCP transports.

#![cfg(all(feature = "bytes", feature = "macros", feature = "net"))]

use std::{
    cell::RefCell,
    collections::VecDeque,
    future::Future,
    io,
    net::SocketAddr,
    pin::pin,
    rc::Rc,
    task::{Context, Poll, Waker},
};

#[path = "common/scripted.rs"]
mod scripted;

use bytes::{BufMut, Bytes, BytesMut};
use karmaio::{
    buf::{BufResult, IoBuf, IoBufExt, IoBufMut},
    io::{
        AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt,
        framed::{Decoder, Encoder, Framed, FramedRead, FramedWrite, LengthDelimitedCodec, LinesCodec},
    },
    net::tcp::{TcpListener, TcpStream},
    runtime::spawn_local,
    stream::{Sink, Stream},
};

/// Reader over static bytes that returns at most `step` bytes per read.
struct Chunked {
    data: &'static [u8],
    step: usize,
}

impl AsyncRead for Chunked {
    async fn read<B: IoBufMut>(&mut self, mut buf: B) -> BufResult<usize, B> {
        let len = self.step.min(buf.as_uninit().len());
        let (result, buf) = self.data.read(buf.slice(..len)).await.into_parts();
        BufResult(result, buf.into_inner())
    }
}

/// Writer that records the length of each write it receives.
#[derive(Clone, Default)]
struct Recording {
    out: Rc<RefCell<Vec<u8>>>,
    writes: Rc<RefCell<Vec<usize>>>,
}

impl AsyncWrite for Recording {
    async fn write<B: IoBuf>(&mut self, buf: B) -> BufResult<usize, B> {
        let len = buf.as_init().len();
        self.out.borrow_mut().extend_from_slice(buf.as_init());
        self.writes.borrow_mut().push(len);
        BufResult(Ok(len), buf)
    }

    async fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }

    async fn shutdown(&mut self) -> io::Result<()> {
        Ok(())
    }
}

async fn bind() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0".parse::<SocketAddr>().unwrap())
        .await
        .unwrap();
    let addr = listener.local_addr().unwrap();
    (listener, addr)
}

fn length_prefixed(payloads: &[&[u8]]) -> &'static [u8] {
    let mut wire = Vec::new();
    for payload in payloads {
        wire.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        wire.extend_from_slice(payload);
    }
    Box::leak(wire.into_boxed_slice())
}

/// Polls `future` once with a no-op waker.
fn poll_once<F: Future>(future: std::pin::Pin<&mut F>) -> Poll<F::Output> {
    future.poll(&mut Context::from_waker(Waker::noop()))
}

#[karmaio::test]
async fn reader_decodes_frames_across_one_byte_reads() {
    let wire = length_prefixed(&[b"alpha", b"", b"gamma"]);
    let mut reader = FramedRead::new(Chunked { data: wire, step: 1 }, LengthDelimitedCodec::new());
    assert_eq!(reader.next().await.unwrap().unwrap(), "alpha");
    assert_eq!(reader.next().await.unwrap().unwrap(), "");
    assert_eq!(reader.next().await.unwrap().unwrap(), "gamma");
    assert!(reader.next().await.is_none());
}

/// Reader that returns its bytes in one read, then stays open with nothing
/// more to read, so the reader cannot reach end of stream.
struct ThenIdle {
    data: Option<&'static [u8]>,
}

impl AsyncRead for ThenIdle {
    async fn read<B: IoBufMut>(&mut self, buf: B) -> BufResult<usize, B> {
        match self.data.take() {
            Some(mut data) => data.read(buf).await,
            None => std::future::pending().await,
        }
    }
}

/// Decoder that turns each length-delimited frame into one item per byte,
/// keeping the rest itself, as a decompressing decoder keeps the messages it
/// inflated from one frame.
#[derive(Default)]
struct PerByte {
    frames: LengthDelimitedCodec,
    held: VecDeque<u8>,
}

impl Decoder for PerByte {
    type Item = u8;
    type Error = io::Error;

    fn decode(&mut self, src: &mut BytesMut) -> io::Result<Option<u8>> {
        if self.held.is_empty()
            && let Some(frame) = self.frames.decode(src)?
        {
            self.held.extend(frame);
        }
        Ok(self.held.pop_front())
    }
}

#[karmaio::test]
async fn reader_asks_the_decoder_again_after_each_item() {
    let wire = length_prefixed(&[b"abc"]);
    let mut reader = FramedRead::new(ThenIdle { data: Some(wire) }, PerByte::default());

    // The buffer is empty after the first item; the rest come from the decoder.
    for expected in *b"abc" {
        let item = poll_once(pin!(reader.next()));
        assert!(
            matches!(item, Poll::Ready(Some(Ok(byte))) if byte == expected),
            "expected {expected:?}, got {item:?}"
        );
    }
    assert!(poll_once(pin!(reader.next())).is_pending());
}

#[karmaio::test]
async fn rebuilt_reader_asks_the_decoder_for_held_items() {
    let wire = length_prefixed(&[b"ab"]);
    let mut reader = FramedRead::new(ThenIdle { data: Some(wire) }, PerByte::default());
    assert!(matches!(poll_once(pin!(reader.next())), Poll::Ready(Some(Ok(b'a')))));

    let parts = reader.try_into_parts().ok().expect("no read in flight");
    let mut reader = FramedRead::from_parts(parts);
    let item = poll_once(pin!(reader.next()));
    assert!(matches!(item, Poll::Ready(Some(Ok(b'b')))), "got {item:?}");
}

#[karmaio::test]
async fn truncated_frame_is_an_error_not_a_clean_end() {
    let mut reader = FramedRead::new(&b"\0\0\0\x05he"[..], LengthDelimitedCodec::new());
    let error = reader.next().await.unwrap().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    assert!(reader.next().await.is_none());
}

#[karmaio::test]
async fn incomplete_frames_stop_at_the_buffer_limit() {
    let wire = length_prefixed(&[&[7; 100]]);
    let mut reader = FramedRead::with_capacity(wire, LengthDelimitedCodec::new(), 16);
    reader.set_max_buffer_size(32);
    let error = reader.next().await.unwrap().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

#[karmaio::test]
async fn lines_decode_until_the_final_unterminated_line() {
    let mut reader = FramedRead::new(
        Chunked {
            data: b"one\r\ntwo\nthree",
            step: 3,
        },
        LinesCodec::new(),
    );
    let mut lines = Vec::new();
    while let Some(line) = reader.next().await {
        lines.push(line.unwrap());
    }
    assert_eq!(lines, ["one", "two", "three"]);
}

#[karmaio::test]
async fn into_parts_returns_read_ahead() {
    let mut reader = FramedRead::new(&b"line\nleftover"[..], LinesCodec::new());
    assert_eq!(reader.next().await.unwrap().unwrap(), "line");
    let (parts, result) = reader.into_parts().await;
    result.unwrap();
    assert_eq!(&parts.read_buf[..], b"leftover");
}

#[karmaio::test]
async fn reader_decodes_added_bytes_before_reading() {
    let mut reader = FramedRead::new(ThenIdle { data: None }, LinesCodec::new());
    reader.read_buffer_mut().unwrap().extend_from_slice(b"added\n");

    let item = poll_once(pin!(reader.next()));
    assert!(
        matches!(&item, Poll::Ready(Some(Ok(line))) if line == "added"),
        "got {item:?}"
    );
}

/// Reader that fails or ends on its first read, then returns a line, so a
/// reader that wrongly reads again has something to yield.
struct ThenLine {
    first: Option<io::Result<usize>>,
}

impl AsyncRead for ThenLine {
    async fn read<B: IoBufMut>(&mut self, buf: B) -> BufResult<usize, B> {
        match self.first.take() {
            Some(result) => BufResult(result, buf),
            None => (&b"late\n"[..]).read(buf).await,
        }
    }
}

/// Decoder that keeps its items until the stream ends and counts the calls
/// made to drain them.
#[derive(Default)]
struct AtEof {
    held: VecDeque<u8>,
    drains: usize,
}

impl Decoder for AtEof {
    type Item = u8;
    type Error = io::Error;

    fn decode(&mut self, _: &mut BytesMut) -> io::Result<Option<u8>> {
        Ok(None)
    }

    fn decode_eof(&mut self, _: &mut BytesMut) -> io::Result<Option<u8>> {
        self.drains += 1;
        Ok(self.held.pop_front())
    }
}

#[karmaio::test]
async fn reader_drains_the_decoder_at_end_of_stream_then_stays_ended() {
    let decoder = AtEof {
        held: VecDeque::from([1, 2]),
        drains: 0,
    };
    let mut reader = FramedRead::new(ThenLine { first: Some(Ok(0)) }, decoder);
    assert_eq!(reader.next().await.unwrap().unwrap(), 1);

    // Access to the buffer does not make a draining reader read again.
    reader.read_buffer_mut().unwrap();
    assert_eq!(reader.next().await.unwrap().unwrap(), 2);
    assert!(reader.next().await.is_none());
    assert_eq!(reader.decoder().drains, 3);

    // Nor does it reopen an ended one.
    reader.read_buffer_mut().unwrap();
    assert!(reader.next().await.is_none());
    assert_eq!(reader.decoder().drains, 3);
}

#[karmaio::test]
async fn reader_ends_after_a_read_error() {
    let first = Some(Err(io::ErrorKind::ConnectionReset.into()));
    let mut reader = FramedRead::new(ThenLine { first }, LinesCodec::new());
    assert!(reader.next().await.unwrap().is_err());
    assert!(reader.next().await.is_none());
}

#[karmaio::test]
async fn reader_ends_after_a_decode_error() {
    // The first line is not UTF-8; the second would decode.
    let mut reader = FramedRead::new(&b"\xff\nnext\n"[..], LinesCodec::new());
    assert!(reader.next().await.unwrap().is_err());
    assert!(reader.next().await.is_none());
}

#[karmaio::test]
async fn writer_batches_fed_items_until_flushed() {
    let recording = Recording::default();
    let mut writer = FramedWrite::new(recording.clone(), LengthDelimitedCodec::new());
    for payload in [&b"one"[..], b"two", b"three"] {
        writer.feed(Bytes::from_static(payload)).await.unwrap();
    }
    assert!(recording.writes.borrow().is_empty(), "feed must not write");
    writer.flush().await.unwrap();
    assert_eq!(recording.writes.borrow().len(), 1, "one write for the whole batch");
    assert_eq!(
        &recording.out.borrow()[..],
        length_prefixed(&[b"one", b"two", b"three"])
    );
}

#[karmaio::test]
async fn writer_writes_at_the_backpressure_boundary() {
    let recording = Recording::default();
    let mut writer = FramedWrite::new(recording.clone(), LengthDelimitedCodec::new());
    writer.set_backpressure_boundary(16);
    for _ in 0..4 {
        writer.feed(Bytes::from_static(b"12345678")).await.unwrap();
    }
    assert!(
        !recording.writes.borrow().is_empty(),
        "a full buffer is written before more is accepted"
    );
    writer.close().await.unwrap();
    assert_eq!(recording.out.borrow().len(), 4 * 12);
}

#[karmaio::test]
async fn writer_retries_the_unwritten_bytes_of_a_failed_write() {
    use scripted::{ScriptedWriter, WriteStep};

    let inner = ScriptedWriter::new([WriteStep::Accept(3), WriteStep::Error(io::ErrorKind::Other)]);
    let output = inner.output();
    let mut writer = FramedWrite::new(inner, HalfThenFail);

    writer.feed("abcdef").await.unwrap();
    assert_eq!(writer.flush().await.unwrap_err().kind(), io::ErrorKind::Other);
    assert_eq!(&output.borrow()[..], b"abc");

    writer.feed("next").await.unwrap();
    writer.flush().await.unwrap();
    assert_eq!(&output.borrow()[..], b"abcdefnext");
}

/// Appends half an item, then fails.
struct HalfThenFail;

impl Encoder<&'static str> for HalfThenFail {
    type Error = io::Error;

    fn encode(&mut self, item: &'static str, dst: &mut BytesMut) -> io::Result<()> {
        if item == "bad" {
            dst.put_slice(b"partial");
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "cannot encode"));
        }
        dst.put_slice(item.as_bytes());
        Ok(())
    }
}

#[karmaio::test]
async fn failed_encode_never_reaches_the_wire() {
    let recording = Recording::default();
    let mut writer = FramedWrite::new(recording.clone(), HalfThenFail);
    writer.feed("ok;").await.unwrap();
    assert_eq!(
        writer.feed("bad").await.unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    writer.flush().await.unwrap();
    assert_eq!(&recording.out.borrow()[..], b"ok;");
}

#[karmaio::test]
async fn pending_read_never_blocks_a_write_and_survives_being_dropped() {
    let (listener, addr) = bind().await;
    let server = spawn_local(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let (result, frame) = socket.read_exact(Box::new([0u8; 9])).await.into_parts();
        result.unwrap();
        assert_eq!(&frame[..], b"\0\0\0\x05hello");
        socket.write_all(frame.to_vec()).await.unwrap();
    });

    let stream = TcpStream::connect(addr).await.unwrap();
    let mut framed = Framed::new(stream, LengthDelimitedCodec::new());
    {
        // Start a read the peer will not satisfy yet, then abandon the call.
        let next = pin!(framed.next());
        assert!(poll_once(next).is_pending());
    }
    assert!(
        framed.read_half().is_reading(),
        "the read stays retained after the call is dropped"
    );

    framed.send(Bytes::from_static(b"hello")).await.unwrap();
    assert_eq!(framed.next().await.unwrap().unwrap(), "hello");
    server.await.unwrap();
}

#[karmaio::test]
async fn split_halves_run_in_separate_tasks() {
    let (listener, addr) = bind().await;
    let server = spawn_local(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let (mut reader, mut writer) = Framed::new(socket, LengthDelimitedCodec::new()).split();
        while let Some(frame) = reader.next().await {
            writer.send(frame.unwrap().freeze()).await.unwrap();
        }
        writer.close().await.unwrap();
    });

    let stream = TcpStream::connect(addr).await.unwrap();
    let (mut reader, mut writer) = Framed::new(stream, LengthDelimitedCodec::new()).split();
    let sender = spawn_local(async move {
        for frame in [&b"a"[..], b"bb", b"ccc"] {
            writer.feed(Bytes::from_static(frame)).await.unwrap();
        }
        writer.close().await.unwrap();
    });

    let mut echoed = Vec::new();
    while let Some(frame) = reader.next().await {
        echoed.push(frame.unwrap());
    }
    assert_eq!(echoed, [&b"a"[..], b"bb", b"ccc"]);
    sender.await.unwrap();
    server.await.unwrap();
}
