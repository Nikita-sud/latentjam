// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A small persistent thread pool owned by a session.
//!
//! The threads are started on the first parallel call, sleep parked when there is nothing for them
//! (no CPU while idle; a call wakes only the threads it needs) and are stopped and joined when the
//! session is dropped. A call to [`Workers::run`] hands out task numbers `0..tasks` to the calling
//! thread and the workers, whoever is free takes the next one, and returns after every task has
//! finished, so the job may borrow from the caller's stack the way `std::thread::scope` allows.
//! Which thread runs which task never changes a result: every task writes its own part of the
//! output with the same arithmetic.
//!
//! The caller never waits for a worker that is still waking up: it starts on the tasks at once, and
//! when none are left it closes the job, after which nobody can join, and waits only for the
//! workers that did join. A wake-up takes about as long as a small operator, so a worker that comes
//! too late for one job finds the next one instead.

use std::cell::UnsafeCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, Thread};

/// A job as seen by the workers: a borrowed closure with its lifetime erased, its task count, and
/// the thread that waits for it.
struct Job {
    f: Option<*const (dyn Fn(usize) + Sync + 'static)>,
    tasks: usize,
    caller: Option<Thread>,
}

// The state of the pool in one word, so that joining, closing and leaving a job are one atomic step
// each: two flags about the job, one about the pool, and two counts.
/// Workers may join the job.
const OPEN: usize = 1;
/// The caller sleeps until the last worker has left.
const WAITING: usize = 2;
/// The pool is being dropped.
const QUIT: usize = 4;
/// One more worker may join (a count, 12 bits).
const SEAT: usize = 1 << 4;
const SEATS: usize = 0xfff * SEAT;
/// One worker is inside the job (a count, the bits above).
const INSIDE: usize = 1 << 16;
/// The most helper threads the counts have room for.
const MAX_HELPERS: usize = 0xfff;

/// Alone on its cache lines: every thread writes these words all the time.
#[repr(align(128))]
#[derive(Default)]
struct Apart<T>(T);

struct Shared {
    gate: Apart<AtomicUsize>,
    /// The next task number of the job.
    next: Apart<AtomicUsize>,
    panicked: AtomicBool,
    /// Written by the caller while the job is closed and nobody is inside, read by the workers
    /// inside.
    job: UnsafeCell<Job>,
}

// SAFETY: `job` is the only part that is not `Sync` (and `Send`) by itself. The caller writes it
// only when `gate` says that the job is closed and no worker is inside; a worker reads it only
// between joining (an acquiring step on `gate`, after the caller's releasing one that opened the
// job) and leaving (a releasing step, before the caller's acquiring one that sees it gone). The
// closure behind the pointer is `Sync`, and `Workers::run` keeps it alive for as long.
unsafe impl Send for Shared {}
// SAFETY: as above.
unsafe impl Sync for Shared {}

/// Up to `threads - 1` helper threads; the calling thread is the last one.
pub(crate) struct Workers {
    threads: usize,
    caller_only: bool,
    shared: Arc<Shared>,
    handles: Vec<JoinHandle<()>>,
}

/// Takes task numbers until none are left, then closes the job.
fn drain(shared: &Shared, f: &(dyn Fn(usize) + Sync), tasks: usize) {
    loop {
        let i = shared.next.0.fetch_add(1, Ordering::Relaxed);
        if i >= tasks {
            break;
        }
        if catch_unwind(AssertUnwindSafe(|| f(i))).is_err() {
            shared.panicked.store(true, Ordering::Relaxed);
        }
    }
    // whoever wakes up now has nothing to do here
    if shared.gate.0.load(Ordering::Relaxed) & OPEN != 0 {
        shared.gate.0.fetch_and(!OPEN, Ordering::Relaxed);
    }
}

fn worker(shared: Arc<Shared>) {
    let gate = &shared.gate.0;
    loop {
        let g = gate.load(Ordering::Relaxed);
        if g & QUIT != 0 {
            return;
        }
        if g & OPEN == 0 || g & SEATS == 0 {
            // nothing for this thread: sleep until unparked (spurious wake-ups loop back here)
            std::thread::park();
            continue;
        }
        // join the job
        let inside = g - SEAT + INSIDE;
        if gate
            .compare_exchange_weak(g, inside, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            continue;
        }
        // SAFETY: this thread is inside the job, so the caller neither writes `job` nor returns
        // from `run` (and so does not end the closure's life) until it has left below.
        let job = unsafe { &*shared.job.get() };
        if let Some(f) = job.f {
            // SAFETY: as above.
            drain(&shared, unsafe { &*f }, job.tasks);
        }
        // Leave. The last one out wakes the caller if it sleeps; the handle has to be taken while
        // still inside.
        let mut g = gate.load(Ordering::Relaxed);
        loop {
            let caller = if g & WAITING != 0 && g / INSIDE == 1 {
                job.caller.clone()
            } else {
                None
            };
            match gate.compare_exchange_weak(g, g - INSIDE, Ordering::Release, Ordering::Relaxed) {
                Ok(_) => {
                    if let Some(c) = caller {
                        c.unpark();
                    }
                    break;
                }
                Err(now) => g = now,
            }
        }
    }
}

impl Workers {
    pub(crate) fn new(threads: usize) -> Workers {
        Workers {
            threads: threads.clamp(1, MAX_HELPERS + 1),
            caller_only: false,
            shared: Arc::new(Shared {
                gate: Apart::default(),
                next: Apart::default(),
                panicked: AtomicBool::new(false),
                job: UnsafeCell::new(Job {
                    f: None,
                    tasks: 0,
                    caller: None,
                }),
            }),
            handles: Vec::new(),
        }
    }

