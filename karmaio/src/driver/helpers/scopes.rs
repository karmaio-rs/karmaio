//! Generational cancellation scopes owned by the driver.
//!
//! A [`ScopeId`] identifies one cancellation source. Tokens are copies of that
//! id. Recycling a slot bumps the generation so a dropped source cannot cancel
//! a later occupant. Attachments are stored both on the scope and in an
//! inverse table by operation slot, so completion does not scan every live
//! source.
//!
//! Every operation in a scope is entered and removed again. Both directions
//! refer to each other by index, so this neither hashes nor searches, and the
//! storage is reused, so it does not allocate once the tables have grown.

use std::cell::Cell;
use std::ptr::NonNull;
use std::task::Waker;

use crate::driver::ops::OpKey;
use crate::slab::Slab;

/// Generational identity for a cancellation scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(crate) struct ScopeId {
    table: u64,
    entry: u64,
}

/// What one entry of the scope stack contributes to an operation submitted
/// beneath it.
#[derive(Clone, Copy)]
enum FrameKind {
    /// A user cancellation scope. Always applies.
    Cancel(ScopeId),
    /// A settle scope installed by a stream combinator around a `next()` that
    /// may lose a race. Applies only to operations that are lost when their
    /// future is dropped.
    #[cfg(feature = "stream")]
    Settle(ScopeId),
    /// Marks the operations submitted beneath it as owned by something that
    /// keeps them alive across a dropped future, such as an adapter's
    /// `OpSlot` or a multishot stream. Settle scopes outside this frame skip
    /// them, because dropping the future loses nothing.
    #[cfg(feature = "stream")]
    DropSafe,
}

struct ScopeFrame {
    kind: FrameKind,
    parent: Option<NonNull<ScopeFrame>>,
}

scoped_thread_local!(static CURRENT_SCOPE: ScopeFrame);

fn push_frame<R>(kind: FrameKind, f: impl FnOnce() -> R) -> R {
    let parent = CURRENT_SCOPE
        .is_set()
        .then(|| CURRENT_SCOPE.with(|current| NonNull::from(current)));
    let frame = ScopeFrame { kind, parent };
    CURRENT_SCOPE.set(&frame, f)
}

/// Push `id` for the duration of `f`. Nested combinators form a linked stack.
pub(crate) fn with_scope<R>(id: ScopeId, f: impl FnOnce() -> R) -> R {
    push_frame(FrameKind::Cancel(id), f)
}

/// Push a settle scope for the duration of `f`. See [`FrameKind::Settle`].
#[cfg(feature = "stream")]
pub(crate) fn with_settle_scope<R>(id: ScopeId, f: impl FnOnce() -> R) -> R {
    push_frame(FrameKind::Settle(id), f)
}

/// Run `f` with the operations it submits hidden from enclosing settle
/// scopes. See `FrameKind::DropSafe`. Without the `stream` feature there are
/// no settle scopes, and this just runs `f`.
#[inline]
pub(crate) fn drop_safe<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(feature = "stream")]
    if CURRENT_SCOPE.is_set() {
        return push_frame(FrameKind::DropSafe, f);
    }
    f()
}

/// Call `f` for every scope that applies to an operation submitted from the
/// current poll.
pub(crate) fn for_each_current_scope(mut f: impl FnMut(ScopeId)) {
    if CURRENT_SCOPE.is_set() {
        CURRENT_SCOPE.with(|current| {
            let mut frame = Some(NonNull::from(current));
            #[cfg(feature = "stream")]
            let mut drop_safe = false;
            while let Some(pointer) = frame {
                // Safety: every frame is stack-owned by a currently active
                // `CURRENT_SCOPE.set` call. Parent frames outlive nested calls,
                // and the chain is only walked synchronously during that scope.
                let current = unsafe { pointer.as_ref() };
                match current.kind {
                    FrameKind::Cancel(id) => f(id),
                    #[cfg(feature = "stream")]
                    FrameKind::Settle(id) => {
                        if !drop_safe {
                            f(id);
                        }
                    }
                    #[cfg(feature = "stream")]
                    FrameKind::DropSafe => drop_safe = true,
                }
                frame = current.parent;
            }
        });
    }
}

