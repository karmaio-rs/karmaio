use std::mem::MaybeUninit;

use crate::buf::{IoBufMut, IoVectoredBuf, VectoredSliceMut};

/// An owned collection of mutable completion buffers.
///
/// A mutable vectored buffer is a list of writable regions, one per component
/// buffer, yielded in order by [`iter_uninit_slice`](Self::iter_uninit_slice).
/// Input operations fill the regions in order and then report how many bytes
/// they initialized with [`set_init`](Self::set_init).
///
/// Implementations must yield the same regions in the same order on each call
/// while an operation owns the collection, so that [`Iterator::enumerate`]
/// always marks the same region with the same index.
pub trait IoVectoredBufMut: IoVectoredBuf {
    /// Iterates over the writable region of each component buffer.
    fn iter_uninit_slice(&mut self) -> impl Iterator<Item = &mut [MaybeUninit<u8>]>;

    /// Marks the first `len` bytes of region `index` as initialized, leaving
    /// every other region unchanged.
    ///
    /// # Safety
    ///
    /// `index` must name an existing region, `len` must not exceed that
    /// region's length, and the first `len` bytes of the region must be
    /// initialized.
    unsafe fn set_region_init(&mut self, index: usize, len: usize);

    /// Marks `len` bytes as initialized across the regions in order: every
    /// region before the last one touched is filled completely, and every
    /// region after it is marked empty.
    ///
    /// # Safety
    ///
    /// `len` must not exceed [`total_capacity`](Self::total_capacity), and the
    /// first `len` bytes of the regions, taken in order, must be initialized.
    unsafe fn set_init(&mut self, len: usize);

    /// Returns the total length of all writable regions.
    fn total_capacity(&mut self) -> usize {
        self.iter_uninit_slice().map(|buf| buf.len()).sum()
    }

    /// Returns an owned view whose regions begin `start` bytes into this
    /// collection's regions.
    ///
    /// This continues a fill that already initialized the first `start` bytes,
    /// as [`read_vectored_exact_at`](crate::io::AsyncReadAtExt::read_vectored_exact_at)
    /// does after a short read.
    ///
    /// # Panics
    ///
    /// Panics if `start` is past the initialized prefix: every component before
    /// the one containing `start` must be initialized to its full capacity, and
    /// that component must be initialized at least up to `start`.
    ///
    /// # Examples
    ///
    /// ```
    /// use karmaio::buf::{IoVectoredBufMut, VectoredSliceMut};
    ///
    /// let bufs = [vec![1, 2, 3], Vec::with_capacity(4)];
    /// let mut view: VectoredSliceMut<_> = IoVectoredBufMut::slice_mut(bufs, 2);
    ///
    /// assert_eq!(
    ///     view.iter_uninit_slice().map(|buf| buf.len()).collect::<Vec<_>>(),
    ///     [1, 4]
    /// );
    /// ```
    fn slice_mut(self, start: usize) -> VectoredSliceMut<Self>
    where
        Self: Sized,
    {
        VectoredSliceMut::new(self, start)
    }
}

impl<B: IoBufMut> IoVectoredBufMut for [B] {
    fn iter_uninit_slice(&mut self) -> impl Iterator<Item = &mut [MaybeUninit<u8>]> {
        self.iter_mut().map(IoBufMut::as_uninit)
    }

    unsafe fn set_region_init(&mut self, index: usize, len: usize) {
        let buf = self.get_mut(index).expect("vectored region index out of range");
        assert!(len <= buf.as_uninit().len(), "initialized length exceeds region");
        // Safety: forwarded from the caller for this component.
        unsafe { buf.set_len(len) }
    }

    unsafe fn set_init(&mut self, len: usize) {
        let mut remaining = len;
        for buf in self {
            let initialized = remaining.min(buf.as_uninit().len());
            // Safety: `initialized` fits this component's region, and the
            // caller initialized the aggregate prefix it belongs to.
            unsafe { buf.set_len(initialized) };
            remaining -= initialized;
        }
        assert_eq!(remaining, 0, "initialized length exceeds vectored capacity");
    }
}

impl<B: IoBufMut, const N: usize> IoVectoredBufMut for [B; N] {
    fn iter_uninit_slice(&mut self) -> impl Iterator<Item = &mut [MaybeUninit<u8>]> {
        self.iter_mut().map(IoBufMut::as_uninit)
    }

    unsafe fn set_region_init(&mut self, index: usize, len: usize) {
        // Safety: forwarded unchanged to the slice implementation.
        unsafe { self.as_mut_slice().set_region_init(index, len) }
    }

    unsafe fn set_init(&mut self, len: usize) {
        // Safety: forwarded unchanged to the slice implementation.
        unsafe { self.as_mut_slice().set_init(len) }
    }
}

impl<B: IoBufMut> IoVectoredBufMut for Vec<B> {
    fn iter_uninit_slice(&mut self) -> impl Iterator<Item = &mut [MaybeUninit<u8>]> {
        self.iter_mut().map(IoBufMut::as_uninit)
    }

