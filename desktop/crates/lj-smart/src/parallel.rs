// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A bounded set of worker threads for SMART's large scans: the hub pass, the centred scans, the
//! snapshot's per-row passes and the per-track metadata. The desktop's addition (the phone runs
//! them on one thread).
//!
//! Every job split here is a set of independent tasks whose results are assembled in task order,
//! so the outcome never depends on how many threads ran or which thread took which task: each
//! value is computed by exactly the code a single thread would run for it.
//!
//! The thread count is bounded ([`Workers::for_this_machine`]: half the cores, at most eight), so
//! planning leaves the rest of the machine to the sound and the window; the app passes a hook
//! that lowers each worker's priority ([`configure`]).

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::RwLock;

/// How SMART's scans may spread over threads.
#[derive(Clone, Copy, Debug)]
pub struct Workers {
    /// Threads a scan may use, the calling one included; 1 runs everything on the caller.
    pub threads: usize,
    /// Run first on every worker thread started (the app lowers the thread's priority).
    pub on_start: Option<fn()>,
}

impl Workers {
    /// Half the cores this process may use, at least one, at most eight; `LJ_SMART_THREADS` (a
    /// number ≥ 1) overrides it, to measure a smaller machine.
    pub fn for_this_machine() -> Workers {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let threads = std::env::var("LJ_SMART_THREADS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&t| t >= 1)
            .unwrap_or((cores / 2).clamp(1, 8));
        Workers {
            threads,
            on_start: None,
        }
    }
}

static WORKERS: RwLock<Option<Workers>> = RwLock::new(None);

/// Sets the workers every later scan uses (process-wide).
pub fn configure(workers: Workers) {
    let mut w = WORKERS
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *w = Some(Workers {
        threads: workers.threads.max(1),
        ..workers
    });
}

/// The workers scans use now.
pub fn workers() -> Workers {
    WORKERS
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .unwrap_or_else(Workers::for_this_machine)
}

/// `job(0) .. job(tasks - 1)`, the results in task order. Tasks are taken one at a time by up to
/// [`Workers::threads`] threads (never more than `tasks`); with one thread, or one task, they run
/// in order on the caller.
pub fn map<T: Send>(tasks: usize, job: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let workers = workers();
    let threads = workers.threads.min(tasks);
    if threads <= 1 {
        return (0..tasks).map(job).collect();
    }
    let next = AtomicUsize::new(0);
    let run = |out: &mut Vec<(usize, T)>| loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        if i >= tasks {
            break;
        }
        out.push((i, job(i)));
    };
    let mut parts: Vec<Vec<(usize, T)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (1..threads)
            .map(|_| {
                scope.spawn(|| {
                    if let Some(f) = workers.on_start {
                        f();
                    }
                    let mut out = Vec::new();
                    run(&mut out);
                    out
                })
            })
            .collect();
        let mut mine = Vec::new();
        run(&mut mine);
        let mut parts = vec![mine];
        for h in handles {
            match h.join() {
                Ok(p) => parts.push(p),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        parts
    });
    let mut slots: Vec<Option<T>> = (0..tasks).map(|_| None).collect();
    for part in parts.iter_mut() {
        for (i, v) in part.drain(..) {
            slots[i] = Some(v);
        }
    }
    slots
        .into_iter()
        .map(|v| v.expect("every task ran once"))
        .collect()
}

/// Fills `out` in tasks of `chunk` items (the last shorter): `job(start, part)` gets the part
/// that begins at index `start`. Each item is written by the one task that holds it.
pub fn fill_chunks<T: Send>(out: &mut [T], chunk: usize, job: impl Fn(usize, &mut [T]) + Sync) {
    let chunk = chunk.max(1);
    let parts: Vec<std::sync::Mutex<&mut [T]>> =
        out.chunks_mut(chunk).map(std::sync::Mutex::new).collect();
    map(parts.len(), |t| {
        let mut part = parts[t]
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        job(t * chunk, &mut part);
    });
}

/// Splits `0..n` into tasks of `chunk` items (the last shorter) and maps each range.
pub fn map_ranges<T: Send>(
    n: usize,
    chunk: usize,
    job: impl Fn(std::ops::Range<usize>) -> T + Sync,
) -> Vec<T> {
    let chunk = chunk.max(1);
    map(n.div_ceil(chunk), |t| {
        let start = t * chunk;
        job(start..(start + chunk).min(n))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_come_in_task_order_whatever_the_threads() {
        let squares = map(1000, |i| i * i);
        assert_eq!(squares, (0..1000).map(|i| i * i).collect::<Vec<_>>());
        let ranges = map_ranges(10, 3, |r| (r.start, r.end));
        assert_eq!(ranges, [(0, 3), (3, 6), (6, 9), (9, 10)]);
        assert!(map(0, |i| i).is_empty());
    }
}
