// Portions of this file are adapted from Tokio (https://github.com/tokio-rs/tokio),
// Copyright (c) Tokio Contributors, licensed under the MIT license.
// See THIRD_PARTY_LICENSES at the root of the karmaio crate.

//! An intrusive doubly linked list.
//!
//! Waiter queues for every synchronization primitive are built from this list.
//! Nodes live inside pinned futures, so registering a waiter allocates nothing
//! and removing a cancelled waiter is O(1).
//!
//! Most operations are `unsafe`: the caller must guarantee that a node is
//! pinned for as long as it is linked, and that a node passed to
//! [`LinkedList::remove`] is linked into that list (or into no list).

use std::{cell::UnsafeCell, fmt, marker::PhantomPinned, mem::ManuallyDrop, ptr::NonNull};

/// An intrusive linked list.
///
/// The list does not own its nodes and is not emptied on drop. Every owner
/// must unlink its nodes before the list goes away.
pub(crate) struct LinkedList<L: Link> {
    head: Option<NonNull<L::Target>>,
    tail: Option<NonNull<L::Target>>,
}

// SAFETY: the list only stores pointers to `L::Target`; sending or sharing the
// list is sound exactly when sending or sharing the targets is.
unsafe impl<L: Link> Send for LinkedList<L> where L::Target: Send {}
// SAFETY: see the `Send` impl above.
unsafe impl<L: Link> Sync for LinkedList<L> where L::Target: Sync {}

/// Describes how a type is tracked within a linked list.
///
/// Accessing the list pointers is decoupled from the entry type so one type
/// can be stored in several lists.
///
/// # Safety
///
/// Implementations must guarantee that `Target` values are pinned: once a node
/// is inserted it must not move until it has been removed.
pub(crate) unsafe trait Link {
    /// Handle to a list entry, usually a pointer-like type.
    type Handle;

    /// The node type.
    type Target;

    /// Converts a handle into a raw pointer without consuming it.
    fn as_raw(handle: &Self::Handle) -> NonNull<Self::Target>;

    /// Converts a raw pointer back into a handle.
    ///
    /// # Safety
    ///
    /// `ptr` must have been produced by [`Link::as_raw`] for a handle that is
    /// still logically owned by the list.
    unsafe fn from_raw(ptr: NonNull<Self::Target>) -> Self::Handle;

    /// Returns the list pointers of a node.
    ///
    /// # Safety
    ///
    /// `target` must be valid. The returned pointer must carry the same
    /// provenance as `target`: implementations must not create an intermediate
    /// reference (use `&raw mut` projections).
    unsafe fn pointers(target: NonNull<Self::Target>) -> NonNull<Pointers<Self::Target>>;
}

/// Previous and next pointers embedded in a node.
pub(crate) struct Pointers<T> {
    inner: UnsafeCell<PointersInner<T>>,
}

/// The pointer fields are never accessed through references. A reference to a
/// field of an `Unpin` type would be given the `noalias` attribute while other
/// nodes still hold raw pointers to it, so all access goes through raw pointer
/// reads and writes. `PhantomPinned` keeps the type `!Unpin`.
///
/// See <https://github.com/rust-lang/rust/pull/82834>.
struct PointersInner<T> {
    prev: Option<NonNull<T>>,
    next: Option<NonNull<T>>,
    _pin: PhantomPinned,
}

// SAFETY: `Pointers` is only an address pair; it is as thread-safe as the
// nodes it points to.
unsafe impl<T: Send> Send for Pointers<T> {}
// SAFETY: see the `Send` impl above.
unsafe impl<T: Sync> Sync for Pointers<T> {}

impl<L: Link> LinkedList<L> {
    /// Creates an empty linked list.
    pub(crate) const fn new() -> Self {
        Self { head: None, tail: None }
    }

    /// Inserts `val` at the front of the list.
    pub(crate) fn push_front(&mut self, val: L::Handle) {
        // The list takes logical ownership of the handle.
        let val = ManuallyDrop::new(val);
        let ptr = L::as_raw(&val);
        assert_ne!(self.head, Some(ptr), "node is already the list head");

        // SAFETY: `ptr` comes from a live, pinned handle and the current head
        // (if any) is a node owned by this list.
        unsafe {
            let node = L::pointers(ptr).as_mut();
            node.set_next(self.head);
            node.set_prev(None);

            if let Some(head) = self.head {
                L::pointers(head).as_mut().set_prev(Some(ptr));
            }
        }

        self.head = Some(ptr);
        if self.tail.is_none() {
            self.tail = Some(ptr);
        }
    }

