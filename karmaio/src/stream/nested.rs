//! Combinators that combine items or streams.

use std::{fmt, future::poll_fn, pin::pin, task::Poll};

use super::settle::Stash;
use crate::stream::Stream;

/// Stream for [`StreamExt::flatten`](crate::stream::StreamExt::flatten).
#[must_use = "streams do nothing unless polled"]
pub struct Flatten<S: Stream> {
    stream: S,
    current: Option<S::Item>,
}

impl<S: Stream> Flatten<S> {
    pub(super) fn new(stream: S) -> Self {
        Self { stream, current: None }
    }
}

impl<S: Stream> Stream for Flatten<S>
where
    S::Item: Stream,
{
    type Item = <S::Item as Stream>::Item;

    async fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(current) = &mut self.current {
                if let Some(item) = current.next().await {
                    return Some(item);
                }
                self.current = None;
            }
            self.current = Some(self.stream.next().await?);
        }
    }
}

/// Stream for [`StreamExt::flat_map`](crate::stream::StreamExt::flat_map).
#[must_use = "streams do nothing unless polled"]
pub struct FlatMap<S, U, F> {
    stream: S,
    f: F,
    current: Option<U>,
}

impl<S, U, F> FlatMap<S, U, F> {
    pub(super) fn new(stream: S, f: F) -> Self {
        Self {
            stream,
            f,
            current: None,
        }
    }
}

impl<S, U, F> Stream for FlatMap<S, U, F>
where
    S: Stream,
    U: Stream,
    F: FnMut(S::Item) -> U,
{
    type Item = U::Item;

    async fn next(&mut self) -> Option<U::Item> {
        loop {
            if let Some(current) = &mut self.current {
                if let Some(item) = current.next().await {
                    return Some(item);
                }
                self.current = None;
            }
            self.current = Some((self.f)(self.stream.next().await?));
        }
    }
}

/// Stream for [`StreamExt::chunks`](crate::stream::StreamExt::chunks).
#[must_use = "streams do nothing unless polled"]
pub struct Chunks<S: Stream> {
    stream: S,
    chunk: Vec<S::Item>,
    size: usize,
    done: bool,
}

impl<S: Stream> Chunks<S> {
    pub(super) fn new(stream: S, size: usize) -> Self {
        assert!(size > 0, "chunk size must be greater than zero");
        Self {
            stream,
            chunk: Vec::with_capacity(size),
            size,
            done: false,
        }
    }
}

impl<S: Stream> Stream for Chunks<S> {
    type Item = Vec<S::Item>;

    async fn next(&mut self) -> Option<Vec<S::Item>> {
        while !self.done && self.chunk.len() < self.size {
            match self.stream.next().await {
                Some(item) => self.chunk.push(item),
                None => self.done = true,
            }
        }
        if self.chunk.is_empty() {
            return None;
        }
        Some(std::mem::replace(&mut self.chunk, Vec::with_capacity(self.size)))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let buffered = self.chunk.len();
        let (lower, upper) = if self.done {
            (0, Some(0))
        } else {
            self.stream.size_hint()
        };
        let chunks = |n: usize| n.div_ceil(self.size);
        (
            chunks(lower.saturating_add(buffered)),
            upper.and_then(|upper| upper.checked_add(buffered)).map(chunks),
        )
    }
}

/// Stream for [`StreamExt::zip`](crate::stream::StreamExt::zip).
#[must_use = "streams do nothing unless polled"]
pub struct Zip<A: Stream, B: Stream> {
    a: A,
    b: B,
    a_item: Stash<A::Item>,
    b_item: Stash<B::Item>,
}

impl<A: Stream, B: Stream> Zip<A, B> {
    pub(super) fn new(a: A, b: B) -> Self {
        Self {
            a,
            b,
            a_item: Stash::Empty,
            b_item: Stash::Empty,
        }
    }
}

impl<A: Stream, B: Stream> Stream for Zip<A, B> {
    type Item = (A::Item, B::Item);

    async fn next(&mut self) -> Option<Self::Item> {
        let Self { a, b, a_item, b_item } = self;
        if a_item.is_ended() || b_item.is_ended() {
            return None;
        }
        let mut a_next = pin!(a_item.is_empty().then(|| a.next()));
        let mut b_next = pin!(b_item.is_empty().then(|| b.next()));
        poll_fn(|cx| {
            if let Some(next) = a_next.as_mut().as_pin_mut()
                && let Poll::Ready(item) = next.poll(cx)
            {
                a_item.put(item);
                a_next.set(None);
            }
            if let Some(next) = b_next.as_mut().as_pin_mut()
                && let Poll::Ready(item) = next.poll(cx)
            {
                b_item.put(item);
                b_next.set(None);
            }
            if a_item.is_ended() || b_item.is_ended() {
                return Poll::Ready(None);
            }
            if !(a_item.has_item() && b_item.has_item()) {
                return Poll::Pending;
            }
            match (a_item.take(), b_item.take()) {
                (Some(Some(a)), Some(Some(b))) => Poll::Ready(Some((a, b))),
                _ => unreachable!("both sides hold items"),
            }
        })
        .await
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let held = |held: bool| usize::from(held);
        let (a_lower, a_upper) = self.a.size_hint();
        let (b_lower, b_upper) = self.b.size_hint();
        let a_held = held(self.a_item.has_item());
        let b_held = held(self.b_item.has_item());
        let lower = a_lower.saturating_add(a_held).min(b_lower.saturating_add(b_held));
        let upper = match (
            a_upper.and_then(|n| n.checked_add(a_held)),
            b_upper.and_then(|n| n.checked_add(b_held)),
        ) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        (lower, upper)
    }
}

impl<S: Stream + fmt::Debug> fmt::Debug for Flatten<S>
where
    S::Item: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Flatten")
            .field("stream", &self.stream)
            .field("current", &self.current)
            .finish()
    }
}

impl<S: fmt::Debug, U: fmt::Debug, F> fmt::Debug for FlatMap<S, U, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlatMap")
            .field("stream", &self.stream)
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

impl<S: Stream + fmt::Debug> fmt::Debug for Chunks<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chunks")
            .field("stream", &self.stream)
            .field("buffered", &self.chunk.len())
            .field("size", &self.size)
            .finish()
    }
}

impl<A: Stream + fmt::Debug, B: Stream + fmt::Debug> fmt::Debug for Zip<A, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Zip")
            .field("a", &self.a)
            .field("b", &self.b)
            .finish_non_exhaustive()
    }
}