std::thread_local! {
    // Cancellation sources and tokens are `!Send`, so identities only need to
    // be unique among runtimes created on this thread.
    static NEXT_TABLE_ID: Cell<u64> = const { Cell::new(1) };
}

fn next_table_id() -> u64 {
    NEXT_TABLE_ID.with(|next| {
        let id = next.get();
        next.set(id.checked_add(1).expect("cancellation scope table identity exhausted"));
        id
    })
}

impl ScopeId {
    fn from_parts(table: u64, slot: usize, generation: u32) -> Option<Self> {
        let slot = u32::try_from(slot).ok()?;
        if generation == 0 {
            return None;
        }
        Some(Self {
            table,
            entry: (u64::from(generation) << 32) | u64::from(slot),
        })
    }

    fn slot(self) -> usize {
        (self.entry as u32) as usize
    }

    fn generation(self) -> u32 {
        (self.entry >> 32) as u32
    }
}

#[cfg(test)]
pub(crate) fn current_scope_ids() -> Vec<ScopeId> {
    let mut ids = Vec::new();
    for_each_current_scope(|id| ids.push(id));
    ids
}

enum Scope {
    Active {
        ops: Slab<OpKey>,
        waiters: Slab<Waker>,
    },
    /// Cancellation was requested. Keeps counting the attached operations
    /// that have not completed yet, for [`ScopeTable::in_flight`].
    Cancelled {
        in_flight: usize,
    },
}

/// Identity of one `CancellationToken::cancelled` registration: its index in
/// the scope's waiters.
///
/// It belongs to a single future until that future unsubscribes, so it cannot
/// refer to a later registration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WaiterId(usize);

/// Result of polling a cancellation waiter.
pub(crate) enum SubscribeResult {
    Ready,
    Pending(WaiterId),
}

/// Subscription result plus a waker to drop after releasing the table.
pub(crate) struct ScopeSubscribe {
    pub result: SubscribeResult,
    pub deferred_drop: Option<Waker>,
}

/// The scopes attached to the operation in one slot of the operation table.
#[derive(Default)]
struct Attachments {
    /// The occupant of the slot, while it is attached to any scope.
    key: Option<OpKey>,
    /// Each scope with the index of this operation in the scope's `ops`. The
    /// allocation is kept for the slot's next occupant.
    scopes: Vec<(ScopeId, usize)>,
}

/// Result of attaching an operation to a scope.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum AttachResult {
    /// The operation is registered with an active scope.
    Attached,
    /// The scope is already cancelled or no longer exists.
    Cancelled,
}

/// Ops and waiters snapshotted by [`ScopeTable::cancel`].
pub(crate) struct ScopeCancel {
    pub ops: Vec<OpKey>,
    pub waiters: Vec<Waker>,
}

/// Driver-owned registry of cancellation scopes.
pub(crate) struct ScopeTable {
    id: u64,
    entries: Slab<Scope>,
    generations: Vec<u32>,
    /// Indexed by [`OpKey::slot`].
    attachments: Vec<Attachments>,
}

impl ScopeTable {
    pub(crate) fn new() -> Self {
        Self {
            id: next_table_id(),
            entries: Slab::new(),
            generations: Vec::new(),
            attachments: Vec::new(),
        }
    }

    pub(crate) fn insert(&mut self) -> ScopeId {
        let slot = self.entries.vacant_key();
        if self.generations.len() <= slot {
            self.generations.resize(slot + 1, 1);
        }
        let generation = self.generations[slot];
        let id = ScopeId::from_parts(self.id, slot, generation).expect("scope generation exhausted");
        self.entries.insert(Scope::Active {
            ops: Slab::new(),
            waiters: Slab::new(),
        });
        id
    }

    /// Remove a scope. A missing or stale id is a no-op.
    ///
    /// If the scope was still `Active`, it is cancelled first so the caller
    /// can issue platform cancels for the snapshotted ops.
    pub(crate) fn remove(&mut self, id: ScopeId) -> ScopeCancel {
        let pending = self.cancel(id);
        if self.get(id).is_none() {
            return pending;
        }

        let slot = id.slot();
        let generation = id.generation();
        if generation < u32::MAX {
            let _ = self.entries.try_remove(slot);
            self.generations[slot] = generation + 1;
        }
        pending
    }