    unsafe fn set_region_init(&mut self, index: usize, len: usize) {
        // Safety: forwarded unchanged to the slice implementation.
        unsafe { self.as_mut_slice().set_region_init(index, len) }
    }

    unsafe fn set_init(&mut self, len: usize) {
        // Safety: forwarded unchanged to the slice implementation.
        unsafe { self.as_mut_slice().set_init(len) }
    }
}

impl<V: IoVectoredBufMut + ?Sized> IoVectoredBufMut for Box<V> {
    fn iter_uninit_slice(&mut self) -> impl Iterator<Item = &mut [MaybeUninit<u8>]> {
        (**self).iter_uninit_slice()
    }

    unsafe fn set_region_init(&mut self, index: usize, len: usize) {
        // Safety: forwarded unchanged to the boxed collection.
        unsafe { (**self).set_region_init(index, len) }
    }

    unsafe fn set_init(&mut self, len: usize) {
        // Safety: forwarded unchanged to the boxed collection.
        unsafe { (**self).set_init(len) }
    }
}

impl<V: IoVectoredBufMut + ?Sized> IoVectoredBufMut for &'static mut V {
    fn iter_uninit_slice(&mut self) -> impl Iterator<Item = &mut [MaybeUninit<u8>]> {
        (**self).iter_uninit_slice()
    }

    unsafe fn set_region_init(&mut self, index: usize, len: usize) {
        // Safety: forwarded unchanged to the referenced collection.
        unsafe { (**self).set_region_init(index, len) }
    }

    unsafe fn set_init(&mut self, len: usize) {
        // Safety: forwarded unchanged to the referenced collection.
        unsafe { (**self).set_init(len) }
    }
}

impl IoVectoredBufMut for () {
    fn iter_uninit_slice(&mut self) -> impl Iterator<Item = &mut [MaybeUninit<u8>]> {
        std::iter::empty()
    }

    unsafe fn set_region_init(&mut self, _index: usize, _len: usize) {
        panic!("vectored region index out of range");
    }

    unsafe fn set_init(&mut self, len: usize) {
        assert_eq!(len, 0, "initialized length exceeds empty vectored buffer");
    }
}

impl<B: IoBufMut, Rest: IoVectoredBufMut> IoVectoredBufMut for (B, Rest) {
    fn iter_uninit_slice(&mut self) -> impl Iterator<Item = &mut [MaybeUninit<u8>]> {
        std::iter::once(self.0.as_uninit()).chain(self.1.iter_uninit_slice())
    }

    unsafe fn set_region_init(&mut self, index: usize, len: usize) {
        if index == 0 {
            assert!(len <= self.0.as_uninit().len(), "initialized length exceeds region");
            // Safety: forwarded from the caller for the head component.
            unsafe { self.0.set_len(len) }
        } else {
            // Safety: forwarded from the caller; the tail's regions start at 1.
            unsafe { self.1.set_region_init(index - 1, len) }
        }
    }

    unsafe fn set_init(&mut self, len: usize) {
        let initialized = len.min(self.0.as_uninit().len());
        // Safety: the aggregate prefix initializes this component's prefix.
        unsafe { self.0.set_len(initialized) };
        // Safety: the remaining aggregate prefix belongs to the tail.
        unsafe { self.1.set_init(len - initialized) };
    }
}

impl<B: IoBufMut> IoVectoredBufMut for (B,) {
    fn iter_uninit_slice(&mut self) -> impl Iterator<Item = &mut [MaybeUninit<u8>]> {
        std::iter::once(self.0.as_uninit())
    }

    unsafe fn set_region_init(&mut self, index: usize, len: usize) {
        assert_eq!(index, 0, "vectored region index out of range");
        assert!(len <= self.0.as_uninit().len(), "initialized length exceeds region");
        // Safety: forwarded from the caller for the only component.
        unsafe { self.0.set_len(len) }
    }

    unsafe fn set_init(&mut self, len: usize) {
        assert!(
            len <= self.0.as_uninit().len(),
            "initialized length exceeds vectored capacity"
        );
        // Safety: forwarded from the caller for the only component.
        unsafe { self.0.set_len(len) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_init_is_distributed_across_regions() {
        let mut bufs = [Vec::with_capacity(3), Vec::with_capacity(4)];
        bufs[0].as_uninit().fill(MaybeUninit::new(1));
        bufs[1].as_uninit().fill(MaybeUninit::new(2));

        // Safety: both full capacities were initialized above.
        unsafe { bufs.set_init(5) };

        assert_eq!(bufs[0], [1, 1, 1]);
        assert_eq!(bufs[1], [2, 2]);
    }

    #[test]
    fn set_region_init_touches_only_its_region() {
        let mut bufs = (vec![9u8; 2], (Vec::with_capacity(4),));
        bufs.1.0.as_uninit()[..3].fill(MaybeUninit::new(7));

        // Safety: three bytes of region 1 were initialized above.
        unsafe { bufs.set_region_init(1, 3) };

        assert_eq!(bufs.0, [9, 9]);
        assert_eq!(bufs.1.0, [7, 7, 7]);
    }
}
