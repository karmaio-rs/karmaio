use std::io;

use crate::{
    buf::{BufResult, IoBuf, IoBufMut, IoVectoredBuf},
    io::{AsyncBufRead, AsyncRead, AsyncWrite},
};

/// A reader that is always at EOF and a writer that discards everything.
///
/// Created by [`empty`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Empty {
    _private: (),
}

/// Creates a value that reads as an empty stream and discards all writes.
///
/// Reads always complete with zero bytes. Writes report every initialized byte
/// as written, so [`write_all`](crate::io::AsyncWriteExt::write_all) succeeds.
/// This is the asynchronous counterpart of [`std::io::empty`].
#[inline]
pub fn empty() -> Empty {
    Empty { _private: () }
}

impl AsyncRead for Empty {
    #[inline]
    async fn read<B: IoBufMut>(&mut self, mut buf: B) -> BufResult<usize, B> {
        // Safety: reporting zero bytes initializes nothing.
        unsafe { buf.set_len(0) };
        BufResult(Ok(0), buf)
    }
}

impl AsyncBufRead for Empty {
    #[inline]
    async fn fill_buf(&mut self) -> io::Result<&'_ [u8]> {
        Ok(&[])
    }

    #[inline]
    fn consume(&mut self, _amount: usize) {}

    #[inline]
    fn buffer(&self) -> &[u8] {
        &[]
    }
}

impl AsyncWrite for Empty {
    #[inline]
    async fn write<B: IoBuf>(&mut self, buf: B) -> BufResult<usize, B> {
        BufResult(Ok(buf.as_init().len()), buf)
    }

    #[inline]
    async fn write_vectored<V: IoVectoredBuf>(&mut self, bufs: V) -> BufResult<usize, V> {
        let total = bufs.iter_slice().map(<[u8]>::len).sum();
        BufResult(Ok(total), bufs)
    }

    #[inline]
    async fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }

    #[inline]
    async fn shutdown(&mut self) -> io::Result<()> {
        Ok(())
    }
}
