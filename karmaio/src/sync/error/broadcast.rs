// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

//! Error types for the `broadcast` channels, shared by
//! [`shared::broadcast`](crate::sync::shared::broadcast) and [`local::broadcast`](crate::sync::local::broadcast).

use std::fmt;

/// Error returned by the [`send`] function on a [`Sender`].
///
/// A **send** operation can only fail if there are no active receivers,
/// implying that the message could never be received. The error contains the
/// message being sent as a payload so it can be recovered.
///
/// [`send`]: crate::sync::shared::broadcast::Sender::send
/// [`Sender`]: crate::sync::shared::broadcast::Sender
#[derive(Debug)]
pub struct SendError<T>(pub T);

impl<T> fmt::Display for SendError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "channel closed")
    }
}

impl<T: fmt::Debug> std::error::Error for SendError<T> {}

/// An error returned from the [`recv`] function on a [`Receiver`].
///
/// [`recv`]: crate::sync::shared::broadcast::Receiver::recv
/// [`Receiver`]: crate::sync::shared::broadcast::Receiver
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum RecvError {
    /// There are no more active senders implying no further messages will ever
    /// be sent.
    Closed,

    /// The receiver lagged too far behind: one or more messages were
    /// overwritten in the ring buffer before this receiver could read them.
    ///
    /// The receiver remains subscribed. Its internal cursor has been advanced
    /// to the oldest message still retained by the channel; the next
    /// successful [`recv`] call returns that message (unless further sends
    /// overwrite it first).
    ///
    /// The `u64` is the number of messages that were skipped (dropped before
    /// the receiver's previous cursor position).
    ///
    /// [`recv`]: crate::sync::shared::broadcast::Receiver::recv
    Lagged(u64),
}

impl fmt::Display for RecvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecvError::Closed => write!(f, "channel closed"),
            RecvError::Lagged(amt) => write!(f, "channel lagged by {amt}"),
        }
    }
}

impl std::error::Error for RecvError {}

/// An error returned from the [`try_recv`] function on a [`Receiver`].
///
/// [`try_recv`]: crate::sync::shared::broadcast::Receiver::try_recv
/// [`Receiver`]: crate::sync::shared::broadcast::Receiver
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum TryRecvError {
    /// The channel is currently empty. There are still active
    /// [`Sender`] handles, so data may yet become available.
    ///
    /// [`Sender`]: crate::sync::shared::broadcast::Sender
    Empty,

    /// There are no more active senders implying no further messages will ever
    /// be sent.
    Closed,

    /// The receiver lagged too far behind: one or more messages were
    /// overwritten in the ring buffer before this receiver could read them.
    ///
    /// The receiver remains subscribed. Its internal cursor has been advanced
    /// to the oldest message still retained by the channel; the next
    /// successful [`try_recv`] call returns that message (unless further sends
    /// overwrite it first).
    ///
    /// The `u64` is the number of messages that were skipped (dropped before
    /// the receiver's previous cursor position).
    ///
    /// [`try_recv`]: crate::sync::shared::broadcast::Receiver::try_recv
    Lagged(u64),
}

impl fmt::Display for TryRecvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TryRecvError::Empty => write!(f, "channel empty"),
            TryRecvError::Closed => write!(f, "channel closed"),
            TryRecvError::Lagged(amt) => write!(f, "channel lagged by {amt}"),
        }
    }
}

impl std::error::Error for TryRecvError {}