    pub(crate) fn is_cancelled(&self, id: ScopeId) -> bool {
        match self.get(id) {
            Some(Scope::Cancelled { .. }) | None => true,
            Some(Scope::Active { .. }) => false,
        }
    }

    /// Mark the scope cancelled and snapshot its ops and waiters.
    ///
    /// Idempotent: a second call returns empty vectors. Does not issue
    /// platform cancellation; the driver does that from the snapshot.
    pub(crate) fn cancel(&mut self, id: ScopeId) -> ScopeCancel {
        let Some(scope) = self.get_mut(id) else {
            return ScopeCancel {
                ops: Vec::new(),
                waiters: Vec::new(),
            };
        };
        let in_flight = match scope {
            Scope::Active { ops, .. } => ops.len(),
            Scope::Cancelled { in_flight } => *in_flight,
        };
        match std::mem::replace(scope, Scope::Cancelled { in_flight }) {
            Scope::Active { ops, waiters } => ScopeCancel {
                ops: ops.into_values().collect(),
                waiters: waiters.into_values().collect(),
            },
            Scope::Cancelled { .. } => ScopeCancel {
                ops: Vec::new(),
                waiters: Vec::new(),
            },
        }
    }

    pub(crate) fn attach(&mut self, id: ScopeId, key: OpKey) -> AttachResult {
        if self.is_cancelled(id) {
            return AttachResult::Cancelled;
        }
        let slot = key.slot().expect("operation key without a slot");
        if self.attachments.len() <= slot {
            self.attachments.resize_with(slot + 1, Attachments::default);
        }
        if let Some(previous) = self.attachments[slot].key
            && previous != key
        {
            // The driver detaches an operation before its slot is reused.
            debug_assert!(false, "operation slot reused while attached");
            self.detach(previous);
        }

        // Nested combinators may name the same scope twice.
        if self.attachments[slot].scopes.iter().any(|(scope, _)| *scope == id) {
            return AttachResult::Attached;
        }
        let Some(Scope::Active { ops, .. }) = self.get_mut(id) else {
            return AttachResult::Cancelled;
        };
        let index = ops.insert(key);
        let attachments = &mut self.attachments[slot];
        attachments.key = Some(key);
        attachments.scopes.push((id, index));
        AttachResult::Attached
    }

    /// Remove an operation from every scope that registered it.
    pub(crate) fn detach(&mut self, key: OpKey) {
        let Some(attachments) = key.slot().and_then(|slot| self.attachments.get_mut(slot)) else {
            return;
        };
        if attachments.key != Some(key) {
            return;
        }
        attachments.key = None;
        // Moved out while the scopes are updated, then returned for reuse.
        let mut scopes = std::mem::take(&mut attachments.scopes);
        for (id, index) in scopes.drain(..) {
            match self.get_mut(id) {
                Some(Scope::Active { ops, .. }) => {
                    let removed = ops.try_remove(index);
                    debug_assert_eq!(removed, Some(key));
                }
                Some(Scope::Cancelled { in_flight }) => *in_flight = in_flight.saturating_sub(1),
                None => {}
            }
        }
        if let Some(attachments) = key.slot().and_then(|slot| self.attachments.get_mut(slot)) {
            attachments.scopes = scopes;
        }
    }

    /// Number of attached operations that have not completed yet, before or
    /// after cancellation. A missing or stale id has none.
    #[cfg(feature = "stream")]
    pub(crate) fn in_flight(&self, id: ScopeId) -> usize {
        match self.get(id) {
            Some(Scope::Active { ops, .. }) => ops.len(),
            Some(Scope::Cancelled { in_flight }) => *in_flight,
            None => 0,
        }
    }

