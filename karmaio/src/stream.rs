//! Asynchronous streams and sinks: the [`Stream`] and [`Sink`] traits, their
//! [`StreamExt`] and [`SinkExt`] extension methods, and (with the `stream`
//! feature) stream combinators and constructors.
//!
//! [`Stream::next`] is an `async fn`. Combinators keep their own state in the
//! combinator, never in the `next()` future, so a combinator's `next()` can be
//! dropped part-way exactly when the stream it wraps allows that.
//!
//! # Combinators that race `next()`
//!
//! [`timeout`](StreamExt::timeout), [`chunks_timeout`](StreamExt::chunks_timeout),
//! [`take_until`](StreamExt::take_until), [`merge`](StreamExt::merge),
//! [`select_all`], [`buffered`](StreamExt::buffered),
//! and [`buffer_unordered`](StreamExt::buffer_unordered) wait on a `next()`
//! and something else at once. When the other side wins, the `next()` that
//! lost has to end before the combinator returns. It is settled, not simply
//! dropped:
//!
//! - If the losing `next()` has none of its own I/O in flight, it is dropped.
//!   Channel receivers, timers and the karmaio adapters that keep their
//!   in-flight operation (such as [`BufReader`](crate::io::BufReader),
//!   [`FramedRead`](crate::io::framed::FramedRead) and multishot receives)
//!   lose nothing this way: their next call picks up where this one stopped.
//! - Otherwise its I/O is canceled and the combinator keeps polling it until
//!   that I/O completes. If `next()` then yields an item, the combinator
//!   holds it and returns it from its following call. A canceled operation
//!   reports [`OperationCanceled`](crate::runtime::OperationCanceled) unless it
//!   completed first, so a stream that runs its own I/O may yield whatever it
//!   makes of that error.
//!
//! A `next()` that finished its I/O and holds the result while it waits on
//! something else is dropped with that result. Streams that must not lose
//! such results should keep them in the stream rather than in the `next()`
//! future, as the combinators here do.

mod sink;

#[cfg(feature = "stream")]
mod buffered;
#[cfg(feature = "stream")]
mod map;
#[cfg(feature = "stream")]
mod merge;
#[cfg(feature = "stream")]
mod nested;
#[cfg(feature = "stream")]
mod settle;
#[cfg(feature = "stream")]
mod sources;
#[cfg(feature = "stream")]
mod take;
#[cfg(feature = "stream")]
mod timing;
#[cfg(feature = "stream")]
mod try_stream;

pub use sink::{Sink, SinkExt};

#[cfg(feature = "stream")]
pub use buffered::{BufferUnordered, Buffered};
#[cfg(feature = "stream")]
pub use map::{Enumerate, Filter, FilterMap, Inspect, Map, MapWhile, Then};
#[cfg(feature = "stream")]
pub use merge::{Merge, SelectAll, select_all};
#[cfg(feature = "stream")]
pub use nested::{Chunks, FlatMap, Flatten, Zip};
#[cfg(feature = "stream")]
pub use sources::{
    Empty, Iter, Once, Pending, Repeat, RepeatWith, Unfold, empty, iter, once, pending, repeat, repeat_with, unfold,
};
#[cfg(feature = "stream")]
pub use take::{Chain, Fuse, Peekable, Skip, SkipWhile, Take, TakeUntil, TakeWhile};
#[cfg(feature = "stream")]
pub use timing::{ChunksTimeout, Throttle, Timeout};
#[cfg(feature = "stream")]
pub use try_stream::{AndThen, TryStream, TryStreamExt};

#[cfg(feature = "stream")]
use std::{future::Future, time::Duration};

use crate::runtime::{CancellationToken, FutureExt, WithCancellation};

/// A stream of values produced asynchronously in pure async/await.
///
/// Futures are `!Send` by design in this share-nothing runtime.
#[allow(async_fn_in_trait)]
pub trait Stream {
    /// Values yielded by the stream.
    type Item;

