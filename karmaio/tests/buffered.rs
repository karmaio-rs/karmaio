//! Buffered adapters driven by scripted I/O: short operations, errors,
//! zero-byte results and operations abandoned part-way.

#![cfg(feature = "macros")]

#[path = "common/scripted.rs"]
mod scripted;

use std::io;

use karmaio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, BufWriter,
};
use karmaio::stream::Stream;
use scripted::{ReadStep, ScriptedReader, ScriptedWriter, WriteStep, poll_once_then_drop};

#[karmaio::test]
async fn scripted_io_replays_short_operations_and_errors() {
    let mut reader = ScriptedReader::new([
        ReadStep::Data(b"ab"),
        ReadStep::Yield,
        ReadStep::Error(io::ErrorKind::Interrupted),
        ReadStep::Data(b"cd"),
    ]);
    let (result, bytes) = reader.read_to_end(Vec::new()).await.into_parts();
    assert_eq!(result.unwrap(), 4);
    assert_eq!(bytes, b"abcd");

    let mut writer = ScriptedWriter::new([WriteStep::Accept(1), WriteStep::Yield, WriteStep::Accept(2)]);
    let output = writer.output();
    let (result, _) = writer.write_all(b"wxyz".to_vec()).await.into_parts();
    result.unwrap();
    assert_eq!(*output.borrow(), b"wxyz");
}

#[karmaio::test]
async fn buf_reader_resumes_a_refill_after_its_future_is_dropped() {
    let mut reader = BufReader::new(ScriptedReader::new([ReadStep::Yield, ReadStep::Data(b"abc")]));

    assert!(poll_once_then_drop(reader.fill_buf()).is_none());
    assert!(reader.is_reading());

    let (result, buf) = reader.read(Vec::with_capacity(2)).await.into_parts();
    assert_eq!(result.unwrap(), 2);
    assert_eq!(buf, b"ab");
    let (_, unread) = reader.into_parts().await;
    assert_eq!(unread, b"c");
}

#[karmaio::test]
async fn buf_reader_reports_an_error_then_continues() {
    let mut reader = BufReader::with_capacity(
        4,
        ScriptedReader::new([
            ReadStep::Data(b"ab"),
            ReadStep::Error(io::ErrorKind::Other),
            ReadStep::Data(b"cd"),
        ]),
    );

    assert_eq!(reader.fill_buf().await.unwrap(), b"ab");
    reader.consume(2);
    assert_eq!(reader.fill_buf().await.unwrap_err().kind(), io::ErrorKind::Other);
    assert_eq!(reader.fill_buf().await.unwrap(), b"cd");
}

#[karmaio::test]
async fn buf_reader_bypasses_the_buffer_only_when_it_is_empty() {
    let mut reader = BufReader::with_capacity(
        4,
        ScriptedReader::new([ReadStep::Data(b"ab"), ReadStep::Data(b"cdefghij")]),
    );

    assert_eq!(reader.fill_buf().await.unwrap(), b"ab");
    // Buffered bytes are served first, even to a large read.
    let (result, buf) = reader.read(Vec::with_capacity(8)).await.into_parts();
    assert_eq!(result.unwrap(), 2);
    assert_eq!(buf, b"ab");
    // With the buffer empty, a large read goes straight to the inner reader.
    let (result, buf) = reader.read(Vec::with_capacity(8)).await.into_parts();
    assert_eq!(result.unwrap(), 8);
    assert_eq!(buf, b"cdefghij");
}

#[karmaio::test]
async fn buf_reader_scatters_buffered_bytes_across_regions() {
    let mut reader = BufReader::new(ScriptedReader::new([ReadStep::Data(b"hello")]));

    let (result, bufs) = reader
        .read_vectored([Vec::with_capacity(2), Vec::with_capacity(8)])
        .await
        .into_parts();
    assert_eq!(result.unwrap(), 5);
    assert_eq!(bufs, [b"he".to_vec(), b"llo".to_vec()]);
}

#[karmaio::test]
async fn buf_writer_retries_only_the_unwritten_bytes_after_an_error() {
    let inner = ScriptedWriter::new([WriteStep::Accept(3), WriteStep::Error(io::ErrorKind::Other)]);
    let output = inner.output();
    let mut writer = BufWriter::with_capacity(8, inner);

    writer.write(b"abcdef".as_slice()).await.0.unwrap();
    assert_eq!(writer.flush().await.unwrap_err().kind(), io::ErrorKind::Other);
    assert_eq!(*output.borrow(), b"abc");
    assert_eq!(writer.buffer(), b"def");

    writer.flush().await.unwrap();
    assert_eq!(*output.borrow(), b"abcdef");
}

#[karmaio::test]
async fn buf_writer_reports_a_zero_write_as_write_zero() {
    let mut writer = BufWriter::new(ScriptedWriter::new([WriteStep::Zero]));

    writer.write(b"abc".as_slice()).await.0.unwrap();
    assert_eq!(writer.flush().await.unwrap_err().kind(), io::ErrorKind::WriteZero);
    assert_eq!(writer.buffer(), b"abc");
}

#[karmaio::test]
async fn buf_writer_resumes_a_flush_after_its_future_is_dropped() {
    let inner = ScriptedWriter::new([WriteStep::Yield]);
    let (output, flushes) = (inner.output(), inner.flushes());
    let mut writer = BufWriter::new(inner);

    writer.write(b"abc".as_slice()).await.0.unwrap();
    assert!(poll_once_then_drop(writer.flush()).is_none());
    assert!(writer.is_writing());

    writer.flush().await.unwrap();
    assert_eq!(*output.borrow(), b"abc");
    assert_eq!(*flushes.borrow(), 1, "the resumed flush is not repeated");
}

#[karmaio::test]
async fn buf_writer_buffers_vectored_writes_and_returns_unwritten_bytes() {
    let inner = ScriptedWriter::new([]);
    let output = inner.output();
    let mut writer = BufWriter::with_capacity(16, inner);

    let (result, _) = writer
        .write_vectored([b"ab".as_slice(), b"cd".as_slice()])
        .await
        .into_parts();
    assert_eq!(result.unwrap(), 4);
    assert!(output.borrow().is_empty());

    let (_, unwritten) = writer.into_parts().await;
    assert_eq!(unwritten, b"abcd");
}

#[karmaio::test]
async fn lines_and_read_until_keep_partial_input_across_dropped_calls() {
    let script = || ScriptedReader::new([ReadStep::Data(b"ab"), ReadStep::Yield, ReadStep::Data(b"c\nd")]);

    let mut lines = BufReader::new(script()).lines();
    assert!(poll_once_then_drop(lines.next()).is_none());
    assert_eq!(lines.next().await.unwrap().unwrap(), "abc");
    assert_eq!(lines.next().await.unwrap().unwrap(), "d");
    assert!(lines.next().await.is_none());

    let mut reader = BufReader::new(script());
    let mut line = Vec::new();
    assert!(poll_once_then_drop(reader.read_until(b'\n', &mut line)).is_none());
    assert_eq!(line, b"ab");
    reader.read_until(b'\n', &mut line).await.unwrap();
    assert_eq!(line, b"abc\n");
}