    /// Register or update a waker for `CancellationToken::cancelled`.
    pub(crate) fn subscribe(&mut self, id: ScopeId, registration: Option<WaiterId>, waker: Waker) -> ScopeSubscribe {
        if let Some(registration) = registration {
            match self.get_mut(id) {
                Some(Scope::Cancelled { .. }) | None => {
                    return ScopeSubscribe {
                        result: SubscribeResult::Ready,
                        deferred_drop: Some(waker),
                    };
                }
                Some(Scope::Active { waiters, .. }) => {
                    if let Some(registered) = waiters.get_mut(registration.0) {
                        let replaced = if registered.will_wake(&waker) {
                            waker
                        } else {
                            std::mem::replace(registered, waker)
                        };
                        return ScopeSubscribe {
                            result: SubscribeResult::Pending(registration),
                            deferred_drop: Some(replaced),
                        };
                    }
                }
            }
        }

        match self.get_mut(id) {
            Some(Scope::Cancelled { .. }) | None => ScopeSubscribe {
                result: SubscribeResult::Ready,
                deferred_drop: Some(waker),
            },
            Some(Scope::Active { waiters, .. }) => {
                let registration = WaiterId(waiters.insert(waker));
                ScopeSubscribe {
                    result: SubscribeResult::Pending(registration),
                    deferred_drop: None,
                }
            }
        }
    }

