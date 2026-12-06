//! Combinators that interleave several streams.

use std::{
    fmt,
    future::Future,
    pin::{Pin, pin},
};

use super::settle::{Racer, Settle, Stash, race_all};
use crate::stream::Stream;

/// Stream for [`StreamExt::merge`](crate::stream::StreamExt::merge).
#[must_use = "streams do nothing unless polled"]
pub struct Merge<A: Stream, B> {
    a: A,
    b: B,
    a_stash: Stash<A::Item>,
    b_stash: Stash<A::Item>,
    a_settle: Settle,
    b_settle: Settle,
    b_first: bool,
}

impl<A: Stream, B> Merge<A, B> {
    pub(super) fn new(a: A, b: B) -> Self {
        Self {
            a,
            b,
            a_stash: Stash::Empty,
            b_stash: Stash::Empty,
            a_settle: Settle::new(),
            b_settle: Settle::new(),
            b_first: false,
        }
    }

    /// Takes a held item, alternating which stream goes first.
    fn take_held(&mut self) -> Option<A::Item> {
        let b_first = self.b_first;
        let (first, second) = if b_first {
            (&mut self.b_stash, &mut self.a_stash)
        } else {
            (&mut self.a_stash, &mut self.b_stash)
        };
        let (item, from_first) = match (first.has_item(), second.has_item()) {
            (true, _) => (first.take().flatten(), true),
            (false, true) => (second.take().flatten(), false),
            (false, false) => return None,
        };
        // The stream after the one that yielded goes first next time.
        self.b_first = b_first != from_first;
        item
    }
}

impl<A: Stream, B: Stream<Item = A::Item>> Stream for Merge<A, B> {
    type Item = A::Item;

    async fn next(&mut self) -> Option<A::Item> {
        if let Some(item) = self.take_held() {
            return Some(item);
        }
        if self.a_stash.is_ended() && self.b_stash.is_ended() {
            return None;
        }
        {
            let Self {
                a,
                b,
                a_stash,
                b_stash,
                a_settle,
                b_settle,
                b_first,
            } = self;
            let mut a_next = pin!(a_stash.is_empty().then(|| a.next()));
            let mut b_next = pin!(b_stash.is_empty().then(|| b.next()));
            let mut racers = Vec::with_capacity(2);
            if let Some(next) = a_next.as_mut().as_pin_mut() {
                let next: Pin<&mut dyn Future<Output = Option<A::Item>>> = next;
                racers.push(Racer::new(next, a_stash, a_settle));
            }
            if let Some(next) = b_next.as_mut().as_pin_mut() {
                let next: Pin<&mut dyn Future<Output = Option<A::Item>>> = next;
                racers.push(Racer::new(next, b_stash, b_settle));
            }
            if *b_first {
                racers.reverse();
            }
            race_all(&mut racers).await;
        }
        self.take_held()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let side = |stash: &Stash<A::Item>, (lower, upper): (usize, Option<usize>)| {
            if stash.is_ended() {
                (0, Some(0))
            } else {
                let held = usize::from(stash.has_item());
                (lower.saturating_add(held), upper.and_then(|n| n.checked_add(held)))
            }
        };
        let (a_lower, a_upper) = side(&self.a_stash, self.a.size_hint());
        let (b_lower, b_upper) = side(&self.b_stash, self.b.size_hint());
        (
            a_lower.saturating_add(b_lower),
            a_upper.zip(b_upper).and_then(|(a, b)| a.checked_add(b)),
        )
    }
}

/// Stream for [`select_all`]: yields the items of a set of streams as they
/// arrive.
///
/// A stream is removed from the set when it ends. The set ends when it is
/// empty, so pushing a stream after that starts it again.
#[must_use = "streams do nothing unless polled"]
pub struct SelectAll<S: Stream> {
    entries: Vec<Entry<S>>,
    start: usize,
}

struct Entry<S: Stream> {
    stream: S,
    stash: Stash<S::Item>,
    settle: Settle,
}