    /// Pull the next value from the stream.
    ///
    /// Returns `None` when the stream is exhausted.
    async fn next(&mut self) -> Option<Self::Item>;

    /// Returns bounds on the remaining length of the stream, if known.
    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, None)
    }
}

impl<S: ?Sized + Stream> Stream for &mut S {
    type Item = S::Item;

    #[inline]
    async fn next(&mut self) -> Option<Self::Item> {
        (**self).next().await
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (**self).size_hint()
    }
}

/// Extension methods for [`Stream`].
///
/// Futures are `!Send` by design in this share-nothing runtime.
#[allow(async_fn_in_trait)]
pub trait StreamExt: Stream {
    /// Register each karmaio I/O submission made by `next()` with `token`.
    ///
    /// Wrap a lazily submitted I/O stream before its first `next()` call.
    /// Wrapping an already-submitted stream does not attach its existing
    /// operation retroactively. The scope does not propagate into tasks
    /// spawned while `next()` is being polled; pass those tasks a token and
    /// wrap their karmaio I/O explicitly.
    fn with_cancellation(self, token: CancellationToken) -> WithCancellation<Self>
    where
        Self: Sized,
    {
        WithCancellation::new(self, token)
    }

    /// Counts the remaining items, consuming the stream.
    async fn count(mut self) -> usize
    where
        Self: Sized,
    {
        let mut n = 0usize;
        while self.next().await.is_some() {
            n += 1;
        }
        n
    }

    /// Returns the `n`th item (0-based), consuming preceding items.
    async fn nth(&mut self, mut n: usize) -> Option<Self::Item> {
        while n > 0 {
            self.next().await?;
            n -= 1;
        }
        self.next().await
    }

    /// Collects all remaining items into a collection.
    async fn collect<C>(mut self) -> C
    where
        Self: Sized,
        C: Default + Extend<Self::Item>,
    {
        let mut c = C::default();
        while let Some(item) = self.next().await {
            c.extend(core::iter::once(item));
        }
        c
    }

    /// Calls `f` for each item until the stream is exhausted.
    async fn for_each<F>(mut self, mut f: F)
    where
        Self: Sized,
        F: FnMut(Self::Item),
    {
        while let Some(item) = self.next().await {
            f(item);
        }
    }

    /// Folds every remaining item into an accumulator, consuming the stream.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    async fn fold<B, F>(mut self, init: B, mut f: F) -> B
    where
        Self: Sized,
        F: FnMut(B, Self::Item) -> B,
    {
        let mut acc = init;
        while let Some(item) = self.next().await {
            acc = f(acc, item);
        }
        acc
    }

    /// Returns `true` as soon as `f` returns `true` for an item, or `false`
    /// once the stream ends. Items after the match stay in the stream.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    async fn any<F>(&mut self, mut f: F) -> bool
    where
        F: FnMut(Self::Item) -> bool,
    {
        while let Some(item) = self.next().await {
            if f(item) {
                return true;
            }
        }
        false
    }

    /// Returns `false` as soon as `f` returns `false` for an item, or `true`
    /// once the stream ends. Items after the mismatch stay in the stream.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    async fn all<F>(&mut self, mut f: F) -> bool
    where
        F: FnMut(Self::Item) -> bool,
    {
        while let Some(item) = self.next().await {
            if !f(item) {
                return false;
            }
        }
        true
    }

    /// Maps each item with `f`.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn map<T, F>(self, f: F) -> Map<Self, F>
    where
        Self: Sized,
        F: FnMut(Self::Item) -> T,
    {
        Map::new(self, f)
    }

    /// Maps each item with `f` and ends at the first `None`.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn map_while<T, F>(self, f: F) -> MapWhile<Self, F>
    where
        Self: Sized,
        F: FnMut(Self::Item) -> Option<T>,
    {
        MapWhile::new(self, f)
    }

    /// Maps each item with the async function `f`, one item at a time.
    ///
    /// The future `f` returns is kept in the combinator, so dropping `next()`
    /// part-way leaves it to finish on the following call.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn then<Fut, F>(self, f: F) -> Then<Self, Fut, F>
    where
        Self: Sized,
        F: FnMut(Self::Item) -> Fut,
        Fut: Future,
    {
        Then::new(self, f)
    }

