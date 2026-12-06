//! Combinators driven by timers.

use std::{fmt, pin::pin, time::Duration};

use super::settle::{Settle, Stash, race_next};
use crate::{
    stream::Stream,
    time::{Elapsed, Instant, sleep_until},
};

/// Stream for [`StreamExt::throttle`](crate::stream::StreamExt::throttle).
#[derive(Debug)]
#[must_use = "streams do nothing unless polled"]
pub struct Throttle<S> {
    stream: S,
    duration: Duration,
    next_at: Option<Instant>,
}

impl<S> Throttle<S> {
    pub(super) fn new(stream: S, duration: Duration) -> Self {
        Self {
            stream,
            duration,
            next_at: None,
        }
    }
}

impl<S: Stream> Stream for Throttle<S> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<S::Item> {
        if let Some(next_at) = self.next_at {
            sleep_until(next_at).await;
            self.next_at = None;
        }
        let item = self.stream.next().await?;
        self.next_at = Some(Instant::now() + self.duration);
        Some(item)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.stream.size_hint()
    }
}

/// Stream for [`StreamExt::timeout`](crate::stream::StreamExt::timeout).
#[must_use = "streams do nothing unless polled"]
pub struct Timeout<S: Stream> {
    stream: S,
    duration: Duration,
    stash: Stash<S::Item>,
    settle: Settle,
}

impl<S: Stream> Timeout<S> {
    pub(super) fn new(stream: S, duration: Duration) -> Self {
        Self {
            stream,
            duration,
            stash: Stash::Empty,
            settle: Settle::new(),
        }
    }
}

impl<S: Stream> Stream for Timeout<S> {
    type Item = Result<S::Item, Elapsed>;

    async fn next(&mut self) -> Option<Self::Item> {
        if let Some(item) = self.stash.take() {
            return item.map(Ok);
        }
        let mut timer = pin!(sleep_until(Instant::now() + self.duration));
        let elapsed = race_next(&mut self.stream, &mut self.stash, &mut self.settle, |cx| {
            timer.as_mut().poll(cx)
        })
        .await;
        match elapsed {
            // An item settled after the timer won waits for the next call.
            Some(()) => Some(Err(Elapsed::new())),
            None => self.stash.take().flatten().map(Ok),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (lower, _) = self.stream.size_hint();
        (lower.saturating_add(usize::from(self.stash.has_item())), None)
    }
}

/// Stream for [`StreamExt::chunks_timeout`](crate::stream::StreamExt::chunks_timeout).
#[must_use = "streams do nothing unless polled"]
pub struct ChunksTimeout<S: Stream> {
    stream: S,
    max: usize,
    duration: Duration,
    chunk: Vec<S::Item>,
    deadline: Option<Instant>,
    stash: Stash<S::Item>,
    settle: Settle,
}

impl<S: Stream> ChunksTimeout<S> {
    pub(super) fn new(stream: S, max: usize, duration: Duration) -> Self {
        assert!(max > 0, "chunk size must be greater than zero");
        Self {
            stream,
            max,
            duration,
            chunk: Vec::with_capacity(max),
            deadline: None,
            stash: Stash::Empty,
            settle: Settle::new(),
        }
    }

    fn emit(&mut self) -> Option<Vec<S::Item>> {
        self.deadline = None;
        if self.chunk.is_empty() {
            return None;
        }
        Some(std::mem::replace(&mut self.chunk, Vec::with_capacity(self.max)))
    }
}

impl<S: Stream> Stream for ChunksTimeout<S> {
    type Item = Vec<S::Item>;

    async fn next(&mut self) -> Option<Vec<S::Item>> {
        loop {
            if self.chunk.len() >= self.max {
                return self.emit();
            }
            match self.stash.take() {
                Some(Some(item)) => {
                    if self.chunk.is_empty() {
                        self.deadline = Some(Instant::now() + self.duration);
                    }
                    self.chunk.push(item);
                    continue;
                }
                Some(None) => return self.emit(),
                None => {}
            }
            let Some(deadline) = self.deadline else {
                // Nothing buffered: wait for the first item without a timer.
                let item = self.stream.next().await;
                self.stash.put(item);
                continue;
            };
            let mut timer = pin!(sleep_until(deadline));
            let elapsed = race_next(&mut self.stream, &mut self.stash, &mut self.settle, |cx| {
                timer.as_mut().poll(cx)
            })
            .await;
            if elapsed.is_some() {
                // An item settled after the timer won opens the next chunk.
                return self.emit();
            }
        }
    }
}

impl<S: Stream + fmt::Debug> fmt::Debug for Timeout<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Timeout")
            .field("stream", &self.stream)
            .field("duration", &self.duration)
            .finish_non_exhaustive()
    }
}

impl<S: Stream + fmt::Debug> fmt::Debug for ChunksTimeout<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChunksTimeout")
            .field("stream", &self.stream)
            .field("max", &self.max)
            .field("duration", &self.duration)
            .field("buffered", &self.chunk.len())
            .finish_non_exhaustive()
    }
}
