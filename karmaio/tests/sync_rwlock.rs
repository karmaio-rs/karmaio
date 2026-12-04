#![cfg(all(feature = "sync", feature = "macros"))]

#[path = "common/mock_task.rs"]
#[macro_use]
mod mock_task;

use mock_task::spawn;

flavor_tests! {
    use sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

    #[test]
    fn readers_share_the_lock() {
        let lock = RwLock::new(1);
        let first = assert_ready!(spawn(lock.read()).poll());
        let second = assert_ready!(spawn(lock.read()).poll());
        assert_eq!(*first + *second, 2);
    }

    #[test]
    fn a_writer_waits_for_readers_and_blocks_new_ones() {
        let lock = RwLock::new(1);
        let reader = assert_ready!(spawn(lock.read()).poll());

        let mut writer = spawn(lock.write());
        assert_pending!(writer.poll());
        // Writers are preferred: a reader queued after a writer waits too.
        let mut late_reader = spawn(lock.read());
        assert_pending!(late_reader.poll());

        drop(reader);
        assert!(writer.is_woken());
        let mut guard = assert_ready!(writer.poll());
        *guard = 2;
        drop(guard);

        assert!(late_reader.is_woken());
        assert_eq!(*assert_ready!(late_reader.poll()), 2);
    }

    #[test]
    fn try_variants_respect_the_holders() {
        let lock = RwLock::new(0);
        let reader = lock.try_read().unwrap();
        assert!(lock.try_write().is_err());
        drop(reader);

        let writer = lock.try_write().unwrap();
        assert!(lock.try_read().is_err());
        drop(writer);
    }

    #[test]
    fn write_guards_downgrade_and_map() {
        let lock = RwLock::new((1, 2));
        let mut second = RwLockWriteGuard::map(assert_ready!(spawn(lock.write()).poll()), |pair| &mut pair.1);
        *second = 5;
        drop(second);

        let guard = assert_ready!(spawn(lock.write()).poll());
        let reader = guard.downgrade();
        // Other readers may join once the writer downgraded.
        assert_eq!(*lock.try_read().unwrap(), (1, 5));
        assert_eq!(RwLockReadGuard::map(reader, |pair| &pair.0).to_owned(), 1);
    }

    #[test]
    fn owned_guards_keep_the_lock_alive() {
        let lock = Ptr::new(RwLock::new(String::from("a")));
        let mut writer = assert_ready!(spawn(Ptr::clone(&lock).write_owned()).poll());
        writer.push('b');
        drop(writer);

        let reader = assert_ready!(spawn(Ptr::clone(&lock).read_owned()).poll());
        drop(lock);
        assert_eq!(*reader, "ab");
    }
}
