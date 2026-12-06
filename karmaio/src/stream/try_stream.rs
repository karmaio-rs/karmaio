//! Combinators for streams of `Result`s.

use std::{fmt, future::Future};

use super::settle::FutSlot;
use crate::stream::Stream;

/// A stream of `Result`s, such as the `io::Result` items of karmaio's I/O
/// streams. Implemented for every such stream.
pub trait TryStream: Stream<Item = Result<Self::Ok, Self::Error>> {
    /// The success type of the items.
    type Ok;
    /// The error type of the items.
    type Error;
}

impl<S, T, E> TryStream for S
where
    S: Stream<Item = Result<T, E>> + ?Sized,
{
    type Ok = T;
    type Error = E;
}

/// Extension methods for [`TryStream`].
///
/// The consuming methods stop at the first error and return it. Items after
/// the error stay in the stream.
#[allow(async_fn_in_trait)]
pub trait TryStreamExt: TryStream {
    /// Returns the next success value, the next error, or `Ok(None)` once
    /// the stream ends.
    async fn try_next(&mut self) -> Result<Option<Self::Ok>, Self::Error> {
        self.next().await.transpose()
    }

    /// Collects the success values into a collection, stopping at the first
    /// error.
    async fn try_collect<C>(mut self) -> Result<C, Self::Error>
    where
        Self: Sized,
        C: Default + Extend<Self::Ok>,
    {
        let mut collection = C::default();
        while let Some(item) = self.next().await {
            collection.extend(std::iter::once(item?));
        }
        Ok(collection)
    }

    /// Folds the success values with `f`, stopping at the first error from
    /// the stream or from `f`.
    async fn try_fold<B, F>(mut self, init: B, mut f: F) -> Result<B, Self::Error>
    where
        Self: Sized,
        F: FnMut(B, Self::Ok) -> Result<B, Self::Error>,
    {
        let mut acc = init;
        while let Some(item) = self.next().await {
            acc = f(acc, item?)?;
        }
        Ok(acc)
    }

    /// Calls `f` with each success value, stopping at the first error from
    /// the stream or from `f`.
    async fn try_for_each<F>(mut self, mut f: F) -> Result<(), Self::Error>
    where
        Self: Sized,
        F: FnMut(Self::Ok) -> Result<(), Self::Error>,
    {
        while let Some(item) = self.next().await {
            f(item?)?;
        }
        Ok(())
    }

    /// Runs the async function `f` on each success value and yields its
    /// result. Errors pass through.
    ///
    /// The future `f` returns is kept in the combinator, so dropping `next()`
    /// part-way leaves it to finish on the following call.
    fn and_then<T, Fut, F>(self, f: F) -> AndThen<Self, Fut, F>
    where
        Self: Sized,
        F: FnMut(Self::Ok) -> Fut,
        Fut: Future<Output = Result<T, Self::Error>>,
    {
        AndThen {
            stream: self,
            f,
            pending: FutSlot::new(),
        }
    }
}

impl<S: TryStream + ?Sized> TryStreamExt for S {}

/// Stream for [`TryStreamExt::and_then`].
#[must_use = "streams do nothing unless polled"]
pub struct AndThen<S, Fut: Future, F> {
    stream: S,
    f: F,
    pending: FutSlot<Fut>,
}

impl<S, T, Fut, F> Stream for AndThen<S, Fut, F>
where
    S: TryStream,
    F: FnMut(S::Ok) -> Fut,
    Fut: Future<Output = Result<T, S::Error>>,
{
    type Item = Result<T, S::Error>;

    async fn next(&mut self) -> Option<Self::Item> {
        if !self.pending.is_busy() {
            match self.stream.next().await? {
                Ok(value) => self.pending.set((self.f)(value)),
                Err(error) => return Some(Err(error)),
            }
        }
        Some(self.pending.run().await)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let (lower, upper) = self.stream.size_hint();
        let pending = usize::from(self.pending.is_busy());
        (
            lower.saturating_add(pending),
            upper.and_then(|upper| upper.checked_add(pending)),
        )
    }
}

impl<S: fmt::Debug, Fut: Future, F> fmt::Debug for AndThen<S, Fut, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AndThen")
            .field("stream", &self.stream)
            .field("pending", &self.pending.is_busy())
            .finish_non_exhaustive()
    }
}
