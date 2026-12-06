// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

//! A multi-producer, single-consumer queue for sending values between
//! asynchronous tasks.
//!
//! This module provides two variants of the channel: bounded and unbounded. The
//! bounded variant has a limit on the number of messages that the channel can
//! store, and if this limit is reached, trying to send another message will
//! wait until a message is received from the channel. An unbounded channel has
//! an infinite capacity, so the `send` method will always complete immediately.
//! This makes the [`UnboundedSender`] usable from both synchronous and
//! asynchronous code.
//!
//! Similar to the `mpsc` channels provided by `std`, the channel constructor
//! functions provide separate send and receive handles, [`Sender`] and
//! [`Receiver`] for the bounded channel, [`UnboundedSender`] and
//! [`UnboundedReceiver`] for the unbounded channel. If there is no message to read,
//! the current task will be notified when a new value is sent. [`Sender`] and
//! [`UnboundedSender`] allow sending values into the channel. If the bounded
//! channel is at capacity, the send is rejected and the task will be notified
//! when additional capacity is available. In other words, the channel provides
//! backpressure.
//!
//! This channel is also suitable for the single-producer single-consumer
//! use-case. (Unless you only need to send one message, in which case you
//! should use the [oneshot] channel.)
//!
//! # Disconnection
//!
//! When all [`Sender`] handles have been dropped, it is no longer
//! possible to send values into the channel. This is considered the termination
//! event of the stream. Once all senders have been dropped and any remaining
//! buffered values have been received, `Receiver::recv` returns `None`.
//!
//! If the [`Receiver`] handle is dropped, then messages can no longer
//! be read out of the channel. In this case, all further attempts to send will
//! result in an error. Additionally, all unread messages will be drained from the
//! channel and dropped.
//!
//! # Clean Shutdown
//!
//! When the [`Receiver`] is dropped, it is possible for unprocessed messages to
//! remain in the channel. Instead, it is usually desirable to perform a "clean"
//! shutdown. To do this, the receiver first calls `close`, which will prevent
//! any further messages to be sent into the channel. Then, the receiver
//! consumes the channel to completion, at which point the receiver can be
//! dropped.
//!
//! # Communicating between sync and async code
//!
//! The [`shared`](crate::sync::shared) flavour can connect synchronous code on
//! plain threads with tasks. Synchronous code calls
//! [`blocking_send`][blocking-send] or [`blocking_recv`][blocking-recv] on a
//! bounded channel instead of the async methods. Sending on an unbounded channel
//! never waits, so [`UnboundedSender::send`] can be called from anywhere. The
//! `blocking_*` methods panic when called on a runtime thread.
//!
//! # Multiple runtimes
//!
//! Channels from the [`shared`](crate::sync::shared) flavour can be moved
//! between threads, so tasks on different karmaio runtimes can talk through
//! them. Channels from the [`local`](crate::sync::local) flavour stay on the
//! thread that created them and avoid atomic operations.
//!
//! Receiving participates in [cooperative scheduling](crate::runtime::coop) to
//! avoid starvation. Methods ending in `_timeout` use the karmaio timer, so they
//! must be awaited on a karmaio runtime.
//!
//! # Allocation behavior
//!
//! <div class="warning">The implementation details described in this section may change in future
//! releases.</div>
//!
//! The mpsc channel stores elements in blocks. Blocks are organized in a linked list. Sending
//! pushes new elements onto the block at the front of the list, and receiving pops them off the
//! one at the back. A block can hold 32 messages on a 64-bit target and 16 messages on a 32-bit
//! target. This number is independent of channel and message size. Each block also stores 4
//! pointer-sized values for bookkeeping (so on a 64-bit machine, each message has 1 byte of
//! overhead).
//!
//! When all values in a block have been received, it becomes empty. It will then be freed, unless
//! the channel's first block (where newly-sent elements are being stored) has no next block. In
//! that case, the empty block is reused as the next block.
//!
//! [`Sender`]: super::mpsc::Sender
//! [`Receiver`]: super::mpsc::Receiver
//! [blocking-send]: crate::sync::shared::mpsc::Sender::blocking_send()
//! [blocking-recv]: crate::sync::shared::mpsc::Receiver::blocking_recv()
//! [`UnboundedSender`]: super::mpsc::UnboundedSender
//! [`UnboundedReceiver`]: super::mpsc::UnboundedReceiver
//! [oneshot]: super::oneshot
//! [`send_timeout`]: super::mpsc::Sender::send_timeout

use super::flavor;

#[path = "mpsc/block.rs"]
mod block;
#[path = "mpsc/bounded.rs"]
mod bounded;
#[path = "mpsc/chan.rs"]
mod chan;
#[path = "mpsc/list.rs"]
mod list;
#[path = "mpsc/unbounded.rs"]
mod unbounded;

pub use self::{
    bounded::{OwnedPermit, Permit, PermitIterator, Receiver, Sender, WeakSender, channel},
    unbounded::{UnboundedReceiver, UnboundedSender, WeakUnboundedSender, unbounded_channel},
};
pub(crate) use crate::sync::error::mpsc as error;

/// The number of values a block can contain.
///
/// This value must be a power of 2. It also must be smaller than the number of
/// bits in `usize`.
#[cfg(target_pointer_width = "64")]
pub(crate) const BLOCK_CAP: usize = 32;

#[cfg(not(target_pointer_width = "64"))]
pub(crate) const BLOCK_CAP: usize = 16;
