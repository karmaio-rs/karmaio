use std::mem::MaybeUninit;

use crate::buf::{IntoInner, IoBuf, IoBufMut, IoVectoredBuf, IoVectoredBufMut, SetLen};

/// An owned scalar-buffer cursor over a vectored buffer collection.
///
/// The cursor presents one component at a time as a scalar buffer, so scalar
/// I/O implementations can operate on it without allocating or copying. Each
/// operation through the cursor touches only the current component.
pub struct VectoredBufIterator<B> {
    buf: B,
    index: usize,
    count: usize,
}

impl<B> VectoredBufIterator<B> {
    /// Advances to the next component.
    ///
    /// Returns the original collection when the cursor reaches the end.
    pub fn next(mut self) -> Result<Self, B> {
        self.index += 1;
        if self.index < self.count {
            Ok(self)
        } else {
            Err(self.buf)
        }
    }

    /// Returns the current component index.
    #[inline]
    pub fn index(&self) -> usize {
        self.index
    }
}

impl<B: IoVectoredBuf> VectoredBufIterator<B> {
    pub(crate) fn new(buf: B) -> Result<Self, B> {
        let count = buf.iter_slice().count();
        if count == 0 {
            Err(buf)
        } else {
            Ok(Self { buf, index: 0, count })
        }
    }
}

impl<B> IntoInner for VectoredBufIterator<B> {
    type Inner = B;

    #[inline]
    fn into_inner(self) -> Self::Inner {
        self.buf
    }
}

impl<B: IoVectoredBuf> IoBuf for VectoredBufIterator<B> {
    fn as_init(&self) -> &[u8] {
        self.buf
            .iter_slice()
            .nth(self.index)
            .expect("vectored cursor index exceeds component count")
    }
}

impl<B: IoVectoredBufMut> SetLen for VectoredBufIterator<B> {
    unsafe fn set_len(&mut self, len: usize) {
        // Safety: the caller initialized `len` bytes of the current component,
        // which is region `index` of the collection.
        unsafe { self.buf.set_region_init(self.index, len) }
    }
}

impl<B: IoVectoredBufMut> IoBufMut for VectoredBufIterator<B> {
    fn as_uninit(&mut self) -> &mut [MaybeUninit<u8>] {
        self.buf
            .iter_uninit_slice()
            .nth(self.index)
            .expect("vectored cursor index exceeds component count")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_iterator_exposes_components_without_copying() {
        let bufs = [Vec::new(), b"abc".to_vec()];
        let iter = bufs.owned_iter().expect("collection is not empty");
        assert_eq!(iter.index(), 0);
        assert!(iter.as_init().is_empty());

        let iter = iter.next().expect("second component exists");
        assert_eq!(iter.index(), 1);
        assert_eq!(iter.as_init(), b"abc");
        assert_eq!(iter.into_inner(), [Vec::new(), b"abc".to_vec()]);
    }

    #[test]
    fn owned_mutable_iterator_updates_original_component_lengths() {
        let bufs = [Vec::with_capacity(0), Vec::with_capacity(4)];
        let iter = bufs.owned_iter().expect("collection is not empty");
        let mut iter = iter.next().expect("second component exists");
        iter.as_uninit()[..2].fill(MaybeUninit::new(7));

        // Safety: two bytes in the current component were initialized above.
        unsafe { iter.set_len(2) };
        let bufs = iter.into_inner();
        assert!(bufs[0].is_empty());
        assert_eq!(bufs[1], [7, 7]);
    }

    #[test]
    fn filling_one_component_leaves_earlier_ones_unchanged() {
        let bufs = [Vec::with_capacity(8), Vec::with_capacity(8)];
        let mut iter = bufs.owned_iter().expect("collection is not empty");
        iter.as_uninit()[..3].fill(MaybeUninit::new(1));
        // Safety: three bytes of component 0 were initialized above.
        unsafe { iter.set_len(3) };

        let mut iter = iter.next().expect("second component exists");
        iter.as_uninit()[..2].fill(MaybeUninit::new(2));
        // Safety: two bytes of component 1 were initialized above.
        unsafe { iter.set_len(2) };

        let bufs = iter.into_inner();
        assert_eq!(bufs[0], [1, 1, 1]);
        assert_eq!(bufs[1], [2, 2]);
    }
}
