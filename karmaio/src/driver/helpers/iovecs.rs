//! Segment lists for vectored socket operations.

/// How many segments fit without a separate allocation. Linux also copies up to
/// eight segments without allocating.
const INLINE: usize = 8;

/// The `iovec` array of one operation, stored inline when it is short.
///
/// The array moves with this value, so [`Self::fill`] must run after the
/// operation has reached the address at which the kernel will read it.
pub(crate) struct IoVecs {
    inline: [libc::iovec; INLINE],
    spilled: Vec<libc::iovec>,
}

const EMPTY: libc::iovec = libc::iovec {
    iov_base: std::ptr::null_mut(),
    iov_len: 0,
};

impl IoVecs {
    pub(crate) const fn new() -> Self {
        Self {
            inline: [EMPTY; INLINE],
            spilled: Vec::new(),
        }
    }

    /// Replaces the segments, leaving out empty ones, and returns the array.
    ///
    /// The array is never empty: without any bytes to transfer, it holds one
    /// empty segment. macOS rejects a message without segments, and an empty
    /// datagram is still a message.
    ///
    /// The returned pointers stay valid until this value moves, is filled
    /// again, or is dropped.
    pub(crate) fn fill(&mut self, segments: impl Iterator<Item = (*mut u8, usize)>) -> &mut [libc::iovec] {
        self.spilled.clear();
        self.inline[0] = EMPTY;
        let mut len = 0;
        for (base, iov_len) in segments.filter(|(_, len)| *len > 0) {
            let segment = libc::iovec {
                iov_base: base.cast(),
                iov_len,
            };
            if len < INLINE {
                self.inline[len] = segment;
            } else {
                if len == INLINE {
                    self.spilled.extend_from_slice(&self.inline);
                }
                self.spilled.push(segment);
            }
            len += 1;
        }
        if len <= INLINE {
            &mut self.inline[..len.max(1)]
        } else {
            &mut self.spilled
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_keep_their_order_inline_and_spilled() {
        let mut bytes = [0u8; 32];
        let base = bytes.as_mut_ptr();
        let mut iovecs = IoVecs::new();
        // A shorter list after a longer one must not keep old segments.
        for count in [1, INLINE, INLINE + 1, 20, 2] {
            let filled = iovecs.fill((0..count).map(|index| (base.wrapping_add(index), index + 1)));
            assert_eq!(filled.len(), count);
            for (index, segment) in filled.iter().enumerate() {
                assert_eq!(segment.iov_base.cast(), base.wrapping_add(index));
                assert_eq!(segment.iov_len, index + 1);
            }
        }
    }

    #[test]
    fn empty_segments_are_left_out() {
        let mut bytes = [0u8; 4];
        let base = bytes.as_mut_ptr();
        let mut iovecs = IoVecs::new();
        let filled = iovecs.fill([(base, 0), (base, 3), (base, 0), (base, 1)].into_iter());
        assert_eq!(filled.iter().map(|segment| segment.iov_len).collect::<Vec<_>>(), [3, 1]);
    }

    #[test]
    fn one_empty_segment_remains_when_there_is_nothing_to_transfer() {
        let mut bytes = [0u8; 4];
        let base = bytes.as_mut_ptr();
        let mut iovecs = IoVecs::new();
        iovecs.fill([(base, 3)].into_iter());
        for segments in [&[][..], &[(base, 0), (base, 0)]] {
            let filled = iovecs.fill(segments.iter().copied());
            assert_eq!(filled.len(), 1);
            assert_eq!(filled[0].iov_len, 0);
        }
    }
}
