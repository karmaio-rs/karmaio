// Stress tests for the thread-safe sync primitives: several OS threads, each
// driving its own karmaio runtime, contend on the same primitive. Wake-ups
// cross runtimes, so these exercise the remote wake path as well.

#![cfg(feature = "sync")]

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use karmaio::{
    Runtime,
    runtime::spawn_local,
    sync::shared::{Mutex, Notify, RwLock, Semaphore, broadcast, mpsc},
};

/// Suspends the current task once, letting the runtime run its other tasks.
async fn yield_now() {
    let mut yielded = false;
    std::future::poll_fn(|cx| {
        if std::mem::replace(&mut yielded, true) {
            std::task::Poll::Ready(())
        } else {
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    })
    .await;
}

const THREADS: usize = 4;
const TASKS_PER_THREAD: usize = 8;
const ITERATIONS: usize = 200;

/// Runs `task(thread_index, task_index)` as `TASKS_PER_THREAD` tasks on each of
/// `THREADS` runtimes, and waits for all of them.
fn run_on_runtimes<F, Fut>(task: F)
where
    F: Fn(usize, usize) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = ()> + 'static,
{
    let task = Arc::new(task);
    let threads: Vec<_> = (0..THREADS)
        .map(|thread_index| {
            let task = Arc::clone(&task);
            thread::spawn(move || {
                Runtime::new().unwrap().block_on(async move {
                    let handles: Vec<_> = (0..TASKS_PER_THREAD)
                        .map(|task_index| spawn_local(task(thread_index, task_index)))
                        .collect();
                    for handle in handles {
                        handle.await.unwrap();
                    }
                });
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}

#[test]
fn mutex_counts_every_increment_across_runtimes() {
    let counter = Arc::new(Mutex::new(0usize));
    let shared = Arc::clone(&counter);
    run_on_runtimes(move |_, _| {
        let counter = Arc::clone(&shared);
        async move {
            for _ in 0..ITERATIONS {
                let mut guard = counter.lock().await;
                let seen = *guard;
                // Hold the lock across a suspension point so other tasks queue up.
                yield_now().await;
                *guard = seen + 1;
            }
        }
    });
    assert_eq!(*counter.try_lock().unwrap(), THREADS * TASKS_PER_THREAD * ITERATIONS);
}

#[test]
fn owned_mutex_guards_are_released_on_other_threads() {
    let mutex = Arc::new(Mutex::new(0usize));
    let (sender, receiver) = std::sync::mpsc::channel();

    let releaser = thread::spawn(move || {
        for guard in receiver {
            let mut guard: karmaio::sync::shared::OwnedMutexGuard<usize> = guard;
            *guard += 1;
        }
    });

    let lockers: Vec<_> = (0..THREADS)
        .map(|_| {
            let mutex = Arc::clone(&mutex);
            let sender = sender.clone();
            thread::spawn(move || {
                Runtime::new().unwrap().block_on(async move {
                    for _ in 0..ITERATIONS {
                        // The previous guard is dropped by the releaser thread, which wakes
                        // this runtime from outside.
                        let guard = Arc::clone(&mutex).lock_owned().await;
                        sender.send(guard).unwrap();
                    }
                });
            })
        })
        .collect();
    drop(sender);
    for locker in lockers {
        locker.join().unwrap();
    }
    releaser.join().unwrap();

    assert_eq!(*mutex.try_lock().unwrap(), THREADS * ITERATIONS);
}

#[test]
fn semaphore_never_exceeds_its_permits_across_runtimes() {
    const PERMITS: usize = 3;
    let semaphore = Arc::new(Semaphore::new(PERMITS));
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));

    let (semaphore2, active2, peak2) = (Arc::clone(&semaphore), Arc::clone(&active), Arc::clone(&peak));
    run_on_runtimes(move |_, task_index| {
        let (semaphore, active, peak) = (Arc::clone(&semaphore2), Arc::clone(&active2), Arc::clone(&peak2));
        async move {
            for _ in 0..ITERATIONS {
                let _permit = semaphore.acquire_many(1 + (task_index % 2) as u32).await.unwrap();
                let now = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                yield_now().await;
                active.fetch_sub(1, Ordering::SeqCst);
            }
        }
    });

    assert!(peak.load(Ordering::SeqCst) <= PERMITS);
    assert_eq!(semaphore.available_permits(), PERMITS);
}

#[test]
fn notify_ping_pongs_between_runtimes() {
    let ping = Arc::new(Notify::new());
    let pong = Arc::new(Notify::new());

    let (ping2, pong2) = (Arc::clone(&ping), Arc::clone(&pong));
    let responder = thread::spawn(move || {
        Runtime::new().unwrap().block_on(async move {
            for _ in 0..ITERATIONS * 10 {
                ping2.notified().await;
                pong2.notify_one();
            }
        });
    });

    Runtime::new().unwrap().block_on(async move {
        for _ in 0..ITERATIONS * 10 {
            // `notify_one` stores a permit if the responder is not waiting yet, so no
            // round is lost.
            ping.notify_one();
            pong.notified().await;
        }
    });
    responder.join().unwrap();
}

#[test]
fn blocking_and_async_lockers_share_a_mutex() {
    let counter = Arc::new(Mutex::new(0usize));

    let blocking: Vec<_> = (0..THREADS)
        .map(|_| {
            let counter = Arc::clone(&counter);
            thread::spawn(move || {
                for _ in 0..ITERATIONS {
                    *counter.blocking_lock() += 1;
                }
            })
        })
        .collect();

    let shared = Arc::clone(&counter);
    run_on_runtimes(move |_, _| {
        let counter = Arc::clone(&shared);
        async move {
            for _ in 0..ITERATIONS {
                *counter.lock().await += 1;
            }
        }
    });
    for thread in blocking {
        thread.join().unwrap();
    }

    let expected = THREADS * ITERATIONS + THREADS * TASKS_PER_THREAD * ITERATIONS;
    assert_eq!(*counter.blocking_lock(), expected);
}

#[test]
fn mpsc_delivers_every_message_across_runtimes() {
    let (tx, mut rx) = mpsc::channel(16);
    let senders: Vec<_> = (0..THREADS)
        .map(|thread_index| {
            let tx = tx.clone();
            thread::spawn(move || {
                Runtime::new().unwrap().block_on(async move {
                    for i in 0..ITERATIONS * 10 {
                        tx.send((thread_index, i)).await.unwrap();
                    }
                });
            })
        })
        .collect();
    drop(tx);

    let mut next = [0; THREADS];
    Runtime::new().unwrap().block_on(async {
        while let Some((thread_index, i)) = rx.recv().await {
            // Messages from one sender arrive in order.
            assert_eq!(i, next[thread_index]);
            next[thread_index] += 1;
        }
    });
    for sender in senders {
        sender.join().unwrap();
    }
    assert!(next.iter().all(|&count| count == ITERATIONS * 10));
}

#[test]
fn rwlock_writers_and_readers_agree_across_runtimes() {
    // Writers keep both halves equal; readers must never see them differ.
    let lock = Arc::new(RwLock::new((0usize, 0usize)));
    let shared = Arc::clone(&lock);
    run_on_runtimes(move |_, task_index| {
        let lock = Arc::clone(&shared);
        async move {
            for _ in 0..ITERATIONS {
                if task_index % 2 == 0 {
                    let mut pair = lock.write().await;
                    pair.0 += 1;
                    yield_now().await;
                    pair.1 += 1;
                } else {
                    let pair = lock.read().await;
                    assert_eq!(pair.0, pair.1);
                }
            }
        }
    });
    let writers = THREADS * TASKS_PER_THREAD / 2;
    assert_eq!(*lock.try_read().unwrap(), (writers * ITERATIONS, writers * ITERATIONS));
}

#[test]
fn broadcast_reaches_receivers_on_every_runtime() {
    let (tx, _) = broadcast::channel(ITERATIONS);
    let receivers: Vec<_> = (0..THREADS)
        .map(|_| {
            let mut rx = tx.subscribe();
            thread::spawn(move || {
                Runtime::new().unwrap().block_on(async move {
                    let mut sum = 0;
                    while let Ok(value) = rx.recv().await {
                        sum += value;
                    }
                    sum
                })
            })
        })
        .collect();

    Runtime::new().unwrap().block_on(async move {
        for i in 0..ITERATIONS {
            tx.send(i).unwrap();
            yield_now().await;
        }
    });
    let expected: usize = (0..ITERATIONS).sum();
    for receiver in receivers {
        assert_eq!(receiver.join().unwrap(), expected);
    }
}
