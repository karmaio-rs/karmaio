//! Combinators that limit, extend or look ahead in a stream.

use std::{fmt, future::Future, pin::Pin};

use super::settle::{Settle, Stash, race_next};
use crate::{driver::helpers::scopes, stream::Stream};

/// Stream for [`StreamExt::take`](crate::stream::StreamExt::take).
#[derive(Debug)]
#[must_use = "streams do nothing unless polled"]
pub struct Take<S> {
    stream: S,
    remaining: usize,
}

impl<S> Take<S> {
    pub(super) fn new(stream: S, remaining: usize) -> Self {
        Self { stream, remaining }
    }
}

impl<S: Stream> Stream for Take<S> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<S::Item> {
        if self.remaining == 0 {
            return None;
        }
        let item = self.stream.next().await;
        self.remaining = if item.is_some() { self.remaining - 1 } else { 0 };
        item
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.remaining == 0 {
            return (0, Some(0));
        }
        let (lower, upper) = self.stream.size_hint();
        (
            lower.min(self.remaining),
            Some(upper.map_or(self.remaining, |upper| upper.min(self.remaining))),
        )
    }
}

/// Stream for [`StreamExt::skip`](crate::stream::StreamExt::skip).
#[derive(Debug)]
#[must_use = "streams do nothing unless polled"]
pub struct Skip<S> {
    stream: S,
    remaining: usize,
}

impl<S> Skip<S> {
    pub(super) fn new(stream: S, remaining: usize) -> Self {
        Self { stream, remaining }
    }
}

impl<S: Stream> Stream for Skip<S> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<S::Item> {
        while self.remaining > 0 {
            self.stream.next().await?;
            self.remaining -= 1;
        }
        self.stream.next().await
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (lower, upper) = self.stream.size_hint();
        (
            lower.saturating_sub(self.remaining),
            upper.map(|upper| upper.saturating_sub(self.remaining)),
        )
    }
}

/// Stream for [`StreamExt::take_while`](crate::stream::StreamExt::take_while).
#[must_use = "streams do nothing unless polled"]
pub struct TakeWhile<S, F> {
    stream: S,
    f: F,
    done: bool,
}

impl<S, F> TakeWhile<S, F> {
    pub(super) fn new(stream: S, f: F) -> Self {
        Self { stream, f, done: false }
    }
}

impl<S: Stream, F: FnMut(&S::Item) -> bool> Stream for TakeWhile<S, F> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<S::Item> {
        if self.done {
            return None;
        }
        let item = self.stream.next().await.filter(&mut self.f);
        self.done = item.is_none();
        item
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.done {
            (0, Some(0))
        } else {
            (0, self.stream.size_hint().1)
        }
    }
}

/// Stream for [`StreamExt::skip_while`](crate::stream::StreamExt::skip_while).
#[must_use = "streams do nothing unless polled"]
pub struct SkipWhile<S, F> {
    stream: S,
    f: F,
    skipping: bool,
}

impl<S, F> SkipWhile<S, F> {
    pub(super) fn new(stream: S, f: F) -> Self {
        Self {
            stream,
            f,
            skipping: true,
        }
    }
}

impl<S: Stream, F: FnMut(&S::Item) -> bool> Stream for SkipWhile<S, F> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<S::Item> {
        while self.skipping {
            let item = self.stream.next().await?;
            if !(self.f)(&item) {
                self.skipping = false;
                return Some(item);
            }
        }
        self.stream.next().await
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.skipping {
            (0, self.stream.size_hint().1)
        } else {
            self.stream.size_hint()
        }
    }
}

/// Stream for [`StreamExt::take_until`](crate::stream::StreamExt::take_until).
#[must_use = "streams do nothing unless polled"]
pub struct TakeUntil<S: Stream, F> {
    stream: S,
    until: Option<Pin<Box<F>>>,
    stash: Stash<S::Item>,
    settle: Settle,
}

impl<S: Stream, F> TakeUntil<S, F> {
    pub(super) fn new(stream: S, until: F) -> Self {
        Self {
            stream,
            until: Some(Box::pin(until)),
            stash: Stash::Empty,
            settle: Settle::new(),
        }
    }

    /// Returns `true` once the stop future has completed.
    pub fn is_stopped(&self) -> bool {
        self.until.is_none()
    }
}