    /// Removes and returns the first element, or `None` if the list is empty.
    pub(crate) fn pop_front(&mut self) -> Option<L::Handle> {
        let head = self.head?;

        // SAFETY: `head` and its neighbours are nodes owned by this list.
        unsafe {
            let next = L::pointers(head).as_ref().get_next();
            self.head = next;

            match next {
                Some(next) => L::pointers(next).as_mut().set_prev(None),
                None => self.tail = None,
            }

            let node = L::pointers(head).as_mut();
            node.set_prev(None);
            node.set_next(None);

            Some(L::from_raw(head))
        }
    }

    /// Removes and returns the last element, or `None` if the list is empty.
    pub(crate) fn pop_back(&mut self) -> Option<L::Handle> {
        let last = self.tail?;

        // SAFETY: `last` and its neighbours are nodes owned by this list.
        unsafe {
            let prev = L::pointers(last).as_ref().get_prev();
            self.tail = prev;

            match prev {
                Some(prev) => L::pointers(prev).as_mut().set_next(None),
                None => self.head = None,
            }

            let node = L::pointers(last).as_mut();
            node.set_prev(None);
            node.set_next(None);

            Some(L::from_raw(last))
        }
    }

    /// Returns `true` if the list contains no nodes.
    pub(crate) fn is_empty(&self) -> bool {
        if self.head.is_some() {
            return false;
        }

        assert!(self.tail.is_none(), "list tail is set while the head is empty");
        true
    }

    /// Returns a reference to the last node, if any.
    pub(crate) fn last(&self) -> Option<&L::Target> {
        let tail = self.tail?;
        // SAFETY: the tail is a node owned by this list and stays pinned while
        // linked; the returned borrow is tied to `&self`.
        Some(unsafe { tail.as_ref() })
    }

    /// Removes `node` from the list and returns its handle.
    ///
    /// Returns `None` when `node` is not linked into this list.
    ///
    /// # Safety
    ///
    /// Exactly one of the following must hold:
    /// - `node` is currently linked into `self`,
    /// - `node` is not linked into any list,
    /// - `node` is linked into a [`GuardedLinkedList`] that the caller has
    ///   exclusive access to (used by `Notify::notify_waiters`).
    pub(crate) unsafe fn remove(&mut self, node: NonNull<L::Target>) -> Option<L::Handle> {
        // SAFETY: the caller guarantees `node` is valid and that its
        // neighbours are owned by a list we may mutate.
        unsafe {
            let prev = L::pointers(node).as_ref().get_prev();
            let next = L::pointers(node).as_ref().get_next();

            if let Some(prev) = prev {
                debug_assert_eq!(L::pointers(prev).as_ref().get_next(), Some(node));
                L::pointers(prev).as_mut().set_next(next);
            } else {
                if self.head != Some(node) {
                    return None;
                }
                self.head = next;
            }

            if let Some(next) = next {
                debug_assert_eq!(L::pointers(next).as_ref().get_prev(), Some(node));
                L::pointers(next).as_mut().set_prev(prev);
            } else {
                // This may be the last item in the list.
                if self.tail != Some(node) {
                    return None;
                }
                self.tail = prev;
            }

            let pointers = L::pointers(node).as_mut();
            pointers.set_next(None);
            pointers.set_prev(None);

            Some(L::from_raw(node))
        }
    }

    /// Turns the list into a [`GuardedLinkedList`] by linking `guard_handle`
    /// with the head and tail nodes.
    ///
    /// Like every other node, the guard node must stay pinned while the
    /// guarded list is alive.
    pub(crate) fn into_guarded(self, guard_handle: L::Handle) -> GuardedLinkedList<L> {
        let guard_handle = ManuallyDrop::new(guard_handle);
        let guard = L::as_raw(&guard_handle);

        // SAFETY: `guard` comes from a live pinned handle and `head`/`tail`
        // are nodes owned by this list, which is consumed here.
        unsafe {
            if let Some(head) = self.head {
                debug_assert!(L::pointers(head).as_ref().get_prev().is_none());
                L::pointers(head).as_mut().set_prev(Some(guard));
                L::pointers(guard).as_mut().set_next(Some(head));

                let tail = self.tail.expect("non-empty list has a tail");
                debug_assert!(L::pointers(tail).as_ref().get_next().is_none());
                L::pointers(tail).as_mut().set_next(Some(guard));
                L::pointers(guard).as_mut().set_prev(Some(tail));
            } else {
                L::pointers(guard).as_mut().set_prev(Some(guard));
                L::pointers(guard).as_mut().set_next(Some(guard));
            }
        }

        GuardedLinkedList { guard }
    }
}

