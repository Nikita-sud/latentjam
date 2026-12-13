// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A small persistent thread pool owned by a session.
//!
//! The threads are started on the first parallel call, sleep parked between calls (no spinning, no
//! CPU while idle; a call wakes only the threads it needs) and are stopped and joined when the
//! session is dropped. A call
//! [`Workers::run`] hands out task numbers `0..tasks` to the calling thread and the workers, and
//! returns only after every task has finished, so the job may borrow from the caller's stack the
//! way `std::thread::scope` allows. Which thread runs which task never changes a result: every
//! task writes its own part of the output with the same arithmetic.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, Thread};

/// A job as seen by the workers: a borrowed closure with its lifetime erased.
#[derive(Clone, Copy)]
struct JobRef(*const (dyn Fn(usize) + Sync + 'static));

// SAFETY: the closure behind the pointer is `Sync`, so calling it from several threads at once is
// allowed; the pointer is only dereferenced while `Workers::run` keeps the closure alive (see the
// comment there).
unsafe impl Send for JobRef {}

/// What one call hands out; read by a worker under the lock, all at once.
#[derive(Default)]
struct State {
    generation: u64,
    job: Option<JobRef>,
    /// Workers `0..active` take part in this generation; the others stay parked.
    active: usize,
    caller: Option<Thread>,
    quit: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    next: AtomicUsize,
    tasks: AtomicUsize,
    /// Taking-part workers that have not finished the current generation.
    pending: AtomicUsize,
    panicked: AtomicBool,
}

/// Up to `threads - 1` helper threads; the calling thread is the last one.
pub(crate) struct Workers {
    threads: usize,
    shared: Arc<Shared>,
    handles: Vec<JoinHandle<()>>,
}

fn lock(m: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    // A panicking task is caught before it can poison the lock; recover the guard anyway.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Takes task numbers until none are left; true if one of them panicked.
fn drain(shared: &Shared, job: JobRef) -> bool {
    let tasks = shared.tasks.load(Ordering::Acquire);
    let mut panicked = false;
    loop {
        let i = shared.next.fetch_add(1, Ordering::AcqRel);
        if i >= tasks {
            break;
        }
        // SAFETY: `run` does not return (and so does not end the closure's life) before every
        // taking-part worker has left this loop (`pending` reaches zero).
        let f = unsafe { &*job.0 };
        panicked |= catch_unwind(AssertUnwindSafe(|| f(i))).is_err();
    }
    panicked
}

fn worker(index: usize, shared: Arc<Shared>) {
    let mut seen = 0u64;
    loop {
        let job = {
            let st = lock(&shared.state);
            if st.quit {
                return;
            }
            if st.generation != seen {
                seen = st.generation;
                if index < st.active {
                    st.job
                } else {
                    None
                }
            } else {
                None
            }
        };
        let Some(job) = job else {
            // nothing for this thread: sleep until unparked (spurious wake-ups loop back here)
            std::thread::park();
            continue;
        };
        if drain(&shared, job) {
            shared.panicked.store(true, Ordering::Release);
        }
        if shared.pending.fetch_sub(1, Ordering::AcqRel) == 1 {
            if let Some(c) = lock(&shared.state).caller.clone() {
                c.unpark();
            }
        }
    }
}

impl Workers {
    pub(crate) fn new(threads: usize) -> Workers {
        Workers {
            threads: threads.max(1),
            shared: Arc::new(Shared::default()),
            handles: Vec::new(),
        }
    }

    /// The number of threads a call may use, the caller included.
    pub(crate) fn threads(&self) -> usize {
        self.threads
    }

    /// Runs `f(0) .. f(tasks - 1)` on up to `threads` threads and returns when all are done.
    pub(crate) fn run(&mut self, tasks: usize, f: &(dyn Fn(usize) + Sync)) {
        if tasks <= 1 || self.threads <= 1 {
            for i in 0..tasks {
                f(i);
            }
            return;
        }
        let helpers = (self.threads - 1).min(tasks - 1);
        while self.handles.len() < helpers {
            let s = Arc::clone(&self.shared);
            let index = self.handles.len();
            match std::thread::Builder::new()
                .name("lj-infer".into())
                .spawn(move || worker(index, s))
            {
                Ok(h) => self.handles.push(h),
                Err(_) => break,
            }
        }
        let active = helpers.min(self.handles.len());
        if active == 0 {
            for i in 0..tasks {
                f(i);
            }
            return;
        }
        // SAFETY: only the lifetime is erased. The pointer is published to the workers below and
        // withdrawn before this function returns: it waits until every taking-part worker has
        // left `drain` (`pending == 0`), so no worker can call the closure after `f`'s borrow
        // ends. Panics inside tasks are caught, so `pending` always reaches zero.
        let job = JobRef(unsafe {
            std::mem::transmute::<
                *const (dyn Fn(usize) + Sync + '_),
                *const (dyn Fn(usize) + Sync + 'static),
            >(f as *const (dyn Fn(usize) + Sync))
        });
        self.shared.next.store(0, Ordering::Release);
        self.shared.tasks.store(tasks, Ordering::Release);
        self.shared.pending.store(active, Ordering::Release);
        self.shared.panicked.store(false, Ordering::Release);
        {
            let mut st = lock(&self.shared.state);
            st.job = Some(job);
            st.active = active;
            st.caller = Some(std::thread::current());
            st.generation += 1;
        }
        for h in &self.handles[..active] {
            h.thread().unpark();
        }
        let mine = drain(&self.shared, job);
        // the helpers are finishing their last tasks: a short wait in a loop (inside this call
        // only), then sleep
        let mut spins = 0u32;
        while self.shared.pending.load(Ordering::Acquire) > 0 {
            if spins < 2000 {
                spins += 1;
                std::hint::spin_loop();
            } else {
                std::thread::park();
            }
        }
        lock(&self.shared.state).job = None;
        if mine || self.shared.panicked.load(Ordering::Acquire) {
            panic!("a parallel task panicked");
        }
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        lock(&self.shared.state).quit = true;
        for h in &self.handles {
            h.thread().unpark();
        }
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

impl Workers {
    /// Cuts `out` into chunks of `chunk` elements and runs `f(index, chunk)` for each in parallel.
    pub(crate) fn for_chunks<T: Send>(
        &mut self,
        out: &mut [T],
        chunk: usize,
        f: &(dyn Fn(usize, &mut [T]) + Sync),
    ) {
        let parts = chunks(out, chunk);
        self.run(parts.len(), &|i| {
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
    fn every_task_runs_once_at_any_thread_count() {
        for threads in [1, 2, 3, 8] {
            let mut w = Workers::new(threads);
            for tasks in [0usize, 1, 2, 7, 64] {
                let mut out = vec![0u32; tasks * 3];
                {
                    let parts = chunks(&mut out, 3);
                    w.run(tasks, &|i| {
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

    #[test]
    fn a_panicking_task_is_reported_and_the_pool_survives() {
        let mut w = Workers::new(4);
        let r = catch_unwind(AssertUnwindSafe(|| {
            w.run(16, &|i| {
                if i == 5 {
                    panic!("task 5");
                }
            })
        }));
        assert!(r.is_err());
        let count = Mutex::new(0);
        w.run(16, &|_| *count.lock().unwrap() += 1);
        assert_eq!(*count.lock().unwrap(), 16);
    }
}