    /// Remove a dropped `CancellationToken::cancelled` waiter.
    pub(crate) fn unsubscribe(&mut self, id: ScopeId, registration: WaiterId) -> Option<Waker> {
        if let Some(Scope::Active { waiters, .. }) = self.get_mut(id) {
            waiters.try_remove(registration.0)
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(crate) fn waiter_count(&self, id: ScopeId) -> usize {
        match self.get(id) {
            Some(Scope::Active { waiters, .. }) => waiters.len(),
            Some(Scope::Cancelled { .. }) | None => 0,
        }
    }

    fn get(&self, id: ScopeId) -> Option<&Scope> {
        if id.table != self.id {
            return None;
        }
        let slot = id.slot();
        let generation = id.generation();
        if self.generations.get(slot) != Some(&generation) {
            return None;
        }
        self.entries.get(slot)
    }

    fn get_mut(&mut self, id: ScopeId) -> Option<&mut Scope> {
        if id.table != self.id {
            return None;
        }
        let slot = id.slot();
        let generation = id.generation();
        if self.generations.get(slot) != Some(&generation) {
            return None;
        }
        self.entries.get_mut(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::op_table::OpTable;

    fn fake_key(label: &'static str) -> OpKey {
        // Each test gets its own table so keys only need to be distinct within
        // one case. The table is leaked into the key value, not retained.
        let mut table = OpTable::new(4).unwrap();
        table.insert(label).unwrap()
    }

    #[test]
    fn cancel_is_idempotent_and_sticky() {
        let mut table = ScopeTable::new();
        let id = table.insert();
        assert!(!table.is_cancelled(id));

        let first = table.cancel(id);
        assert!(first.ops.is_empty());
        assert!(table.is_cancelled(id));

        let second = table.cancel(id);
        assert!(second.ops.is_empty());
        assert!(second.waiters.is_empty());
        assert!(table.is_cancelled(id));
    }

    #[test]
    fn attach_then_cancel_snapshots_the_op() {
        let mut table = ScopeTable::new();
        let id = table.insert();
        let key = fake_key("op");

        assert_eq!(table.attach(id, key), AttachResult::Attached);
        let cancelled = table.cancel(id);
        assert_eq!(cancelled.ops, vec![key]);
        assert_eq!(table.attach(id, fake_key("later")), AttachResult::Cancelled);
    }

    #[test]
    fn detach_removes_the_op_from_an_active_scope() {
        let mut table = ScopeTable::new();
        let id = table.insert();
        let key = fake_key("op");

        assert_eq!(table.attach(id, key), AttachResult::Attached);
        table.detach(key);
        assert!(table.cancel(id).ops.is_empty());
    }

    #[test]
    fn detach_after_cancel_is_a_no_op_on_the_empty_set() {
        let mut table = ScopeTable::new();
        let id = table.insert();
        let key = fake_key("op");
        table.attach(id, key);
        let _ = table.cancel(id);
        table.detach(key);
        assert!(table.is_cancelled(id));
    }

    #[test]
    fn detaching_leaves_other_ops_attached_when_slots_and_indexes_are_reused() {
        let mut table = ScopeTable::new();
        let (outer, inner) = (table.insert(), table.insert());
        let mut ops = OpTable::new(4).unwrap();
        let (first, second) = (ops.insert("first").unwrap(), ops.insert("second").unwrap());
        for key in [first, second] {
            for id in [outer, inner, outer] {
                assert_eq!(table.attach(id, key), AttachResult::Attached);
            }
        }

        table.detach(first);
        ops.remove(first);
        // Takes both the operation slot and the scope index of `first`.
        let third = ops.insert("third").unwrap();
        assert_eq!(third.slot(), first.slot());
        assert_eq!(table.attach(inner, third), AttachResult::Attached);
        // A late second detach of `first` must not touch its successor.
        table.detach(first);

        assert_eq!(table.cancel(outer).ops, vec![second]);
        let mut cancelled = table.cancel(inner).ops;
        cancelled.sort_by_key(|key| key.slot());
        assert_eq!(cancelled, vec![third, second]);
    }

    #[cfg(feature = "stream")]
    #[test]
    fn in_flight_counts_ops_until_they_detach_even_after_cancel() {
        let mut table = ScopeTable::new();
        let id = table.insert();
        let mut ops = OpTable::new(4).unwrap();
        let (first, second) = (ops.insert("first").unwrap(), ops.insert("second").unwrap());
        table.attach(id, first);
        table.attach(id, second);
        assert_eq!(table.in_flight(id), 2);

        let _ = table.cancel(id);
        assert_eq!(table.in_flight(id), 2);
        table.detach(first);
        assert_eq!(table.in_flight(id), 1);
        table.detach(second);
        assert_eq!(table.in_flight(id), 0);

        let _ = table.remove(id);
        assert_eq!(table.in_flight(id), 0);
    }

    #[test]
    fn nested_scopes_both_track_the_same_op() {
        let mut table = ScopeTable::new();
        let a = table.insert();
        let b = table.insert();
        let key = fake_key("op");

        assert_eq!(table.attach(a, key), AttachResult::Attached);
        assert_eq!(table.attach(b, key), AttachResult::Attached);

        let cancelled_a = table.cancel(a);
        assert_eq!(cancelled_a.ops, vec![key]);
        // The inverse map still lists both until detach; `b` still has the key.
        let cancelled_b = table.cancel(b);
        assert_eq!(cancelled_b.ops, vec![key]);
    }

    #[test]
    fn dropped_scope_generation_does_not_alias_a_reuse() {
        let mut table = ScopeTable::new();
        let first = table.insert();
        let _ = table.remove(first);

        let second = table.insert();
        assert_ne!(first, second);
        assert!(table.is_cancelled(first));
        assert!(!table.is_cancelled(second));
        assert_eq!(table.attach(first, fake_key("stale")), AttachResult::Cancelled);
        assert_eq!(table.attach(second, fake_key("fresh")), AttachResult::Attached);
    }

    #[test]
    fn missing_scope_is_cancelled() {
        let mut table = ScopeTable::new();
        let mut other = ScopeTable::new();
        let id = other.insert();
        assert!(table.is_cancelled(id));
        assert!(matches!(
            table.subscribe(id, None, std::task::Waker::noop().clone()).result,
            SubscribeResult::Ready
        ));
    }

    #[test]
    fn subscribe_on_cancelled_scope_completes_immediately() {
        let mut table = ScopeTable::new();
        let id = table.insert();
        let _ = table.cancel(id);
        assert!(matches!(
            table.subscribe(id, None, std::task::Waker::noop().clone()).result,
            SubscribeResult::Ready
        ));
    }

    #[test]
    fn unsubscribe_releases_waiter() {
        let mut table = ScopeTable::new();
        let id = table.insert();
        let registration = match table.subscribe(id, None, std::task::Waker::noop().clone()).result {
            SubscribeResult::Pending(registration) => registration,
            SubscribeResult::Ready => panic!("active scope completed a waiter"),
        };
        assert_eq!(table.waiter_count(id), 1);

        drop(table.unsubscribe(id, registration));
        assert_eq!(table.waiter_count(id), 0);
        assert!(table.cancel(id).waiters.is_empty());
    }
}