    /// Yields only the items for which `f` returns `true`.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn filter<F>(self, f: F) -> Filter<Self, F>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> bool,
    {
        Filter::new(self, f)
    }

    /// Maps each item with `f`, skipping the items it maps to `None`.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn filter_map<T, F>(self, f: F) -> FilterMap<Self, F>
    where
        Self: Sized,
        F: FnMut(Self::Item) -> Option<T>,
    {
        FilterMap::new(self, f)
    }

    /// Pairs each item with its index, starting at 0.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn enumerate(self) -> Enumerate<Self>
    where
        Self: Sized,
    {
        Enumerate::new(self)
    }

    /// Calls `f` with a reference to each item before yielding it.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn inspect<F>(self, f: F) -> Inspect<Self, F>
    where
        Self: Sized,
        F: FnMut(&Self::Item),
    {
        Inspect::new(self, f)
    }

    /// Yields at most `n` items.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn take(self, n: usize) -> Take<Self>
    where
        Self: Sized,
    {
        Take::new(self, n)
    }

    /// Skips the first `n` items.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn skip(self, n: usize) -> Skip<Self>
    where
        Self: Sized,
    {
        Skip::new(self, n)
    }

    /// Yields items while `f` returns `true`, then ends. The first item that
    /// fails the test is dropped.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn take_while<F>(self, f: F) -> TakeWhile<Self, F>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> bool,
    {
        TakeWhile::new(self, f)
    }

    /// Skips items while `f` returns `true`, then yields the rest.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn skip_while<F>(self, f: F) -> SkipWhile<Self, F>
    where
        Self: Sized,
        F: FnMut(&Self::Item) -> bool,
    {
        SkipWhile::new(self, f)
    }

    /// Yields items until `until` completes, then ends.
    ///
    /// `until` is kept in the combinator, so dropping `next()` part-way does
    /// not drop it. Each `next()` races `until`; see the
    /// [module docs](self#combinators-that-race-next). An item settled after
    /// `until` won is still yielded before the stream ends.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn take_until<F>(self, until: F) -> TakeUntil<Self, F>
    where
        Self: Sized,
        F: Future,
    {
        TakeUntil::new(self, until)
    }

    /// Ends for good after the first `None`, without polling the stream again.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn fuse(self) -> Fuse<Self>
    where
        Self: Sized,
    {
        Fuse::new(self)
    }

    /// Yields every item of this stream, then every item of `other`.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn chain<U>(self, other: U) -> Chain<Self, U>
    where
        Self: Sized,
        U: Stream<Item = Self::Item>,
    {
        Chain::new(self, other)
    }

    /// Lets the next item be looked at with [`Peekable::peek`] before it is
    /// taken.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn peekable(self) -> Peekable<Self>
    where
        Self: Sized,
    {
        Peekable::new(self)
    }

    /// Yields every item of each stream this stream yields, in order.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn flatten(self) -> Flatten<Self>
    where
        Self: Sized,
        Self::Item: Stream,
    {
        Flatten::new(self)
    }

    /// Maps each item to a stream with `f` and yields every item of those
    /// streams, in order.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn flat_map<U, F>(self, f: F) -> FlatMap<Self, U, F>
    where
        Self: Sized,
        U: Stream,
        F: FnMut(Self::Item) -> U,
    {
        FlatMap::new(self, f)
    }

    /// Groups items into vectors of `n`. The last vector holds what is left
    /// when the stream ends and may be shorter.
    ///
    /// # Panics
    ///
    /// Panics if `n` is 0.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn chunks(self, n: usize) -> Chunks<Self>
    where
        Self: Sized,
    {
        Chunks::new(self, n)
    }

