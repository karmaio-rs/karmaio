use std::path::Path;

#[cfg(unix)]
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
#[cfg(windows)]
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, RawHandle};

use crate::{
    buf::{BufResult, IoBuf, IoBufMut},
    driver::{helpers::attached_handle::AttachedHandle, ops::Op},
    fs::{Metadata, OpenOptions, Permissions},
    io::{AsyncReadAt, AsyncWriteAt},
};
// Vectored I/O is only available off Windows (see `ops::readv` / `ops::writev`).
#[allow(unused_imports)]
use crate::buf::{IoVectoredBuf, IoVectoredBufMut};

/// A reference to an open file on the filesystem.
///
/// An instance of a `File` can be read and/or written depending on what options it was opened with.
/// The `File` type provides **positional** read and write operations.
/// The file does not maintain an internal cursor.
/// The caller is required to specify an offset when issuing an operation.
///
/// # Closing
///
/// Prefer [`File::close`] so close errors are reported and the OS handle is released
/// after in-flight operations complete (asynchronously via the driver).
///
/// If the file is dropped without calling `close`, the handle is still closed
/// **synchronously** when the last reference is dropped.
/// Explicit `close().await` is recommended when you need non-blocking close or to
/// observe close errors. Closing a file does not guarantee writes have persisted
/// to disk; use [`File::sync_all`] for that.
#[derive(Debug, Clone)]
pub struct File {
    /// Open file; associated with the driver and shared so in-flight ops can
    /// pin the resource until complete.
    pub(crate) handle: AttachedHandle<std::fs::File>,
}

impl File {
    /// Creates a new set of options for opening a file.
    pub fn options() -> OpenOptions {
        OpenOptions::new()
    }

    /// Opens a file in write-only mode.
    ///
    /// This function will create a file if it does not exist, and will truncate it if it does.
    ///
    /// See the [`OpenOptions::open`] function for more error details.
    pub async fn create(path: impl AsRef<Path>) -> std::io::Result<File> {
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .await
    }

    /// Creates a new file in read-write mode; error if the file exists.
    ///
    /// This function will create a file if it does not exist, or return an error if it does.
    /// This way, if the call succeeds, the file returned is guaranteed to be new.
    /// If a file exists at the target location, creating a new file will fail with an error.
    ///
    /// This option is useful because it is atomic. Otherwise between checking whether a file exists and creating a new one,
    /// the file may have been created by another process (a TOCTOU race condition / attack).
    ///
    /// See the [`OpenOptions::open`] function for more error details.
    pub async fn create_new(path: impl AsRef<Path>) -> std::io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .await
    }

    /// Attempts to open a file in read-only mode.
    ///
    /// See the [`OpenOptions::open`] method for more details.
    ///
    /// # Errors
    ///
    /// This function will return an error if `path` does not already exist.
    /// Other errors may also be returned according to [`OpenOptions::open`].
    pub async fn open(path: impl AsRef<Path>) -> std::io::Result<File> {
        OpenOptions::new().read(true).open(path).await
    }

    /// Closes the file and returns any close error.
    ///
    /// Waits for in-flight operations on this file to complete, then closes the
    /// OS handle via the driver. Prefer this over dropping the file when you need
    /// to observe close errors or keep drop paths non-blocking.
    ///
    /// Dropping a [`File`] without calling `close` still closes the handle
    /// synchronously when the last reference is dropped.
    pub async fn close(self) -> std::io::Result<()> {
        self.handle.into_inner().close().await
    }

    /// Attempts to sync all OS-internal metadata to disk.
    ///
    /// This function will attempt to ensure that all in-memory data reaches the filesystem before completing.
    ///
    /// This can be used to handle errors that would otherwise only be caught when the `File` is closed.
    /// Dropping a file will ignore errors in synchronizing this in-memory data.
    pub async fn sync_all(&self) -> std::io::Result<()> {
        Op::sync(&self.handle)?.await
    }

    /// Attempts to sync file data to disk.
    ///
    /// This method is similar to [`sync_all`], except that it may not synchronize file metadata to the filesystem.
    ///
    /// This is intended for use cases that must synchronize content, but don't need the metadata on disk.
    /// The goal of this method is to reduce disk operations.
    ///
    /// Note that some platforms may simply implement this in terms of [`sync_all`].
    ///
    /// [`sync_all`]: File::sync_all
    pub async fn sync_data(&self) -> std::io::Result<()> {
        Op::sync_data(&self.handle)?.await
    }

    /// Queries metadata about the underlying file.
    ///
    /// This function uses the underlying driver (io_uring / kqueue / iocp)
    /// to perform the metadata lookup asynchronously where possible.
    pub async fn metadata(&self) -> std::io::Result<Metadata> {
        Op::stat(&self.handle)?.await
    }

    /// Truncates or extends the underlying file, updating the size of this file to become `size`.
    pub async fn set_len(&self, size: u64) -> std::io::Result<()> {
        Op::truncate(&self.handle, size)?.await
    }

    /// Changes the permissions on the underlying file.
    pub async fn set_permissions(&self, perm: Permissions) -> std::io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;

            // io_uring has no chmod operation. Duplicate the descriptor so the
            // blocking worker owns a Send handle to the same file.
            let file = self.handle.try_clone()?;
            let perm = std::fs::Permissions::from_mode(perm.mode());
            crate::fs::asyncify(move || file.set_permissions(perm)).await
        }

        #[cfg(not(target_os = "linux"))]
        {
            Op::set_permissions(&self.handle, perm)?.await
        }
    }

    /// Creates another `File` that refers to the same underlying OS file.
    ///
    /// Unlike [`Clone`], this duplicates the OS handle. Both handles still
    /// share the operating system's file description and cursor state.
    ///
    /// # Platform-specific behavior
    ///
    /// On Windows this fails with `ERROR_INVALID_PARAMETER`. A file can be
    /// associated with an I/O completion port only once, and a duplicated
    /// handle shares that association with the original, so it cannot be
    /// attached again. Use [`Clone`] to share a file instead.
    pub async fn try_clone(&self) -> std::io::Result<Self> {
        Self::from_std(self.handle.try_clone()?)
    }

    /// Converts this file into a standard-library file after outstanding
    /// operations and shared Karmaio handles have been released.
    pub async fn into_std(self) -> std::fs::File {
        self.handle
            .into_inner()
            .take()
            .await
            .expect("file resource was already taken")
    }

    /// Attempts to convert this file into a standard-library file immediately.
    ///
    /// The original `File` is returned if another clone or operation currently
    /// holds the resource.
    pub fn try_into_std(self) -> Result<std::fs::File, Self> {
        self.handle.try_unwrap().map_err(|handle| Self { handle })
    }
}

