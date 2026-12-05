//! Scripted readers and writers for testing buffered adapters.
//!
//! Each I/O object replays a list of steps, so a test can produce short
//! reads and writes, errors, zero-byte results and suspended operations in a
//! fixed order. Both are `'static` so they can be moved into adapters that own
//! their inner stream; writers record their output in a shared handle.

#![allow(dead_code)]

use std::{
    cell::RefCell,
    collections::VecDeque,
    future::Future,
    io,
    pin::{Pin, pin},
    rc::Rc,
    task::{Context, Poll, Waker},
};

use karmaio::{
    buf::{BufResult, IoBuf, IoBufMut},
    io::{AsyncRead, AsyncWrite},
};

/// One step of a [`ScriptedReader`].
#[derive(Debug)]
pub enum ReadStep {
    /// Delivers up to these bytes; any the buffer cannot hold stay queued.
    Data(&'static [u8]),
    /// Fails one read with this error kind.
    Error(io::ErrorKind),
    /// Suspends the read once before moving on to the next step.
    Yield,
}

/// A reader that replays [`ReadStep`]s and reports end of stream once they
/// run out.
pub struct ScriptedReader {
    steps: VecDeque<ReadStep>,
}

impl ScriptedReader {
    pub fn new(steps: impl IntoIterator<Item = ReadStep>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
        }
    }
}

impl AsyncRead for ScriptedReader {
    async fn read<B: IoBufMut>(&mut self, mut buf: B) -> BufResult<usize, B> {
        loop {
            match self.steps.pop_front() {
                None => {
                    // Safety: reporting zero bytes initializes nothing.
                    unsafe { buf.set_len(0) };
                    return BufResult(Ok(0), buf);
                }
                Some(ReadStep::Yield) => yield_once().await,
                Some(ReadStep::Error(kind)) => return BufResult(Err(kind.into()), buf),
                Some(ReadStep::Data(bytes)) => {
                    let target = buf.as_uninit();
                    let len = bytes.len().min(target.len());
                    for (slot, byte) in target.iter_mut().zip(&bytes[..len]) {
                        slot.write(*byte);
                    }
                    if len < bytes.len() {
                        self.steps.push_front(ReadStep::Data(&bytes[len..]));
                    }
                    // Safety: the first `len` bytes were written above.
                    unsafe { buf.set_len(len) };
                    return BufResult(Ok(len), buf);
                }
            }
        }
    }
}

/// One step of a [`ScriptedWriter`].
#[derive(Debug)]
pub enum WriteStep {
    /// Accepts at most this many bytes in one write.
    Accept(usize),
    /// Fails one write with this error kind.
    Error(io::ErrorKind),
    /// Reports a successful write of zero bytes.
    Zero,
    /// Suspends the write once before moving on to the next step.
    Yield,
}

/// A writer that replays [`WriteStep`]s and accepts everything once they run
/// out. Accepted bytes are visible through [`ScriptedWriter::output`].
pub struct ScriptedWriter {
    steps: VecDeque<WriteStep>,
    output: Rc<RefCell<Vec<u8>>>,
    flushes: Rc<RefCell<usize>>,
}

impl ScriptedWriter {
    pub fn new(steps: impl IntoIterator<Item = WriteStep>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            output: Rc::default(),
            flushes: Rc::default(),
        }
    }

    /// Returns a handle to the bytes accepted so far.
    pub fn output(&self) -> Rc<RefCell<Vec<u8>>> {
        Rc::clone(&self.output)
    }

    /// Returns a handle to the number of completed flushes.
    pub fn flushes(&self) -> Rc<RefCell<usize>> {
        Rc::clone(&self.flushes)
    }
}

impl AsyncWrite for ScriptedWriter {
    async fn write<B: IoBuf>(&mut self, buf: B) -> BufResult<usize, B> {
        loop {
            let limit = match self.steps.pop_front() {
                None => usize::MAX,
                Some(WriteStep::Yield) => {
                    yield_once().await;
                    continue;
                }
                Some(WriteStep::Error(kind)) => return BufResult(Err(kind.into()), buf),
                Some(WriteStep::Zero) => return BufResult(Ok(0), buf),
                Some(WriteStep::Accept(limit)) => limit,
            };
            let len = limit.min(buf.as_init().len());
            self.output.borrow_mut().extend_from_slice(&buf.as_init()[..len]);
            return BufResult(Ok(len), buf);
        }
    }

    async fn flush(&mut self) -> io::Result<()> {
        *self.flushes.borrow_mut() += 1;
        Ok(())
    }

    async fn shutdown(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Suspends the current task once, waking it immediately.
pub async fn yield_once() {
    let mut yielded = false;
    std::future::poll_fn(|cx| {
        if yielded {
            Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await
}

/// Polls `future` once and drops it, returning its output if it finished.
///
/// Used to abandon an operation part-way, as a `select!` or timeout would.
pub fn poll_once_then_drop<F: Future>(future: F) -> Option<F::Output> {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    match Pin::as_mut(&mut future).poll(&mut context) {
        Poll::Ready(output) => Some(output),
        Poll::Pending => None,
    }
}