impl<S: Stream, F: Future> Stream for TakeUntil<S, F> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<S::Item> {
        if let Some(item) = self.stash.take() {
            return item;
        }
        let Some(until) = &mut self.until else {
            return None;
        };
        // The stop future lives in the combinator and outlives a dropped
        // `next()`, so settle scopes skip its I/O.
        let stopped = race_next(&mut self.stream, &mut self.stash, &mut self.settle, |cx| {
            scopes::drop_safe(|| until.as_mut().poll(cx))
        })
        .await;
        if stopped.is_some() {
            self.until = None;
            // Anything settled after the stop is the last item.
            return match self.stash.take() {
                Some(Some(item)) => Some(item),
                _ => None,
            };
        }
        self.stash.take().flatten()
    }
}

/// Stream for [`StreamExt::fuse`](crate::stream::StreamExt::fuse).
#[derive(Debug)]
#[must_use = "streams do nothing unless polled"]
pub struct Fuse<S> {
    stream: S,
    done: bool,
}

impl<S> Fuse<S> {
    pub(super) fn new(stream: S) -> Self {
        Self { stream, done: false }
    }

    /// Returns `true` once the stream has ended.
    pub fn is_done(&self) -> bool {
        self.done
    }
}

impl<S: Stream> Stream for Fuse<S> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<S::Item> {
        if self.done {
            return None;
        }
        let item = self.stream.next().await;
        self.done = item.is_none();
        item
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.done {
            (0, Some(0))
        } else {
            self.stream.size_hint()
        }
    }
}

/// Stream for [`StreamExt::chain`](crate::stream::StreamExt::chain).
#[derive(Debug)]
#[must_use = "streams do nothing unless polled"]
pub struct Chain<A, B> {
    first: A,
    second: B,
    first_done: bool,
}

impl<A, B> Chain<A, B> {
    pub(super) fn new(first: A, second: B) -> Self {
        Self {
            first,
            second,
            first_done: false,
        }
    }
}

impl<A: Stream, B: Stream<Item = A::Item>> Stream for Chain<A, B> {
    type Item = A::Item;

    async fn next(&mut self) -> Option<A::Item> {
        if !self.first_done {
            if let Some(item) = self.first.next().await {
                return Some(item);
            }
            self.first_done = true;
        }
        self.second.next().await
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (lower, upper) = self.second.size_hint();
        if self.first_done {
            return (lower, upper);
        }
        let (first_lower, first_upper) = self.first.size_hint();
        (
            first_lower.saturating_add(lower),
            first_upper.zip(upper).and_then(|(a, b)| a.checked_add(b)),
        )
    }
}

/// Stream for [`StreamExt::peekable`](crate::stream::StreamExt::peekable).
#[must_use = "streams do nothing unless polled"]
pub struct Peekable<S: Stream> {
    stream: S,
    peeked: Option<Option<S::Item>>,
}

impl<S: Stream> Peekable<S> {
    pub(super) fn new(stream: S) -> Self {
        Self { stream, peeked: None }
    }

    /// Returns a reference to the next item without taking it, or `None` if
    /// the stream has ended.
    pub async fn peek(&mut self) -> Option<&S::Item> {
        if self.peeked.is_none() {
            self.peeked = Some(self.stream.next().await);
        }
        self.peeked.as_ref().and_then(Option::as_ref)
    }

    /// Takes the next item only if `f` returns `true` for it. Otherwise the
    /// item stays as the next one.
    pub async fn next_if(&mut self, f: impl FnOnce(&S::Item) -> bool) -> Option<S::Item> {
        match self.peek().await {
            Some(item) if f(item) => self.peeked.take().flatten(),
            _ => None,
        }
    }
}

impl<S: Stream> Stream for Peekable<S> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<S::Item> {
        match self.peeked.take() {
            Some(item) => item,
            None => self.stream.next().await,
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let peeked = match &self.peeked {
            Some(None) => return (0, Some(0)),
            Some(Some(_)) => 1,
            None => 0,
        };
        let (lower, upper) = self.stream.size_hint();
        (
            lower.saturating_add(peeked),
            upper.and_then(|upper| upper.checked_add(peeked)),
        )
    }
}

impl<S: fmt::Debug, F> fmt::Debug for TakeWhile<S, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TakeWhile")
            .field("stream", &self.stream)
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

impl<S: fmt::Debug, F> fmt::Debug for SkipWhile<S, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SkipWhile")
            .field("stream", &self.stream)
            .field("skipping", &self.skipping)
            .finish_non_exhaustive()
    }
}

impl<S: Stream + fmt::Debug, F> fmt::Debug for TakeUntil<S, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TakeUntil")
            .field("stream", &self.stream)
            .field("stopped", &self.is_stopped())
            .finish_non_exhaustive()
    }
}

impl<S: Stream + fmt::Debug> fmt::Debug for Peekable<S>
where
    S::Item: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Peekable")
            .field("stream", &self.stream)
            .field("peeked", &self.peeked)
            .finish()
    }
}
