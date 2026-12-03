//! Framed reader: a decoder driven by completion reads.

use std::{
    fmt,
    future::{Future, poll_fn},
    io, mem,
    pin::Pin,
    task::{Context, Poll, ready},
};

use bytes::BytesMut;

use crate::io::{
    AsyncRead, Stream,
    framed::{
        Decoder,
        read_buf::{self, ReadLimits},
    },
};

type ReadOp<R> = Pin<Box<dyn Future<Output = (R, BytesMut, io::Result<usize>)>>>;

enum ReadState<R> {
    Idle { io: R, buf: BytesMut },
    Reading(ReadOp<R>),
    Poisoned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Ask the decoder before reading: there is new input, or its last call
    /// produced an item and it may have more.
    Decoding,
    /// The decoder has nothing more to give until another read.
    NeedsInput,
    /// The transport reached end of stream; drain through `decode_eof`.
    Draining,
    /// The stream has ended.
    Done,
}

/// Components of a settled [`FramedRead`].
#[derive(Debug)]
pub struct FramedReadParts<R, D> {
    /// Underlying transport.
    pub io: R,
    /// The decoder.
    pub decoder: D,
    /// Bytes read but not yet decoded.
    pub read_buf: BytesMut,
}

/// A [`Stream`] of decoded items read from a completion-based transport.
///
/// It reads into a buffer and calls the [`Decoder`] on it.
///
/// - The buffer moves into each read and comes back with the result, and the
///   read in flight is kept inside the reader. Dropping a `next()` future, or
///   polling the reader from a `select` loop, pauses the read instead of
///   losing it or its bytes.
/// - Retained bytes are capped (16 MiB by default; see
///   [`set_max_buffer_size`](Self::set_max_buffer_size)). A peer that never
///   completes a frame gets an `InvalidData` error instead of unbounded
///   buffering.
/// - On Linux, an empty buffer waits through managed receives, so an idle
///   connection holds no read buffer.
///
/// The stream ends after the transport reports end of stream and the decoder
/// has drained the buffer, or after yielding an error.
pub struct FramedRead<R, D> {
    state: ReadState<R>,
    decoder: D,
    limits: ReadLimits,
    phase: Phase,
}

impl<R, D> FramedRead<R, D> {
    /// Creates a reader that reads 8 KiB at a time.
    pub fn new(io: R, decoder: D) -> Self {
        Self::with_capacity(io, decoder, read_buf::DEFAULT_CAPACITY)
    }

    /// Creates a reader that reads `capacity` bytes at a time.
    ///
    /// # Panics
    ///
    /// Panics if `capacity` is zero.
    pub fn with_capacity(io: R, decoder: D, capacity: usize) -> Self {
        assert!(capacity > 0, "read capacity must be nonzero");
        Self {
            state: ReadState::Idle {
                io,
                buf: BytesMut::new(),
            },
            decoder,
            limits: ReadLimits {
                capacity,
                ..ReadLimits::default()
            },
            phase: Phase::NeedsInput,
        }
    }

    /// Rebuilds a reader from parts, keeping their unread bytes. The decoder
    /// is asked for an item before the first read.
    pub fn from_parts(parts: FramedReadParts<R, D>) -> Self {
        let mut reader = Self::new(parts.io, parts.decoder);
        if let ReadState::Idle { buf, .. } = &mut reader.state {
            *buf = parts.read_buf;
        }
        // The parts may carry unread bytes, or a decoder that holds items.
        reader.phase = Phase::Decoding;
        reader
    }

    /// Returns the ceiling on retained, undecoded bytes.
    #[inline]
    pub fn max_buffer_size(&self) -> usize {
        self.limits.max_buffer
    }

    /// Sets the ceiling on retained, undecoded bytes. A read that would
    /// exceed it fails with `InvalidData`.
    ///
    /// # Panics
    ///
    /// Panics if `max` is zero.
    pub fn set_max_buffer_size(&mut self, max: usize) {
        assert!(max > 0, "read buffer limit must be nonzero");
        self.limits.max_buffer = max;
    }

    /// Returns the decoder.
    #[inline]
    pub fn decoder(&self) -> &D {
        &self.decoder
    }

    /// Returns the decoder mutably.
    #[inline]
    pub fn decoder_mut(&mut self) -> &mut D {
        &mut self.decoder
    }

    /// Returns `true` while a read is in flight.
    #[inline]
    pub fn is_reading(&self) -> bool {
        matches!(self.state, ReadState::Reading(_))
    }

    /// Returns the transport, or `None` while a read is in flight.
    pub fn get_ref(&self) -> Option<&R> {
        match &self.state {
            ReadState::Idle { io, .. } => Some(io),
            _ => None,
        }
    }

    /// Returns the transport mutably, or `None` while a read is in flight.
    pub fn get_mut(&mut self) -> Option<&mut R> {
        match &mut self.state {
            ReadState::Idle { io, .. } => Some(io),
            _ => None,
        }
    }

