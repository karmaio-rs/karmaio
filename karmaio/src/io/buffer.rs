//! The buffer shared by `BufReader` and `BufWriter`.

use crate::buf::{IntoInner, IoBufExt, IoBufMutExt, Slice, UninitSlice};

/// A fixed-capacity byte buffer with a cursor.
///
/// The valid bytes are always `vec[pos..]`: the `Vec`'s length marks where
/// valid data ends, and `pos` marks how much of it a reader has consumed or a
/// writer has flushed. No other count of valid bytes exists, so the buffer
/// cannot hand out stale bytes or pad its output.
///
/// The default value is an empty placeholder with no capacity, used while
/// the real buffer is lent to an operation.
#[derive(Debug, Default)]
pub(crate) struct Buffer {
    vec: Vec<u8>,
    pos: usize,
}

impl Buffer {
    /// Creates an empty buffer that holds at least `capacity` bytes.
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            vec: Vec::with_capacity(capacity),
            pos: 0,
        }
    }

    /// Returns the buffer's total capacity.
    #[inline]
    pub(crate) fn capacity(&self) -> usize {
        self.vec.capacity()
    }

    /// Returns the valid bytes not yet consumed or flushed.
    #[inline]
    pub(crate) fn readable(&self) -> &[u8] {
        &self.vec[self.pos..]
    }

    /// Returns `true` when no valid bytes remain.
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.pos == self.vec.len()
    }

    /// Returns how many more bytes fit after the valid data.
    #[inline]
    pub(crate) fn spare(&self) -> usize {
        self.vec.capacity() - self.vec.len()
    }

    /// Marks `amount` valid bytes as consumed or flushed, clamped to what
    /// remains. The buffer resets to empty once everything is consumed.
    pub(crate) fn consume(&mut self, amount: usize) {
        self.pos = self.vec.len().min(self.pos.saturating_add(amount));
        if self.pos == self.vec.len() {
            self.vec.clear();
            self.pos = 0;
        }
    }

    /// Appends `bytes` after the valid data.
    ///
    /// # Panics
    ///
    /// Panics if `bytes` does not fit in [`spare`](Self::spare); the buffer
    /// never reallocates.
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        assert!(bytes.len() <= self.spare(), "buffer push exceeds spare capacity");
        self.vec.extend_from_slice(bytes);
    }

    /// Moves the unconsumed bytes to the front and lends the spare capacity
    /// after them to an input operation.
    ///
    /// The operation's length update extends the valid data directly; recover
    /// the buffer with [`from_spare`](Self::from_spare).
    pub(crate) fn lend_spare(mut self) -> UninitSlice<Vec<u8>> {
        if self.pos > 0 {
            self.vec.drain(..self.pos);
            self.pos = 0;
        }
        self.vec.uninit()
    }

    /// Recovers a buffer lent with [`lend_spare`](Self::lend_spare).
    pub(crate) fn from_spare(lent: UninitSlice<Vec<u8>>) -> Self {
        Self {
            vec: lent.into_inner(),
            pos: 0,
        }
    }

    /// Lends the valid bytes not yet flushed to an output operation.
    ///
    /// Recover the buffer with [`from_pending`](Self::from_pending), then
    /// record the bytes written with [`consume`](Self::consume).
    pub(crate) fn lend_pending(self) -> Slice<Vec<u8>> {
        let pos = self.pos;
        self.vec.slice(pos..)
    }

    /// Recovers a buffer lent with [`lend_pending`](Self::lend_pending).
    pub(crate) fn from_pending(lent: Slice<Vec<u8>>) -> Self {
        let pos = lent.start();
        Self {
            vec: lent.into_inner(),
            pos,
        }
    }

    /// Returns the valid bytes not yet consumed or flushed, as an owned `Vec`.
    pub(crate) fn into_vec(mut self) -> Vec<u8> {
        self.vec.drain(..self.pos);
        self.vec
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buf::{IoBufMut, SetLen};

    #[test]
    fn lending_spare_keeps_unconsumed_bytes_and_appends_new_ones() {
        let mut buffer = Buffer::with_capacity(8);
        buffer.push(b"abcd");
        buffer.consume(3);

        let mut lent = buffer.lend_spare();
        lent.as_uninit()[..2].copy_from_slice(&[std::mem::MaybeUninit::new(b'e'), std::mem::MaybeUninit::new(b'f')]);
        // Safety: two spare bytes were initialized above.
        unsafe { lent.set_len(2) };

        let buffer = Buffer::from_spare(lent);
        assert_eq!(buffer.readable(), b"def");
    }

    #[test]
    fn lending_pending_exposes_only_unflushed_bytes() {
        let mut buffer = Buffer::with_capacity(8);
        buffer.push(b"hello");
        buffer.consume(2);

        let lent = buffer.lend_pending();
        assert_eq!(&lent[..], b"llo");
        let mut buffer = Buffer::from_pending(lent);
        buffer.consume(3);
        assert!(buffer.is_empty());
        assert_eq!(buffer.spare(), buffer.capacity());
    }
}