/// Merges a set of streams of the same type into one that yields their items
/// as they arrive. No stream is polled first every time.
///
/// Each `next()` races the streams; see the
/// [module docs](super#combinators-that-race-next).
pub fn select_all<I>(streams: I) -> SelectAll<I::Item>
where
    I: IntoIterator,
    I::Item: Stream,
{
    let mut set = SelectAll::new();
    set.extend(streams);
    set
}

impl<S: Stream> SelectAll<S> {
    /// Creates an empty set.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            start: 0,
        }
    }

    /// Adds a stream to the set.
    pub fn push(&mut self, stream: S) {
        self.entries.push(Entry {
            stream,
            stash: Stash::Empty,
            settle: Settle::new(),
        });
    }

    /// Returns the number of streams in the set.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if the set holds no streams.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Iterates over the streams in the set.
    pub fn iter(&self) -> impl Iterator<Item = &S> {
        self.entries.iter().map(|entry| &entry.stream)
    }

    /// Iterates mutably over the streams in the set.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut S> {
        self.entries.iter_mut().map(|entry| &mut entry.stream)
    }

    /// Returns the streams in the set. Items held after a race are dropped.
    pub fn into_inner(self) -> Vec<S> {
        self.entries.into_iter().map(|entry| entry.stream).collect()
    }

    /// Takes a held item in rotation, and removes ended streams.
    fn take_held(&mut self) -> Option<S::Item> {
        let len = self.entries.len();
        let mut found = None;
        for offset in 0..len {
            let index = (self.start + offset) % len;
            if self.entries[index].stash.has_item() {
                found = self.entries[index].stash.take().flatten();
                self.start = index + 1;
                break;
            }
        }
        self.entries.retain(|entry| !entry.stash.is_ended());
        if self.start >= self.entries.len() {
            self.start = 0;
        }
        found
    }
}

impl<S: Stream> Default for SelectAll<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: Stream> Extend<S> for SelectAll<S> {
    fn extend<I: IntoIterator<Item = S>>(&mut self, streams: I) {
        for stream in streams {
            self.push(stream);
        }
    }
}

impl<S: Stream> FromIterator<S> for SelectAll<S> {
    fn from_iter<I: IntoIterator<Item = S>>(streams: I) -> Self {
        select_all(streams)
    }
}

impl<S: Stream> Stream for SelectAll<S> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<S::Item> {
        if let Some(item) = self.take_held() {
            return Some(item);
        }
        if self.entries.is_empty() {
            return None;
        }
        {
            let mut parts: Vec<_> = self
                .entries
                .iter_mut()
                .map(|entry| {
                    (
                        entry.stash.is_empty().then(|| entry.stream.next()),
                        &mut entry.stash,
                        &mut entry.settle,
                    )
                })
                .collect();
            let mut racers = Vec::with_capacity(parts.len());
            for (next, stash, settle) in &mut parts {
                // Safety: `parts` is neither resized nor moved until it is
                // dropped at the end of this block, so each future stays at its
                // address until it is dropped in place.
                let next = unsafe { Pin::new_unchecked(next) };
                if let Some(next) = next.as_pin_mut() {
                    let next: Pin<&mut dyn Future<Output = Option<S::Item>>> = next;
                    racers.push(Racer::new(next, stash, settle));
                }
            }
            let start = self.start.min(racers.len().saturating_sub(1));
            racers.rotate_left(start);
            race_all(&mut racers).await;
        }
        self.take_held()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let mut lower = 0usize;
        let mut upper = Some(0usize);
        for entry in &self.entries {
            let held = usize::from(entry.stash.has_item());
            let (l, u) = entry.stream.size_hint();
            lower = lower.saturating_add(l.saturating_add(held));
            upper = upper.zip(u).and_then(|(a, b)| a.checked_add(b)?.checked_add(held));
        }
        (lower, upper)
    }
}

impl<A: Stream + fmt::Debug, B: fmt::Debug> fmt::Debug for Merge<A, B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Merge")
            .field("a", &self.a)
            .field("b", &self.b)
            .finish_non_exhaustive()
    }
}

impl<S: Stream + fmt::Debug> fmt::Debug for SelectAll<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}