    /// Returns the undecoded bytes, or `None` while a read is in flight.
    pub fn read_buffer(&self) -> Option<&BytesMut> {
        match &self.state {
            ReadState::Idle { buf, .. } => Some(buf),
            _ => None,
        }
    }

    /// Returns the undecoded bytes mutably, or `None` while a read is in
    /// flight.
    pub fn read_buffer_mut(&mut self) -> Option<&mut BytesMut> {
        match &mut self.state {
            ReadState::Idle { buf, .. } => {
                // The caller may add bytes, so ask the decoder before reading.
                if self.phase == Phase::NeedsInput {
                    self.phase = Phase::Decoding;
                }
                Some(buf)
            }
            _ => None,
        }
    }

    /// Decomposes the reader if no read is in flight.
    ///
    /// # Errors
    ///
    /// Returns the reader unchanged while a read is in flight; use
    /// [`into_parts`](Self::into_parts) to wait for it.
    pub fn try_into_parts(self) -> Result<FramedReadParts<R, D>, Self> {
        match self.state {
            ReadState::Idle { io, buf } => Ok(FramedReadParts {
                io,
                decoder: self.decoder,
                read_buf: buf,
            }),
            state => Err(Self { state, ..self }),
        }
    }

    /// Waits for any in-flight read to finish, then decomposes the reader.
    /// Bytes that read received stay in the returned buffer.
    ///
    /// The second value is the settled read's result, or `Ok(())` when none
    /// was in flight.
    pub async fn into_parts(mut self) -> (FramedReadParts<R, D>, io::Result<()>) {
        let result = match mem::replace(&mut self.state, ReadState::Poisoned) {
            ReadState::Reading(read) => {
                let (io, buf, result) = read.await;
                self.state = ReadState::Idle { io, buf };
                result.map(drop)
            }
            state => {
                self.state = state;
                Ok(())
            }
        };
        let parts = self.try_into_parts().ok().expect("reader settled before decomposing");
        (parts, result)
    }
}

impl<R: AsyncRead + 'static, D: Decoder> FramedRead<R, D> {
    fn poll_item(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<D::Item, D::Error>>> {
        loop {
            if let ReadState::Reading(read) = &mut self.state {
                let (io, buf, result) = ready!(read.as_mut().poll(cx));
                self.state = ReadState::Idle { io, buf };
                match result {
                    Ok(0) => self.phase = Phase::Draining,
                    Ok(_) => self.phase = Phase::Decoding,
                    Err(error) => return self.fail(error.into()),
                }
            }
            let ReadState::Idle { buf, .. } = &mut self.state else {
                unreachable!("framed reader left in a poisoned state");
            };

            match self.phase {
                // A decoder that produces an item stays in this phase,
                // so it is asked again even with the buffer empty:
                // it may hold items of its own, such as messages inflated from
                // one compressed frame.
                Phase::Decoding => match self.decoder.decode(buf) {
                    Ok(Some(item)) => return Poll::Ready(Some(Ok(item))),
                    Ok(None) => self.phase = Phase::NeedsInput,
                    Err(error) => return self.fail(error),
                },
                Phase::NeedsInput => self.start_read(),
                Phase::Draining => {
                    return match self.decoder.decode_eof(buf) {
                        Ok(Some(item)) => Poll::Ready(Some(Ok(item))),
                        Ok(None) => {
                            self.phase = Phase::Done;
                            Poll::Ready(None)
                        }
                        Err(error) => self.fail(error),
                    };
                }
                Phase::Done => return Poll::Ready(None),
            }
        }
    }

    fn start_read(&mut self) {
        let ReadState::Idle { mut io, buf } = mem::replace(&mut self.state, ReadState::Poisoned) else {
            unreachable!("framed reader started a read while one was in flight");
        };
        let limits = self.limits;
        self.state = ReadState::Reading(Box::pin(async move {
            let (result, buf) = read_buf::fill(&mut io, buf, limits).await;
            (io, buf, result)
        }));
    }

    fn fail<T>(&mut self, error: D::Error) -> Poll<Option<Result<T, D::Error>>> {
        self.phase = Phase::Done;
        Poll::Ready(Some(Err(error)))
    }
}

impl<R: AsyncRead + 'static, D: Decoder> Stream for FramedRead<R, D> {
    type Item = Result<D::Item, D::Error>;

    /// Reads and decodes the next item. Dropping this future before it
    /// completes keeps the read in flight for the next call.
    async fn next(&mut self) -> Option<Self::Item> {
        poll_fn(|cx| self.poll_item(cx)).await
    }
}

impl<R, D: fmt::Debug> fmt::Debug for FramedRead<R, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FramedRead")
            .field("decoder", &self.decoder)
            .field("reading", &self.is_reading())
            .field("finished", &(self.phase == Phase::Done))
            .finish_non_exhaustive()
    }
}
