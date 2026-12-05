// Portions of this file are adapted from compio (https://github.com/compio-rs/compio),
// Copyright (c) 2023 Berrysoft, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

//! Asynchronous host name lookup with `GetAddrInfoExW`.

use std::{
    cell::UnsafeCell,
    future::Future,
    io, mem,
    net::SocketAddr,
    pin::Pin,
    ptr,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    task::{Context, Poll, Waker},
};

use socket2::{SockAddr, SockAddrStorage, socklen_t};
use windows_sys::Win32::{
    Foundation::HANDLE,
    Networking::WinSock::{
        ADDRINFOEXW, AF_UNSPEC, FreeAddrInfoExW, GetAddrInfoExCancel, GetAddrInfoExW, IPPROTO_TCP, NS_ALL, SOCK_STREAM,
        WSA_IO_PENDING, WSADATA, WSAStartup,
    },
    System::IO::OVERLAPPED,
};

pub(super) async fn resolve_host(host: &str, port: u16) -> io::Result<Vec<SocketAddr>> {
    Lookup::start(host, port)?.await
}

/// Everything Windows holds a pointer to for one query.
///
/// It is shared by the [`Lookup`] waiting for the result and by the completion
/// routine, so it stays allocated until both are done with it. In particular, a
/// dropped `Lookup` can cancel its query and return at once.
#[repr(C)]
struct Query {
    // Must remain the first field: the completion routine receives a pointer to
    // it and casts that back to the whole `Query`.
    overlapped: UnsafeCell<OVERLAPPED>,
    // Head of the result list, written by Windows before the query completes.
    results: UnsafeCell<*mut ADDRINFOEXW>,
    hints: ADDRINFOEXW,
    name: Vec<u16>,
    state: Mutex<State>,
}

enum State {
    Pending(Option<Waker>),
    /// The Winsock status the query finished with.
    Done(u32),
}

// Safety: `hints` and `name` are never mutated, and `state` is behind a mutex.
// `overlapped` is only touched by Windows. `results` is written by Windows while
// the query is pending, and read only after `state` is seen to be `Done`, or on
// drop, when no other reference remains. The list it points to has no thread
// affinity.
unsafe impl Send for Query {}
// Safety: see the `Send` implementation.
unsafe impl Sync for Query {}

impl Query {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Copy the result list out.
    ///
    /// # Safety
    ///
    /// The query must have completed.
    unsafe fn addresses(&self, port: u16) -> Vec<SocketAddr> {
        let mut addresses = Vec::new();
        // Safety: Windows no longer writes to a completed query.
        let mut next = unsafe { *self.results.get() };

        // Safety: the list is valid until `FreeAddrInfoExW`, which only runs
        // when `self` is dropped.
        while let Some(info) = unsafe { next.as_ref() } {
            // Safety: `info` is an entry of that list.
            if let Some(mut address) = unsafe { socket_addr(info) } {
                address.set_port(port);
                addresses.push(address);
            }
            next = info.ai_next;
        }

        addresses
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        let results = *self.results.get_mut();
        if !results.is_null() {
            // Safety: Windows allocated the list for this query, and nothing
            // else frees it.
            unsafe { FreeAddrInfoExW(results) };
        }
    }
}

/// The IP address in one result entry, or `None` for another address family.
///
/// # Safety
///
/// `info.ai_addr` must point to `info.ai_addrlen` readable bytes.
unsafe fn socket_addr(info: &ADDRINFOEXW) -> Option<SocketAddr> {
    let size = info.ai_addrlen;
    let copy = |storage: *mut SockAddrStorage, length: *mut socklen_t| {
        // Safety: `try_init` passes the capacity of `storage` in `length`.
        unsafe {
            if size > *length as usize {
                return Err(io::Error::from(io::ErrorKind::InvalidData));
            }
            ptr::copy_nonoverlapping(info.ai_addr.cast::<u8>(), storage.cast::<u8>(), size);
            *length = size as _;
        }
        Ok(())
    };

    // Safety: on success `copy` has initialized the address and its length.
    let ((), address) = unsafe { SockAddr::try_init(copy) }.ok()?;
    address.as_socket()
}

/// A query in progress. Dropping it before completion cancels the query.
struct Lookup {
    query: Arc<Query>,
    cancel: HANDLE,
    port: u16,
}

