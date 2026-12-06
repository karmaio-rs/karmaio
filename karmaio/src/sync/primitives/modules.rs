// The primitive modules, compiled once per flavour.
//
// `shared.rs` and `local.rs` both `include!` this file after defining the
// `flavor` module and the documentation macros. Every module below is written
// against `super::flavor`, so the same source yields the thread-safe and the
// single-threaded implementation. That is why clippy sees each file loaded
// twice (`clippy::duplicate_mod`), which is intended here.

#[path = "barrier.rs"]
mod barrier;
#[path = "batch_semaphore.rs"]
mod batch_semaphore;
#[path = "broadcast.rs"]
pub mod broadcast;
#[path = "mpsc.rs"]
pub mod mpsc;
#[path = "mutex.rs"]
mod mutex;
#[path = "notify.rs"]
mod notify;
#[path = "once_cell.rs"]
mod once_cell;
#[path = "oneshot.rs"]
pub mod oneshot;
#[path = "rwlock.rs"]
mod rwlock;
#[path = "semaphore.rs"]
mod semaphore;
#[path = "set_once.rs"]
mod set_once;
#[path = "watch.rs"]
pub mod watch;

pub use barrier::{Barrier, BarrierWaitResult};
pub use mutex::{MappedMutexGuard, Mutex, MutexGuard, OwnedMappedMutexGuard, OwnedMutexGuard};
pub use notify::{Notified, Notify, OwnedNotified};
pub use once_cell::{OnceCell, SetError};
pub use rwlock::{
    OwnedRwLockMappedWriteGuard, OwnedRwLockReadGuard, OwnedRwLockWriteGuard, RwLock, RwLockMappedWriteGuard,
    RwLockReadGuard, RwLockWriteGuard,
};
pub use semaphore::{OwnedSemaphorePermit, Semaphore, SemaphorePermit};
pub use set_once::{SetOnce, SetOnceError};


// Internal paths for the primitives; the public home of these types is `sync::error`.
pub(crate) use crate::sync::error::{AcquireError, TryAcquireError, TryLockError};
