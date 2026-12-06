//! A framed reader and writer over one connection.

use std::fmt;

use crate::{
    io::{
        AsyncRead, AsyncWrite, IntoOwnedSplit,
        framed::{Decoder, Encoder, FramedRead, FramedWrite},
    },
    stream::{Sink, Stream},
};

/// A [`Stream`] and [`Sink`] over one connection.
///
/// The transport is split into owned halves: a [`FramedRead`] decodes from
/// one and a [`FramedWrite`] encodes to the other. Each keeps its own
/// in-flight operation, so a pending read never prevents a write: a `next()`
/// that is dropped to send something keeps its read for the next call. To
/// read and write at the same time, [`split`](Self::split) the halves into
/// separate loops or tasks.
///
/// [`Framed::new`] uses one codec for both directions by cloning it. Use
/// [`from_halves`](Self::from_halves) when the directions need different
/// codecs or shared state.
pub struct Framed<R, W, D, E = D> {
    read: FramedRead<R, D>,
    write: FramedWrite<W, E>,
}

impl<R, W, C: Clone> Framed<R, W, C, C> {
    /// Splits `io` into owned halves and frames both with `codec`.
    pub fn new<T>(io: T, codec: C) -> Self
    where
        T: IntoOwnedSplit<ReadHalf = R, WriteHalf = W>,
    {
        let (reader, writer) = io.into_split();
        Self::from_halves(FramedRead::new(reader, codec.clone()), FramedWrite::new(writer, codec))
    }
}

impl<R, W, D, E> Framed<R, W, D, E> {
    /// Joins a framed reader and writer.
    #[inline]
    pub fn from_halves(read: FramedRead<R, D>, write: FramedWrite<W, E>) -> Self {
        Self { read, write }
    }

    /// Separates the framed reader and writer. Use
    /// [`from_halves`](Self::from_halves) to join them again.
    #[inline]
    pub fn split(self) -> (FramedRead<R, D>, FramedWrite<W, E>) {
        (self.read, self.write)
    }

    /// Returns the framed reader.
    #[inline]
    pub fn read_half(&self) -> &FramedRead<R, D> {
        &self.read
    }

    /// Returns the framed reader mutably.
    #[inline]
    pub fn read_half_mut(&mut self) -> &mut FramedRead<R, D> {
        &mut self.read
    }

    /// Returns the framed writer.
    #[inline]
    pub fn write_half(&self) -> &FramedWrite<W, E> {
        &self.write
    }

    /// Returns the framed writer mutably.
    #[inline]
    pub fn write_half_mut(&mut self) -> &mut FramedWrite<W, E> {
        &mut self.write
    }
}

impl<R, W, D, E> Stream for Framed<R, W, D, E>
where
    R: AsyncRead + 'static,
    D: Decoder,
{
    type Item = Result<D::Item, D::Error>;

    #[inline]
    async fn next(&mut self) -> Option<Self::Item> {
        self.read.next().await
    }
}

impl<R, W, D, E, I> Sink<I> for Framed<R, W, D, E>
where
    W: AsyncWrite + 'static,
    E: Encoder<I>,
{
    type Error = E::Error;

    #[inline]
    async fn send(&mut self, item: I) -> Result<(), Self::Error> {
        self.write.send(item).await
    }

    #[inline]
    async fn feed(&mut self, item: I) -> Result<(), Self::Error> {
        self.write.feed(item).await
    }

    #[inline]
    async fn flush(&mut self) -> Result<(), Self::Error> {
        self.write.flush().await
    }

    #[inline]
    async fn close(&mut self) -> Result<(), Self::Error> {
        self.write.close().await
    }
}

impl<R, W, D: fmt::Debug, E: fmt::Debug> fmt::Debug for Framed<R, W, D, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Framed")
            .field("read", &self.read)
            .field("write", &self.write)
            .finish()
    }
}