impl<L: Link> fmt::Debug for LinkedList<L> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkedList")
            .field("head", &self.head)
            .field("tail", &self.tail)
            .finish()
    }
}

impl<L: Link> Default for LinkedList<L> {
    fn default() -> Self {
        Self::new()
    }
}

/// A circular intrusive list anchored by a guard node.
///
/// Every pointer of every linked node, including the guard, is `Some`. An
/// empty list is a guard node pointing at itself. Waiters moved into a guarded
/// list can still unlink themselves through [`LinkedList::remove`] while the
/// owner holds the lock that protects the list.
pub(crate) struct GuardedLinkedList<L: Link> {
    guard: NonNull<L::Target>,
}

impl<L: Link> GuardedLinkedList<L> {
    fn tail(&self) -> Option<NonNull<L::Target>> {
        // SAFETY: the guard node is pinned for the lifetime of the list and its
        // pointers are always `Some`.
        let tail = unsafe { L::pointers(self.guard).as_ref().get_prev() }.expect("guard node is always linked");

        // A guard that points at itself means the list is empty.
        (tail != self.guard).then_some(tail)
    }

    /// Removes and returns the last element, or `None` if the list is empty.
    pub(crate) fn pop_back(&mut self) -> Option<L::Handle> {
        let last = self.tail()?;

        // SAFETY: `last` is a node linked into this guarded list, and its
        // predecessor is either another linked node or the guard.
        unsafe {
            let before_last = L::pointers(last)
                .as_ref()
                .get_prev()
                .expect("guarded list node is always linked");
            L::pointers(self.guard).as_mut().set_prev(Some(before_last));
            L::pointers(before_last).as_mut().set_next(Some(self.guard));

            let node = L::pointers(last).as_mut();
            node.set_prev(None);
            node.set_next(None);

            Some(L::from_raw(last))
        }
    }
}

impl<T> Pointers<T> {
    /// Creates an unlinked set of pointers.
    pub(crate) const fn new() -> Self {
        Self {
            inner: UnsafeCell::new(PointersInner {
                prev: None,
                next: None,
                _pin: PhantomPinned,
            }),
        }
    }

    pub(crate) fn get_prev(&self) -> Option<NonNull<T>> {
        // SAFETY: the field is read through a raw projection, never a reference.
        unsafe { (&raw const (*self.inner.get()).prev).read() }
    }

    pub(crate) fn get_next(&self) -> Option<NonNull<T>> {
        // SAFETY: the field is read through a raw projection, never a reference.
        unsafe { (&raw const (*self.inner.get()).next).read() }
    }

    fn set_prev(&mut self, value: Option<NonNull<T>>) {
        // SAFETY: we hold `&mut self`; the write goes through a raw projection.
        unsafe { (&raw mut (*self.inner.get()).prev).write(value) }
    }

    fn set_next(&mut self, value: Option<NonNull<T>>) {
        // SAFETY: we hold `&mut self`; the write goes through a raw projection.
        unsafe { (&raw mut (*self.inner.get()).next).write(value) }
    }
}

