//! Combinators that run several of a stream's futures at once.

use std::{
    collections::VecDeque,
    fmt,
    future::{Future, poll_fn},
    pin::Pin,
    task::{Context, Poll},
};

use super::settle::{Settle, Stash, race_next};
use crate::{driver::helpers::scopes, stream::Stream};

/// A future that runs inside a combinator, or its output once it is done.
enum Task<F: Future> {
    Running(Pin<Box<F>>),
    Done(F::Output),
}

impl<F: Future> Task<F> {
    /// Polls a running future. Its I/O outlives a dropped `next()`, so
    /// settle scopes skip it. Returns `true` once the task is done.
    fn poll(&mut self, cx: &mut Context<'_>) -> bool {
        if let Self::Running(fut) = self
            && let Poll::Ready(output) = scopes::drop_safe(|| fut.as_mut().poll(cx))
        {
            *self = Self::Done(output);
        }
        matches!(self, Self::Done(_))
    }

    fn into_output(self) -> Option<F::Output> {
        match self {
            Self::Done(output) => Some(output),
            Self::Running(_) => None,
        }
    }
}

/// Stream for [`StreamExt::buffered`](crate::stream::StreamExt::buffered).
#[must_use = "streams do nothing unless polled"]
pub struct Buffered<S: Stream>
where
    S::Item: Future,
{
    stream: S,
    limit: usize,
    tasks: VecDeque<Task<S::Item>>,
    stash: Stash<S::Item>,
    settle: Settle,
}

impl<S: Stream> Buffered<S>
where
    S::Item: Future,
{
    pub(super) fn new(stream: S, limit: usize) -> Self {
        assert!(limit > 0, "buffer limit must be greater than zero");
        Self {
            stream,
            limit,
            tasks: VecDeque::with_capacity(limit),
            stash: Stash::Empty,
            settle: Settle::new(),
        }
    }
}

/// Polls every running task. `Ready` once the first task is done.
fn poll_in_order<F: Future>(tasks: &mut VecDeque<Task<F>>, cx: &mut Context<'_>) -> Poll<()> {
    let mut front_done = false;
    for (index, task) in tasks.iter_mut().enumerate() {
        let done = task.poll(cx);
        front_done |= index == 0 && done;
    }
    if front_done { Poll::Ready(()) } else { Poll::Pending }
}

impl<S: Stream> Stream for Buffered<S>
where
    S::Item: Future,
{
    type Item = <S::Item as Future>::Output;

    async fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(Some(fut)) = self.stash.take() {
                self.tasks.push_back(Task::Running(Box::pin(fut)));
            }
            if matches!(self.tasks.front(), Some(Task::Done(_))) {
                return self.tasks.pop_front().and_then(Task::into_output);
            }
            let can_pull = self.tasks.len() < self.limit && !self.stash.is_ended();
            if self.tasks.is_empty() && !can_pull {
                return None;
            }
            let Self {
                stream,
                tasks,
                stash,
                settle,
                ..
            } = self;
            if can_pull {
                race_next(stream, stash, settle, |cx| poll_in_order(tasks, cx)).await;
            } else {
                poll_fn(|cx| poll_in_order(tasks, cx)).await;
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let queued = self.tasks.len() + usize::from(self.stash.has_item());
        let (lower, upper) = if self.stash.is_ended() {
            (0, Some(0))
        } else {
            self.stream.size_hint()
        };
        (
            lower.saturating_add(queued),
            upper.and_then(|upper| upper.checked_add(queued)),
        )
    }
}

/// Stream for [`StreamExt::buffer_unordered`](crate::stream::StreamExt::buffer_unordered).
#[must_use = "streams do nothing unless polled"]
pub struct BufferUnordered<S: Stream>
where
    S::Item: Future,
{
    stream: S,
    limit: usize,
    tasks: Vec<Task<S::Item>>,
    stash: Stash<S::Item>,
    settle: Settle,
}

impl<S: Stream> BufferUnordered<S>
where
    S::Item: Future,
{
    pub(super) fn new(stream: S, limit: usize) -> Self {
        assert!(limit > 0, "buffer limit must be greater than zero");
        Self {
            stream,
            limit,
            tasks: Vec::with_capacity(limit),
            stash: Stash::Empty,
            settle: Settle::new(),
        }
    }
}

/// Polls every running task. `Ready` once any task is done.
fn poll_any<F: Future>(tasks: &mut [Task<F>], cx: &mut Context<'_>) -> Poll<()> {
    let mut any_done = false;
    for task in tasks.iter_mut() {
        any_done |= task.poll(cx);
    }
    if any_done { Poll::Ready(()) } else { Poll::Pending }
}

/// Removes and returns the output of a done task, if any.
fn take_done<F: Future>(tasks: &mut Vec<Task<F>>) -> Option<F::Output> {
    let index = tasks.iter().position(|task| matches!(task, Task::Done(_)))?;
    tasks.swap_remove(index).into_output()
}

impl<S: Stream> Stream for BufferUnordered<S>
where
    S::Item: Future,
{
    type Item = <S::Item as Future>::Output;

    async fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(Some(fut)) = self.stash.take() {
                self.tasks.push(Task::Running(Box::pin(fut)));
            }
            if let Some(output) = take_done(&mut self.tasks) {
                return Some(output);
            }
            let can_pull = self.tasks.len() < self.limit && !self.stash.is_ended();
            if self.tasks.is_empty() && !can_pull {
                return None;
            }
            let Self {
                stream,
                tasks,
                stash,
                settle,
                ..
            } = self;
            if can_pull {
                race_next(stream, stash, settle, |cx| poll_any(tasks, cx)).await;
            } else {
                poll_fn(|cx| poll_any(tasks, cx)).await;
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let queued = self.tasks.len() + usize::from(self.stash.has_item());
        let (lower, upper) = if self.stash.is_ended() {
            (0, Some(0))
        } else {
            self.stream.size_hint()
        };
        (
            lower.saturating_add(queued),
            upper.and_then(|upper| upper.checked_add(queued)),
        )
    }
}

impl<S: Stream + fmt::Debug> fmt::Debug for Buffered<S>
where
    S::Item: Future,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Buffered")
            .field("stream", &self.stream)
            .field("limit", &self.limit)
            .field("queued", &self.tasks.len())
            .finish_non_exhaustive()
    }
}

impl<S: Stream + fmt::Debug> fmt::Debug for BufferUnordered<S>
where
    S::Item: Future,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BufferUnordered")
            .field("stream", &self.stream)
            .field("limit", &self.limit)
            .field("queued", &self.tasks.len())
            .finish_non_exhaustive()
    }
}