    /// Pairs each item with the next item of `other`, and ends when either
    /// stream ends.
    ///
    /// Both `next()` calls run at once. An item that arrives first waits in
    /// the combinator for its partner, so dropping `next()` part-way loses
    /// nothing.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn zip<U>(self, other: U) -> Zip<Self, U>
    where
        Self: Sized,
        U: Stream,
    {
        Zip::new(self, other)
    }

    /// Yields the items of both streams as they arrive, and ends when both
    /// have ended. Neither stream is polled first every time.
    ///
    /// Each `next()` races both streams; see the
    /// [module docs](self#combinators-that-race-next).
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn merge<U>(self, other: U) -> Merge<Self, U>
    where
        Self: Sized,
        U: Stream<Item = Self::Item>,
    {
        Merge::new(self, other)
    }

    /// Waits at least `duration` after each item before pulling the next one.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn throttle(self, duration: Duration) -> Throttle<Self>
    where
        Self: Sized,
    {
        Throttle::new(self, duration)
    }

    /// Yields `Err(Elapsed)` when an item takes longer than `duration` to
    /// arrive. The stream keeps going after a timeout.
    ///
    /// Each `next()` races a timer; see the
    /// [module docs](self#combinators-that-race-next). An item settled after
    /// the timer won is yielded by the following call.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn timeout(self, duration: Duration) -> Timeout<Self>
    where
        Self: Sized,
    {
        Timeout::new(self, duration)
    }

    /// Groups items into vectors of up to `max`, yielding a shorter vector
    /// when `duration` has passed since its first item arrived.
    ///
    /// Waiting for an item while a vector is open races a timer; see the
    /// [module docs](self#combinators-that-race-next). An item settled after
    /// the timer won starts the next vector.
    ///
    /// # Panics
    ///
    /// Panics if `max` is 0.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn chunks_timeout(self, max: usize, duration: Duration) -> ChunksTimeout<Self>
    where
        Self: Sized,
    {
        ChunksTimeout::new(self, max, duration)
    }

    /// Runs up to `n` of the futures this stream yields at once, and yields
    /// their outputs in the order the futures were yielded.
    ///
    /// Pulling the next future races the running ones; see the
    /// [module docs](self#combinators-that-race-next).
    ///
    /// # Panics
    ///
    /// Panics if `n` is 0.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn buffered(self, n: usize) -> Buffered<Self>
    where
        Self: Sized,
        Self::Item: Future,
    {
        Buffered::new(self, n)
    }

    /// Runs up to `n` of the futures this stream yields at once, and yields
    /// their outputs as they complete.
    ///
    /// Pulling the next future races the running ones; see the
    /// [module docs](self#combinators-that-race-next).
    ///
    /// # Panics
    ///
    /// Panics if `n` is 0.
    #[cfg(feature = "stream")]
    #[cfg_attr(docsrs, doc(cfg(feature = "stream")))]
    fn buffer_unordered(self, n: usize) -> BufferUnordered<Self>
    where
        Self: Sized,
        Self::Item: Future,
    {
        BufferUnordered::new(self, n)
    }
}

impl<S: Stream + ?Sized> StreamExt for S {}

impl<S: Stream> Stream for WithCancellation<S> {
    type Item = S::Item;

    async fn next(&mut self) -> Option<Self::Item> {
        self.future.next().with_cancellation(self.token).await
    }
}

#[cfg(test)]
mod tests {
    use std::task::Poll;

    use super::*;
    use crate::runtime::CancellationSource;

    struct ScopeCheckingStream;

    impl Stream for ScopeCheckingStream {
        type Item = ();

        async fn next(&mut self) -> Option<Self::Item> {
            std::future::poll_fn(|_cx| {
                assert_eq!(crate::driver::helpers::scopes::current_scope_ids().len(), 1);
                Poll::Ready(Some(()))
            })
            .await
        }
    }

    #[test]
    fn with_cancellation_installs_scope_while_polling_next() {
        crate::Runtime::new().unwrap().block_on(async {
            let source = CancellationSource::new();
            let mut stream = ScopeCheckingStream.with_cancellation(source.token());
            assert_eq!(stream.next().await, Some(()));
        });
    }
}
