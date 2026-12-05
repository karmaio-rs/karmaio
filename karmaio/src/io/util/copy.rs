use std::{
    future::{Future, poll_fn},
    io,
    pin::pin,
    task::Poll,
};

use super::DEFAULT_BUF_SIZE;
use crate::io::{AsyncRead, AsyncWrite, AsyncWriteExt, IntoOwnedSplit};

/// Copies the entire contents of `reader` into `writer`.
///
/// Data is moved through one owned 8 KiB buffer: each read is followed by a
/// [`write_all`](AsyncWriteExt::write_all) of the bytes it returned. Once
/// `reader` reports EOF, `writer` is flushed. The writer is not shut down.
///
/// On success, returns the number of bytes copied. Ordinary `Interrupted`
/// read errors are retried; any other error ends the copy, and bytes already
/// written stay written.
///
/// This is the asynchronous counterpart of [`std::io::copy`].
pub async fn copy<R, W>(reader: &mut R, writer: &mut W) -> io::Result<u64>
where
    R: AsyncRead + ?Sized,
    W: AsyncWrite + ?Sized,
{
    copy_with_size(reader, writer, DEFAULT_BUF_SIZE).await
}

/// Copies data in both directions between `a` and `b` until both reach EOF.
///
/// Each value is split into owned halves with [`IntoOwnedSplit`], and the two
/// directions run concurrently on the current task. When one direction reads
/// EOF, the opposite writer is flushed and shut down, so the peer sees the
/// half-close, while the other direction keeps copying.
///
/// On success, returns the bytes copied from `a` to `b` and from `b` to `a`.
/// If either direction fails, its error is returned at once and the other
/// direction is dropped, abandoning any operation it has in flight.
///
/// Each direction uses an 8 KiB buffer; see [`copy_bidirectional_with_sizes`]
/// to choose the sizes.
pub async fn copy_bidirectional<A, B>(a: A, b: B) -> io::Result<(u64, u64)>
where
    A: IntoOwnedSplit,
    B: IntoOwnedSplit,
{
    copy_bidirectional_with_sizes(a, b, DEFAULT_BUF_SIZE, DEFAULT_BUF_SIZE).await
}

/// Like [`copy_bidirectional`], with a buffer size for each direction.
///
/// `a_to_b_size` sizes the buffer that carries data from `a` to `b`, and
/// `b_to_a_size` the one that carries data back.
pub async fn copy_bidirectional_with_sizes<A, B>(
    a: A,
    b: B,
    a_to_b_size: usize,
    b_to_a_size: usize,
) -> io::Result<(u64, u64)>
where
    A: IntoOwnedSplit,
    B: IntoOwnedSplit,
{
    let (mut a_read, mut a_write) = a.into_split();
    let (mut b_read, mut b_write) = b.into_split();

    try_join(
        copy_half(&mut a_read, &mut b_write, a_to_b_size),
        copy_half(&mut b_read, &mut a_write, b_to_a_size),
    )
    .await
}

/// Copies one direction of a bidirectional copy, then shuts the writer down.
async fn copy_half<R, W>(reader: &mut R, writer: &mut W, buf_size: usize) -> io::Result<u64>
where
    R: AsyncRead,
    W: AsyncWrite,
{
    let copied = copy_with_size(reader, writer, buf_size).await?;
    writer.shutdown().await?;
    Ok(copied)
}

async fn copy_with_size<R, W>(reader: &mut R, writer: &mut W, buf_size: usize) -> io::Result<u64>
where
    R: AsyncRead + ?Sized,
    W: AsyncWrite + ?Sized,
{
    // A zero-capacity buffer would read zero bytes and look like EOF.
    let mut buf = Vec::with_capacity(buf_size.max(1));
    let mut copied = 0u64;

    loop {
        buf.clear();
        let (result, filled) = reader.read(buf).await.into_parts();
        buf = filled;
        match result {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }

        let (result, written) = writer.write_all(buf).await.into_parts();
        buf = written;
        result?;
        copied += buf.len() as u64;
    }

    writer.flush().await?;
    Ok(copied)
}

/// Runs two fallible futures concurrently, returning the first error or both
/// values.
async fn try_join<T, U>(
    first: impl Future<Output = io::Result<T>>,
    second: impl Future<Output = io::Result<U>>,
) -> io::Result<(T, U)> {
    let mut first = pin!(first);
    let mut second = pin!(second);
    let mut first_output = None;
    let mut second_output = None;

    poll_fn(|cx| {
        if first_output.is_none()
            && let Poll::Ready(output) = first.as_mut().poll(cx)
        {
            first_output = Some(output?);
        }
        if second_output.is_none()
            && let Poll::Ready(output) = second.as_mut().poll(cx)
        {
            second_output = Some(output?);
        }
        match (first_output.take(), second_output.take()) {
            (Some(first), Some(second)) => Poll::Ready(Ok((first, second))),
            (first, second) => {
                first_output = first;
                second_output = second;
                Poll::Pending
            }
        }
    })
    .await
}
