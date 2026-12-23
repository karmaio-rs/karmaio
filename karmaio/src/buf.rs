//! Owned buffer traits and adapters for completion-based I/O.
//!
//! Completion-based drivers need to own a buffer for the whole lifetime of an
//! operation, so I/O methods take ownership of the buffer and hand it back
//! alongside the result as a [`BufResult`]. [`IoBuf`] and [`IoBufMut`] describe
//! initialized and uninitialized-capacity buffers, the vectored variants cover
//! scatter/gather I/O, and [`Slice`] and friends narrow a buffer to a window.

mod buf_result;
mod io_buf;
mod io_buf_ext;
mod io_buf_mut;
mod io_buf_mut_ext;
mod io_vec_buf;
mod io_vec_buf_iter;
mod io_vec_buf_mut;
// Only `net` operations use the provided buffer pool. Builds with every I/O feature still report dead code here.
#[cfg(target_os = "linux")]
#[cfg_attr(not(all(feature = "fs", feature = "net", feature = "process")), allow(dead_code))]
mod pool;
mod slice;
mod uninit_slice;

pub use buf_result::BufResult;
pub use io_buf::IoBuf;
pub use io_buf_ext::IoBufExt;
pub use io_buf_mut::{IoBufMut, SetLen};
pub use io_buf_mut_ext::IoBufMutExt;
pub use io_vec_buf::IoVectoredBuf;
pub use io_vec_buf_iter::VectoredBufIterator;
pub use io_vec_buf_mut::IoVectoredBufMut;
#[cfg(target_os = "linux")]
pub(crate) use pool::{BufferPool, BufferPoolRoot, MAX_BUFFER_RING_ENTRIES};
#[cfg(target_os = "linux")]
#[cfg_attr(docsrs, doc(cfg(target_os = "linux")))]
pub use pool::{PooledBuf, is_buffer_pool_empty};
pub use slice::{Slice, VectoredSlice, VectoredSliceMut};
pub use uninit_slice::UninitSlice;

/// Recovers the owned value wrapped by a buffer adapter.
pub trait IntoInner {
    /// The wrapped value.
    type Inner;

    /// Consumes the adapter and returns its wrapped value.
    fn into_inner(self) -> Self::Inner;
}