impl<T> fmt::Debug for Pointers<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pointers")
            .field("prev", &self.get_prev())
            .field("next", &self.get_next())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;

    use super::*;

    #[derive(Debug)]
    #[repr(C)]
    struct Entry {
        pointers: Pointers<Entry>,
        val: i32,
    }

    // SAFETY: entries are always boxed and pinned in these tests.
    unsafe impl<'a> Link for &'a Entry {
        type Handle = Pin<&'a Entry>;
        type Target = Entry;

        fn as_raw(handle: &Pin<&'_ Entry>) -> NonNull<Entry> {
            NonNull::from(handle.get_ref())
        }

        unsafe fn from_raw(ptr: NonNull<Entry>) -> Pin<&'a Entry> {
            // SAFETY: `ptr` came from a pinned `&'a Entry`.
            unsafe { Pin::new_unchecked(&*ptr.as_ptr()) }
        }

        unsafe fn pointers(target: NonNull<Entry>) -> NonNull<Pointers<Entry>> {
            // `Entry` is `repr(C)` with `pointers` first.
            target.cast()
        }
    }

    fn entry(val: i32) -> Pin<Box<Entry>> {
        Box::pin(Entry {
            pointers: Pointers::new(),
            val,
        })
    }

    fn ptr(r: &Pin<Box<Entry>>) -> NonNull<Entry> {
        r.as_ref().get_ref().into()
    }

    fn collect_list(list: &mut LinkedList<&'_ Entry>) -> Vec<i32> {
        std::iter::from_fn(|| list.pop_back().map(|entry| entry.val)).collect()
    }

    fn push_all<'a>(list: &mut LinkedList<&'a Entry>, entries: &[Pin<&'a Entry>]) {
        for entry in entries {
            list.push_front(*entry);
        }
    }

    fn assert_clean(entry: &Pin<Box<Entry>>) {
        assert!(entry.pointers.get_next().is_none());
        assert!(entry.pointers.get_prev().is_none());
    }

    #[test]
    fn const_new() {
        const _: LinkedList<&Entry> = LinkedList::new();
    }

    #[test]
    fn push_and_drain() {
        let (a, b, c) = (entry(5), entry(7), entry(31));
        let mut list = LinkedList::new();
        assert!(list.is_empty());

        list.push_front(a.as_ref());
        assert!(!list.is_empty());
        list.push_front(b.as_ref());
        list.push_front(c.as_ref());

        assert_eq!(collect_list(&mut list), [5, 7, 31]);
        assert!(list.is_empty());
    }

    #[test]
    fn push_pop_push_pop() {
        let (a, b) = (entry(5), entry(7));
        let mut list = LinkedList::<&Entry>::new();

        list.push_front(a.as_ref());
        assert_eq!(list.pop_back().unwrap().val, 5);
        assert!(list.is_empty());

        list.push_front(b.as_ref());
        assert_eq!(list.pop_front().unwrap().val, 7);
        assert!(list.is_empty());
        assert!(list.pop_back().is_none());
    }

    #[test]
    fn remove_first_middle_last() {
        let (a, b, c) = (entry(5), entry(7), entry(31));

        for (target, expected) in [(&a, vec![31, 7]), (&b, vec![31, 5]), (&c, vec![7, 5])] {
            let mut list = LinkedList::new();
            push_all(&mut list, &[c.as_ref(), b.as_ref(), a.as_ref()]);

            // SAFETY: every entry is either in `list` or unlinked.
            unsafe {
                assert!(list.remove(ptr(target)).is_some());
                assert!(list.remove(ptr(target)).is_none(), "a node cannot be removed twice");
            }
            assert_clean(target);
            assert_eq!(collect_list(&mut list), expected);
        }
    }

    #[test]
    fn remove_only_and_missing() {
        let (a, b) = (entry(5), entry(7));

        let mut list = LinkedList::new();
        push_all(&mut list, &[a.as_ref()]);
        // SAFETY: `a` is linked into `list`; `b` is unlinked.
        unsafe {
            assert!(list.remove(ptr(&b)).is_none());
            assert!(list.remove(ptr(&a)).is_some());
        }
        assert!(list.is_empty());
        assert_clean(&a);
    }

    #[test]
    fn last_returns_tail() {
        let (a, b) = (entry(1), entry(2));
        let mut list = LinkedList::new();
        assert!(list.last().is_none());
        push_all(&mut list, &[a.as_ref(), b.as_ref()]);
        assert_eq!(list.last().unwrap().val, 1);
        while list.pop_front().is_some() {}
    }

    #[test]
    fn guarded_list_pops_from_the_back() {
        let (guard, a, b) = (entry(0), entry(1), entry(2));
        let mut list = LinkedList::new();
        push_all(&mut list, &[a.as_ref(), b.as_ref()]);

        let mut guarded = list.into_guarded(guard.as_ref());
        assert_eq!(guarded.pop_back().unwrap().val, 1);
        assert_eq!(guarded.pop_back().unwrap().val, 2);
        assert!(guarded.pop_back().is_none());
    }
}
