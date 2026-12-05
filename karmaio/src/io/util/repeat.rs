use std::{io, mem::MaybeUninit};

use crate::{
    buf::{BufResult, IoBufMut, IoVectoredBufMut},
    io::{AsyncBufRead, AsyncRead},
};

/// A reader that yields one byte over and over.
///
/// Created by [`repeat`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Repeat {
    byte: u8,
}

/// Creates a reader that endlessly repeats `byte`.
///
/// Every read fills the whole buffer capacity. This is the asynchronous
/// counterpart of [`std::io::repeat`].
#[inline]
pub fn repeat(byte: u8) -> Repeat {
    Repeat { byte }
}

impl AsyncRead for Repeat {
    async fn read<B: IoBufMut>(&mut self, mut buf: B) -> BufResult<usize, B> {
        let target = buf.as_uninit();
        let len = target.len();
        target.fill(MaybeUninit::new(self.byte));
        // Safety: every byte in the capacity was initialized above.
        unsafe { buf.set_len(len) };
        BufResult(Ok(len), buf)
    }

    async fn read_vectored<V: IoVectoredBufMut>(&mut self, mut bufs: V) -> BufResult<usize, V> {
        let mut total = 0usize;
        for target in bufs.iter_uninit_slice() {
            target.fill(MaybeUninit::new(self.byte));
            total += target.len();
        }
        // Safety: every component was filled in full above.
        unsafe { bufs.set_init(total) };
        BufResult(Ok(total), bufs)
    }
}

impl AsyncBufRead for Repeat {
    #[inline]
    async fn fill_buf(&mut self) -> io::Result<&'_ [u8]> {
        Ok(std::slice::from_ref(&self.byte))
    }

    #[inline]
    fn consume(&mut self, _amount: usize) {}

    #[inline]
    fn buffer(&self) -> &[u8] {
        std::slice::from_ref(&self.byte)
    }
}
