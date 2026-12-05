//! Runtime, task spawning, blocking work, and I/O cancellation.
//!
//! # Cancelling I/O
//!
//! karmaio hands I/O to the kernel up front, so stopping an operation is a
//! request that races its completion. There are two ways to stop I/O:
//!
//! - **Drop the future**, as [`select!`](crate::select) and
//!   [`timeout`](crate::time::timeout) do with the losers. The owned buffer
//!   is forfeited, and whatever the kernel already did is lost: bytes a
//!   dropped read received, a connection a dropped accept took from the
//!   backlog, or bytes a dropped write sent.
//! - **Cancel it with a [`CancellationSource`]**. Wrap I/O futures with
//!   [`FutureExt::with_cancellation`] and the source's token; cancelling the
//!   source cancels every operation they have in flight. A source owns the
//!   authority to cancel; its copyable tokens only observe cancellation and
//!   register operations:
//!
//! ```ignore
//! use karmaio::io::AsyncRead;
//! use karmaio::runtime::{CancellationSource, FutureExt};
//!
//! let source = CancellationSource::new();
//! let token = source.token();
//! karmaio::runtime::spawn_local(async move {
//!     source.cancel();
//! });
//! let (res, buf) = stream.read(buf).with_cancellation(token).await;
//! ```
//!
//! `with_cancellation` is fail-slow: the wrapped future keeps running until
//! its cancelled operations complete, so buffers come back and a result that
//! won the race is kept. Call [`fail_fast`](WithCancellation::fail_fast) to
//! return [`OperationCanceled`] as soon as the source is cancelled instead,
//! which drops in-flight operations like the first option.
//!
//! To time out an operation and recover its buffer, keep the wrapped future
//! and await it after cancelling:
//!
//! ```ignore
//! use std::pin::pin;
//! use karmaio::io::AsyncRead;
//! use karmaio::runtime::{CancellationSource, FutureExt};
//! use karmaio::time::sleep;
//!
//! let source = CancellationSource::new();
//! let mut op = pin!(stream.read(buf).with_cancellation(source.token()));
//! let result = karmaio::select! {
//!     result = &mut op => result,
//!     _ = sleep(duration) => {
//!         source.cancel();
//!         op.await
//!     }
//! };
//! ```
//!
//! [`CancellationSource::cancel`] is sticky and non-blocking. The observing
//! future must still be awaited; a completion that races cancellation may win
//! and return `Ok`. Nested combinators all apply; cancelling any of them
//! cancels the submitted operation.
//!
//! ## Scope and submission
//!
//! Both combinators affect karmaio I/O operations submitted while their inner
//! future is being polled. Bind them before the operation's first poll: once
//! an operation has been submitted, wrapping later does not attach it.
//! Likewise, wrap a multishot stream before its first
//! [`crate::io::Stream::next`] call.
//!
//! The combinators do not make arbitrary futures cancellation-aware. For
//! example, wrapping [`std::future::pending`] in `with_cancellation` does not
//! make it complete when the source is cancelled. Use
//! [`CancellationToken::cancelled`] when a non-I/O future needs to observe
//! cancellation cooperatively.
//!
//! Cancellation also does not propagate into tasks created with
//! [`spawn_local`]. A spawned task is polled independently, so pass it a token
//! explicitly and wrap the karmaio I/O operations inside that task.

use crate::task::Task;

mod abort_on_drop;
pub mod blocking;
mod cancel;
pub mod coop;
mod join_set;
pub mod local;
#[cfg(feature = "sync")]
mod task_tracker;
mod yield_now;

pub use crate::io::StreamExt;
pub use crate::task::{AbortHandle, Id, JoinError, JoinHandle, task_id, try_task_id};
pub use abort_on_drop::AbortOnDropHandle;
pub use blocking::{BlockingPool, BlockingPoolHandle};
pub(crate) use cancel::map_cancel_result;
pub use cancel::{
    CancellationSource, CancellationToken, FutureExt, OperationCanceled, WithCancellation, WithCancellationFailFast,
    is_operation_canceled, operation_canceled,
};
pub use join_set::JoinSet;
pub use local::{Runtime, spawn_blocking, spawn_local};
#[cfg(feature = "sync")]
#[cfg_attr(docsrs, doc(cfg(feature = "sync")))]
pub use task_tracker::{TaskTracker, TaskTrackerToken};
pub use yield_now::yield_now;

pub(crate) trait Schedule: Send + Sync + Sized + 'static {
    /// Schedule the task
    fn schedule(&self, task: Task<Self>);

    /// Schedule the task to run in the near future, yielding the thread to
    /// other tasks.
    fn yield_now(&self, task: Task<Self>) {
        self.schedule(task);
    }

    /// Polling the task resulted in a panic. Should the runtime shutdown?
    fn unhandled_panic(&self) {
        // By default, do nothing
    }
}