impl File {
    /// Creates a Karmaio file from a standard-library file.
    ///
    /// # Platform-specific behavior
    ///
    /// On Windows the file is associated with the runtime's I/O completion
    /// port, which can happen only once per file. This fails with
    /// `ERROR_INVALID_PARAMETER` for a file that is already associated, such
    /// as one that came from [`File::into_std`] or [`File::try_into_std`], or
    /// a duplicate of one. It must also have been opened for overlapped I/O.
    pub fn from_std(file: std::fs::File) -> std::io::Result<Self> {
        Ok(Self {
            handle: AttachedHandle::new(file)?,
        })
    }
}

impl From<AttachedHandle<std::fs::File>> for File {
    fn from(handle: AttachedHandle<std::fs::File>) -> Self {
        Self { handle }
    }
}

impl AsyncReadAt for File {
    async fn read_at<B: IoBufMut>(&self, buf: B, pos: u64) -> BufResult<usize, B> {
        Op::read_at(&self.handle, buf, pos)
            .expect("Failed to submit read operation (no runtime or driver error)")
            .await
    }

    #[cfg(not(windows))]
    async fn read_vectored_at<V: IoVectoredBufMut>(&self, bufs: V, pos: u64) -> BufResult<usize, V> {
        Op::readv(&self.handle, bufs, pos)
            .expect("Failed to submit readv operation (no runtime or driver error)")
            .await
    }
}

impl AsyncWriteAt for File {
    async fn write_at<B: IoBuf>(&mut self, buf: B, pos: u64) -> BufResult<usize, B> {
        Op::write_at(&self.handle, buf, pos)
            .expect("Failed to submit write operation (no runtime or driver error)")
            .await
    }

    #[cfg(not(windows))]
    async fn write_vectored_at<V: IoVectoredBuf>(&mut self, bufs: V, pos: u64) -> BufResult<usize, V> {
        Op::writev(&self.handle, bufs, pos)
            .expect("Failed to submit writev operation (no runtime or driver error)")
            .await
    }
}

impl AsyncWriteAt for &File {
    async fn write_at<B: IoBuf>(&mut self, buf: B, pos: u64) -> BufResult<usize, B> {
        Op::write_at(&self.handle, buf, pos)
            .expect("Failed to submit write operation (no runtime or driver error)")
            .await
    }

    #[cfg(not(windows))]
    async fn write_vectored_at<V: IoVectoredBuf>(&mut self, bufs: V, pos: u64) -> BufResult<usize, V> {
        Op::writev(&self.handle, bufs, pos)
            .expect("Failed to submit writev operation (no runtime or driver error)")
            .await
    }
}

#[cfg(unix)]
impl AsRawFd for File {
    fn as_raw_fd(&self) -> RawFd {
        self.handle.as_raw_fd()
    }
}

#[cfg(unix)]
impl AsFd for File {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.handle.as_fd()
    }
}

#[cfg(windows)]
impl AsRawHandle for File {
    fn as_raw_handle(&self) -> RawHandle {
        self.handle.as_raw_handle()
    }
}

#[cfg(windows)]
impl AsHandle for File {
    fn as_handle(&self) -> BorrowedHandle<'_> {
        // SAFETY: the borrowed handle cannot outlive `self`, which owns the
        // underlying file handle for the duration of this borrow.
        unsafe { BorrowedHandle::borrow_raw(self.as_raw_handle()) }
    }
}
