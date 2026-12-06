//! Combinators that transform or filter items one at a time.

use std::{fmt, future::Future};

use super::settle::FutSlot;
use crate::stream::Stream;

/// Stream for [`StreamExt::map`](crate::stream::StreamExt::map).
#[must_use = "streams do nothing unless polled"]
pub struct Map<S, F> {
    stream: S,
    f: F,
}

impl<S, F> Map<S, F> {
    pub(super) fn new(stream: S, f: F) -> Self {
        Self { stream, f }
    }
}

impl<S: Stream, T, F: FnMut(S::Item) -> T> Stream for Map<S, F> {
    type Item = T;

    async fn next(&mut self) -> Option<T> {
        self.stream.next().await.map(&mut self.f)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.stream.size_hint()
    }
}

/// Stream for [`StreamExt::map_while`](crate::stream::StreamExt::map_while).
#[must_use = "streams do nothing unless polled"]
pub struct MapWhile<S, F> {
    stream: S,
    f: F,
    done: bool,
}

impl<S, F> MapWhile<S, F> {
    pub(super) fn new(stream: S, f: F) -> Self {
        Self { stream, f, done: false }
    }
}

impl<S: Stream, T, F: FnMut(S::Item) -> Option<T>> Stream for MapWhile<S, F> {
    type Item = T;

    async fn next(&mut self) -> Option<T> {
        if self.done {
            return None;
        }
        let mapped = self.stream.next().await.and_then(&mut self.f);
        self.done = mapped.is_none();
        mapped
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        if self.done {
            (0, Some(0))
        } else {
            (0, self.stream.size_hint().1)
        }
    }
}

/// Stream for [`StreamExt::then`](crate::stream::StreamExt::then).
#[must_use = "streams do nothing unless polled"]
pub struct Then<S, Fut: Future, F> {
    stream: S,
    f: F,
    pending: FutSlot<Fut>,
}

impl<S, Fut: Future, F> Then<S, Fut, F> {
    pub(super) fn new(stream: S, f: F) -> Self {
        Self {
            stream,
            f,
            pending: FutSlot::new(),
        }
    }
}

impl<S, Fut, F> Stream for Then<S, Fut, F>
where
    S: Stream,
    F: FnMut(S::Item) -> Fut,
    Fut: Future,
{
    type Item = Fut::Output;

    async fn next(&mut self) -> Option<Fut::Output> {
        if !self.pending.is_busy() {
            let item = self.stream.next().await?;
            self.pending.set((self.f)(item));
        }
        Some(self.pending.run().await)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let (lower, upper) = self.stream.size_hint();
        let pending = usize::from(self.pending.is_busy());
        (
            lower.saturating_add(pending),
            upper.and_then(|upper| upper.checked_add(pending)),
        )
    }
}

/// Stream for [`StreamExt::filter`](crate::stream::StreamExt::filter).
#[must_use = "streams do nothing unless polled"]
pub struct Filter<S, F> {
    stream: S,
    f: F,
}

impl<S, F> Filter<S, F> {
    pub(super) fn new(stream: S, f: F) -> Self {
        Self { stream, f }
    }
}

impl<S: Stream, F: FnMut(&S::Item) -> bool> Stream for Filter<S, F> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<S::Item> {
        loop {
            let item = self.stream.next().await?;
            if (self.f)(&item) {
                return Some(item);
            }
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, self.stream.size_hint().1)
    }
}

/// Stream for [`StreamExt::filter_map`](crate::stream::StreamExt::filter_map).
#[must_use = "streams do nothing unless polled"]
pub struct FilterMap<S, F> {
    stream: S,
    f: F,
}

impl<S, F> FilterMap<S, F> {
    pub(super) fn new(stream: S, f: F) -> Self {
        Self { stream, f }
    }
}

impl<S: Stream, T, F: FnMut(S::Item) -> Option<T>> Stream for FilterMap<S, F> {
    type Item = T;

    async fn next(&mut self) -> Option<T> {
        loop {
            if let Some(mapped) = (self.f)(self.stream.next().await?) {
                return Some(mapped);
            }
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, self.stream.size_hint().1)
    }
}

/// Stream for [`StreamExt::enumerate`](crate::stream::StreamExt::enumerate).
#[derive(Debug)]
#[must_use = "streams do nothing unless polled"]
pub struct Enumerate<S> {
    stream: S,
    count: usize,
}

impl<S> Enumerate<S> {
    pub(super) fn new(stream: S) -> Self {
        Self { stream, count: 0 }
    }
}

impl<S: Stream> Stream for Enumerate<S> {
    type Item = (usize, S::Item);

    async fn next(&mut self) -> Option<Self::Item> {
        let item = self.stream.next().await?;
        let index = self.count;
        self.count += 1;
        Some((index, item))
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.stream.size_hint()
    }
}

/// Stream for [`StreamExt::inspect`](crate::stream::StreamExt::inspect).
#[must_use = "streams do nothing unless polled"]
pub struct Inspect<S, F> {
    stream: S,
    f: F,
}

impl<S, F> Inspect<S, F> {
    pub(super) fn new(stream: S, f: F) -> Self {
        Self { stream, f }
    }
}

impl<S: Stream, F: FnMut(&S::Item)> Stream for Inspect<S, F> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<S::Item> {
        let item = self.stream.next().await?;
        (self.f)(&item);
        Some(item)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.stream.size_hint()
    }
}

macro_rules! debug_with_stream {
    ($($ty:ident),*) => {$(
        impl<S: fmt::Debug, F> fmt::Debug for $ty<S, F> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($ty)).field("stream", &self.stream).finish_non_exhaustive()
            }
        }
    )*};
}

debug_with_stream!(Map, MapWhile, Filter, FilterMap, Inspect);

impl<S: fmt::Debug, Fut: Future, F> fmt::Debug for Then<S, Fut, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Then")
            .field("stream", &self.stream)
            .field("pending", &self.pending.is_busy())
            .finish_non_exhaustive()
    }
}
