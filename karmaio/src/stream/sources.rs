//! Functions that create streams.

use std::{fmt, future::Future, marker::PhantomData};

use super::settle::FutSlot;
use crate::{runtime::coop::consume_budget, stream::Stream};

/// Converts an iterator into a stream. Created by [`iter`].
#[derive(Debug, Clone)]
#[must_use = "streams do nothing unless polled"]
pub struct Iter<I> {
    iter: I,
}

/// Yields the items of `iter`.
///
/// Each item spends a unit of the task's cooperative budget, so a long
/// iterator still lets other tasks run.
pub fn iter<I: IntoIterator>(iter: I) -> Iter<I::IntoIter> {
    Iter { iter: iter.into_iter() }
}

impl<I: Iterator> Stream for Iter<I> {
    type Item = I::Item;

    async fn next(&mut self) -> Option<Self::Item> {
        consume_budget().await;
        self.iter.next()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.iter.size_hint()
    }
}

/// A stream that yields one item. Created by [`once`].
#[derive(Debug, Clone)]
#[must_use = "streams do nothing unless polled"]
pub struct Once<T> {
    item: Option<T>,
}

/// Yields `item`, then ends.
pub fn once<T>(item: T) -> Once<T> {
    Once { item: Some(item) }
}

impl<T> Stream for Once<T> {
    type Item = T;

    #[inline]
    async fn next(&mut self) -> Option<T> {
        self.item.take()
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = usize::from(self.item.is_some());
        (n, Some(n))
    }
}

/// A stream that yields nothing. Created by [`empty`].
#[must_use = "streams do nothing unless polled"]
pub struct Empty<T>(PhantomData<fn() -> T>);

/// Ends without yielding anything.
pub const fn empty<T>() -> Empty<T> {
    Empty(PhantomData)
}

impl<T> Stream for Empty<T> {
    type Item = T;

    #[inline]
    async fn next(&mut self) -> Option<T> {
        None
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(0))
    }
}

impl<T> fmt::Debug for Empty<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Empty")
    }
}

/// A stream that never yields. Created by [`pending`].
#[must_use = "streams do nothing unless polled"]
pub struct Pending<T>(PhantomData<fn() -> T>);

/// Never yields an item and never ends.
pub const fn pending<T>() -> Pending<T> {
    Pending(PhantomData)
}

impl<T> Stream for Pending<T> {
    type Item = T;

    async fn next(&mut self) -> Option<T> {
        std::future::pending().await
    }
}

impl<T> fmt::Debug for Pending<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pending")
    }
}

/// A stream that repeats one item. Created by [`repeat`].
#[derive(Debug, Clone)]
#[must_use = "streams do nothing unless polled"]
pub struct Repeat<T> {
    item: T,
}

/// Yields clones of `item` forever.
///
/// Each item spends a unit of the task's cooperative budget.
pub fn repeat<T: Clone>(item: T) -> Repeat<T> {
    Repeat { item }
}

impl<T: Clone> Stream for Repeat<T> {
    type Item = T;

    async fn next(&mut self) -> Option<T> {
        consume_budget().await;
        Some(self.item.clone())
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (usize::MAX, None)
    }
}

/// A stream that calls a closure for each item. Created by [`repeat_with`].
#[derive(Clone)]
#[must_use = "streams do nothing unless polled"]
pub struct RepeatWith<F> {
    f: F,
}

/// Yields the result of calling `f`, forever.
///
/// Each item spends a unit of the task's cooperative budget.
pub fn repeat_with<T, F: FnMut() -> T>(f: F) -> RepeatWith<F> {
    RepeatWith { f }
}

impl<T, F: FnMut() -> T> Stream for RepeatWith<F> {
    type Item = T;

    async fn next(&mut self) -> Option<T> {
        consume_budget().await;
        Some((self.f)())
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (usize::MAX, None)
    }
}

impl<F> fmt::Debug for RepeatWith<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RepeatWith")
    }
}

/// A stream built from a state and an async step function. Created by
/// [`unfold`].
#[must_use = "streams do nothing unless polled"]
pub struct Unfold<T, F, Fut: Future> {
    state: Option<T>,
    f: F,
    step: FutSlot<Fut>,
}

/// Creates a stream from a seed state and an async step function.
///
/// Each `next()` passes the state to `f`. When the future it returns
/// completes with `Some((item, state))`, the stream yields `item` and keeps
/// `state` for the next step; `None` ends the stream.
///
/// The step future is kept in the stream, so dropping `next()` part-way
/// leaves it to finish on the following call.
///
/// ```
/// # karmaio::Runtime::new().unwrap().block_on(async {
/// use karmaio::stream::{self, StreamExt};
///
/// let countdown = stream::unfold(3, |n| async move { (n > 0).then(|| (n, n - 1)) });
/// assert_eq!(countdown.collect::<Vec<_>>().await, [3, 2, 1]);
/// # });
/// ```
pub fn unfold<T, Item, F, Fut>(init: T, f: F) -> Unfold<T, F, Fut>
where
    F: FnMut(T) -> Fut,
    Fut: Future<Output = Option<(Item, T)>>,
{
    Unfold {
        state: Some(init),
        f,
        step: FutSlot::new(),
    }
}

impl<T, Item, F, Fut> Stream for Unfold<T, F, Fut>
where
    F: FnMut(T) -> Fut,
    Fut: Future<Output = Option<(Item, T)>>,
{
    type Item = Item;

    async fn next(&mut self) -> Option<Item> {
        if !self.step.is_busy() {
            let state = self.state.take()?;
            self.step.set((self.f)(state));
        }
        let (item, state) = self.step.run().await?;
        self.state = Some(state);
        Some(item)
    }
}

impl<T: fmt::Debug, F, Fut: Future> fmt::Debug for Unfold<T, F, Fut> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Unfold")
            .field("state", &self.state)
            .field("stepping", &self.step.is_busy())
            .finish_non_exhaustive()
    }
}