    /// Between runs a mobile session may park its helpers without releasing its work buffers.
    pub(crate) fn set_caller_only(&mut self, caller_only: bool) {
        self.caller_only = caller_only;
    }

    /// The number of threads a call may use, the caller included.
    pub(crate) fn threads(&self) -> usize {
        if self.caller_only {
            1
        } else {
            self.threads
        }
    }

    /// Runs `f(0) .. f(tasks - 1)` on up to `threads` threads (never more than the session's) and
    /// returns when all are done.
    pub(crate) fn run(&mut self, threads: usize, tasks: usize, f: &(dyn Fn(usize) + Sync)) {
        let helpers = threads.min(self.threads()).min(tasks).saturating_sub(1);
        while self.handles.len() < helpers {
            let s = Arc::clone(&self.shared);
            match std::thread::Builder::new()
                .name("lj-infer".into())
                .spawn(move || worker(s))
            {
                Ok(h) => self.handles.push(h),
                Err(_) => break,
            }
        }
        let helpers = helpers.min(self.handles.len());
        if helpers == 0 {
            for i in 0..tasks {
                f(i);
            }
            return;
        }
        let shared = &*self.shared;
        let gate = &shared.gate.0;
        // SAFETY: only the lifetime is erased. A worker uses the pointer only while it is inside
        // the job. This function closes the job and waits until nobody is inside before it
        // returns, so no worker can call the closure after `f`'s borrow ends. Panics inside tasks
        // are caught, on this thread too, so it always gets that far.
        let erased = unsafe {
            std::mem::transmute::<
                *const (dyn Fn(usize) + Sync + '_),
                *const (dyn Fn(usize) + Sync + 'static),
            >(f as *const (dyn Fn(usize) + Sync))
        };
        {
            // SAFETY: the last call left the job closed with nobody inside (`&mut self`: there is
            // no other call), so no worker reads this now.
            let job = unsafe { &mut *shared.job.get() };
            job.f = Some(erased);
            job.tasks = tasks;
            let me = std::thread::current();
            if job.caller.as_ref().map(Thread::id) != Some(me.id()) {
                job.caller = Some(me);
            }
        }
        shared.next.0.store(0, Ordering::Relaxed);
        shared.panicked.store(false, Ordering::Relaxed);
        gate.store(OPEN | (helpers * SEAT), Ordering::Release);
        for h in &self.handles[..helpers] {
            h.thread().unpark();
        }
        drain(shared, f, tasks);
        // the workers that joined are finishing their last tasks: a short wait in a loop (inside
        // this call only), then sleep
        let mut spins = 0u32;
        while gate.load(Ordering::Acquire) >= INSIDE {
            if spins < 2000 {
                spins += 1;
                std::hint::spin_loop();
            } else if gate.fetch_or(WAITING, Ordering::Acquire) >= INSIDE {
                std::thread::park();
            }
        }
        if shared.panicked.load(Ordering::Relaxed) {
            panic!("a parallel task panicked");
        }
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.shared.gate.0.fetch_or(QUIT, Ordering::Release);
        for h in &self.handles {
            h.thread().unpark();
        }
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

impl Workers {
    /// Cuts `out` into chunks of `chunk` elements and runs `f(index, chunk)` for each on up to
    /// `threads` threads.
    pub(crate) fn for_chunks<T: Send>(
        &mut self,
        threads: usize,
        out: &mut [T],
        chunk: usize,
        f: &(dyn Fn(usize, &mut [T]) + Sync),
    ) {
        let parts = chunks(out, chunk);
        self.run(threads, parts.len(), &|i| {
            let mut g = parts[i].lock().unwrap_or_else(|e| e.into_inner());
            f(i, &mut g)
        });
    }
}

/// Splits `out` into chunks of `chunk` elements, one per task, for [`Workers::run`]: each task
/// takes its own chunk out of the returned list.
pub(crate) fn chunks<T>(out: &mut [T], chunk: usize) -> Vec<Mutex<&mut [T]>> {
    out.chunks_mut(chunk.max(1)).map(Mutex::new).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caller_only_parks_helpers_until_the_next_parallel_run() {
        let mut w = Workers::new(2);
        let caller = std::thread::current().id();
        w.set_caller_only(true);
        w.run(2, 8, &|_| assert_eq!(std::thread::current().id(), caller));
        assert!(w.handles.is_empty());
        w.set_caller_only(false);
        w.run(2, 8, &|_| {});
        let helpers = w.handles.len();
        w.set_caller_only(true);
        assert_eq!(w.threads(), 1);
        w.run(2, 64, &|_| assert_eq!(std::thread::current().id(), caller));
        assert_eq!(w.handles.len(), helpers);
        w.set_caller_only(false);
        assert_eq!(w.threads(), 2);
    }

    #[test]
    fn every_task_runs_once_at_any_thread_count() {
        for threads in [1, 2, 3, 8] {
            let mut w = Workers::new(threads);
            for tasks in [0usize, 1, 2, 7, 64] {
                let mut out = vec![0u32; tasks * 3];
                {
                    let parts = chunks(&mut out, 3);
                    w.run(threads, tasks, &|i| {
                        let mut c = parts[i].lock().unwrap();
                        for v in c.iter_mut() {
                            *v += i as u32 + 1;
                        }
                    });
                }
                for (i, c) in out.chunks(3).enumerate() {
                    assert!(
                        c.iter().all(|&v| v == i as u32 + 1),
                        "threads {threads} tasks {tasks}"
                    );
                }
            }
        }
    }

    /// Many short jobs in a row, on borrowed data: a worker that wakes late must neither miss its
    /// place, nor take part in a job that is over, nor leave the caller asleep.
    #[test]
    fn short_jobs_in_a_row() {
        let mut w = Workers::new(4);
        for round in 0..20_000usize {
            let threads = 1 + round % 5;
            let tasks = 1 + round % 7;
            let counts: Vec<AtomicUsize> = (0..tasks).map(|_| AtomicUsize::new(0)).collect();
            let most = AtomicUsize::new(0);
            let now = AtomicUsize::new(0);
            w.run(threads, tasks, &|i| {
                most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                counts[i].fetch_add(1, Ordering::SeqCst);
                if round % 100 == 0 {
                    // longer than the caller's short wait
                    std::thread::sleep(std::time::Duration::from_micros(200 * i as u64));
                }
                now.fetch_sub(1, Ordering::SeqCst);
            });
            assert!(counts.iter().all(|c| c.load(Ordering::SeqCst) == 1));
            assert!(most.load(Ordering::SeqCst) <= threads.min(4));
        }
    }

    #[test]
    fn a_panicking_task_is_reported_and_the_pool_survives() {
        let mut w = Workers::new(4);
        let r = catch_unwind(AssertUnwindSafe(|| {
            w.run(4, 16, &|i| {
                if i == 5 {
                    panic!("task 5");
                }
            })
        }));
        assert!(r.is_err());
        let count = Mutex::new(0);
        w.run(4, 16, &|_| *count.lock().unwrap() += 1);
        assert_eq!(*count.lock().unwrap(), 16);
    }
}