impl Lookup {
    fn start(host: &str, port: u16) -> io::Result<Self> {
        init_winsock()?;

        let mut name: Vec<u16> = host.encode_utf16().collect();
        if name.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "host name contains a NUL byte",
            ));
        }
        name.push(0);

        // Safety: all-zero is a valid `ADDRINFOEXW`.
        let mut hints: ADDRINFOEXW = unsafe { mem::zeroed() };
        hints.ai_family = AF_UNSPEC as _;
        // One entry per address, rather than one per socket type.
        hints.ai_socktype = SOCK_STREAM;
        hints.ai_protocol = IPPROTO_TCP;

        let query = Arc::new(Query {
            // Safety: all-zero is a valid `OVERLAPPED`.
            overlapped: UnsafeCell::new(unsafe { mem::zeroed() }),
            results: UnsafeCell::new(ptr::null_mut()),
            hints,
            name,
            state: Mutex::new(State::Pending(None)),
        });

        // The reference the completion routine takes over if the query pends.
        let completion = Arc::into_raw(Arc::clone(&query));
        let mut cancel: HANDLE = ptr::null_mut();

        // Safety: `name` is NUL-terminated. Every pointer, other than the one to
        // `cancel` that is only written during the call, points into the `Query`,
        // which the completion routine's reference keeps alive while the query
        // is pending. `overlapped` is the first field of that `Query`.
        let status = unsafe {
            GetAddrInfoExW(
                query.name.as_ptr(),
                ptr::null(),
                NS_ALL,
                ptr::null(),
                &query.hints,
                query.results.get(),
                ptr::null(),
                completion.cast::<OVERLAPPED>(),
                Some(completed),
                &mut cancel,
            )
        };

        if status != WSA_IO_PENDING {
            // Safety: the completion routine only runs for a pending query, so
            // its reference is still ours to release.
            drop(unsafe { Arc::from_raw(completion) });
            *query.lock() = State::Done(status as u32);
        }

        Ok(Self { query, cancel, port })
    }
}

impl Future for Lookup {
    type Output = io::Result<Vec<SocketAddr>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let status = match &mut *self.query.lock() {
            State::Pending(waker) => {
                *waker = Some(cx.waker().clone());
                return Poll::Pending;
            }
            State::Done(status) => *status,
        };

        Poll::Ready(match status {
            // Safety: the query has completed.
            0 => Ok(unsafe { self.query.addresses(self.port) }),
            error => Err(io::Error::from_raw_os_error(error as i32)),
        })
    }
}

impl Drop for Lookup {
    fn drop(&mut self) {
        let waker = match &mut *self.query.lock() {
            State::Pending(waker) => waker.take(),
            State::Done(_) => return,
        };
        drop(waker);

        // The lock is released first because Windows may run the completion
        // routine before this call returns. If the query has completed in the
        // meantime, the handle is rejected, which is harmless.
        //
        // Safety: `cancel` was written by the pending `GetAddrInfoExW` call.
        unsafe { GetAddrInfoExCancel(&self.cancel) };
    }
}

/// Runs on a system thread once a pending query succeeds, fails or is canceled.
///
/// # Safety
///
/// Only Windows may call this, once, for a query started by [`Lookup::start`].
unsafe extern "system" fn completed(status: u32, _bytes: u32, overlapped: *const OVERLAPPED) {
    // Safety: `overlapped` is the pointer `Lookup::start` got from
    // `Arc::into_raw`, and this call takes over that reference.
    let query = unsafe { Arc::from_raw(overlapped.cast::<Query>()) };
    let previous = mem::replace(&mut *query.lock(), State::Done(status));
    if let State::Pending(Some(waker)) = previous {
        waker.wake();
    }
}

/// Initialize Winsock once. It stays initialized for the life of the process.
fn init_winsock() -> io::Result<()> {
    static STATUS: OnceLock<i32> = OnceLock::new();

    let status = *STATUS.get_or_init(|| {
        // Safety: all-zero is a valid `WSADATA`, which the call only writes to.
        unsafe {
            let mut data: WSADATA = mem::zeroed();
            WSAStartup(0x202, &mut data)
        }
    });

    match status {
        0 => Ok(()),
        error => Err(io::Error::from_raw_os_error(error)),
    }
}
