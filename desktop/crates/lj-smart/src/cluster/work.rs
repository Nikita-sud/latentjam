// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What a region discovery runs under: the caller's cancellation, and the threads it may use (the
//! desktop's addition: the phone clusters on one).
//!
//! Every task given out here writes values of its own (one track's candidates, one tile of
//! distances), each computed by exactly the code a single thread would run for it; sums over
//! tracks are added up in track order. So neither the number of threads nor which of them took
//! which task can change a bit of the regions.
//!
//! The threads live for one stage ([`Work::rows`] joins them before it returns), and one that is
//! no longer allowed (music starts, the power cord goes) leaves after its task.

use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use lj_map::kt::workers::Workers;

use super::track_clustering::Cancelled;

/// A discovery's cancellation callback and threads. Everything that takes one also takes a plain
/// `&dyn Fn() -> bool` (or a reference to a closure): that callback, on the calling thread alone.
#[derive(Clone, Copy)]
pub struct Work<'a> {
    is_active: &'a dyn Fn() -> bool,
    workers: Workers<'a>,
}

impl<'a> Work<'a> {
    /// Everything on the calling thread, until `is_active` says no.
    pub fn alone(is_active: &'a dyn Fn() -> bool) -> Work<'a> {
        Work {
            is_active,
            workers: Workers::ONE,
        }
    }

    /// The same on `workers`. The result is the same bit for bit; `is_active` and the workers'
    /// own question are still called on the calling thread only.
    pub fn with_workers(self, workers: Workers<'a>) -> Work<'a> {
        Work { workers, ..self }
    }

    /// `checkActive`.
    pub(crate) fn check(&self) -> Result<(), Cancelled> {
        if (self.is_active)() {
            Ok(())
        } else {
            Err(Cancelled)
        }
    }

    /// Runs `job` over the rows `0..n` in tasks of `lot`. A thread alone asks `polls` times for
    /// every row whether to go on, as the Kotlin does; with others at work, the calling one asks
    /// once for each task it takes.
    pub(crate) fn rows(
        &self,
        n: usize,
        lot: usize,
        polls: usize,
        job: impl Fn(Range<usize>) + Sync,
    ) -> Result<(), Cancelled> {
        let lot = lot.max(1);
        let tasks = n.div_ceil(lot);
        let run = |task: usize| job(task * lot..n.min(task * lot + lot));
        let threads = self.workers.allowed().min(tasks);
        if threads <= 1 {
            for task in 0..tasks {
                for _ in 0..polls * (n - task * lot).min(lot) {
                    self.check()?;
                }
                run(task);
            }
            return Ok(());
        }
        let next = AtomicUsize::new(0);
        let allowed = AtomicUsize::new(threads);
        let take = || Some(next.fetch_add(1, Ordering::Relaxed)).filter(|&task| task < tasks);
        std::thread::scope(|scope| {
            for helper in 1..threads {
                let (run, take, allowed) = (&run, &take, &allowed);
                let on_start = self.workers.on_start;
                let started = std::thread::Builder::new()
                    .name("map worker".into())
                    .spawn_scoped(scope, move || {
                        if let Some(f) = on_start {
                            f();
                        }
                        while helper < allowed.load(Ordering::Relaxed) {
                            let Some(task) = take() else { break };
                            run(task);
                        }
                    });
                // Fewer threads than allowed only means slower.
                if started.is_err() {
                    break;
                }
            }
            while next.load(Ordering::Relaxed) < tasks {
                if let Err(cancelled) = self.check() {
                    next.store(tasks, Ordering::Relaxed);
                    return Err(cancelled);
                }
                allowed.store(self.workers.allowed(), Ordering::Relaxed);
                if let Some(task) = take() {
                    run(task);
                }
            }
            Ok(())
        })
    }

    /// [`Self::rows`] over the rows of `out`, `width` values each: `job(first, values)` gets the
    /// rows from `first` on and is the only one to touch them.
    pub(crate) fn fill<T: Send>(
        &self,
        out: &mut [T],
        width: usize,
        lot: usize,
        polls: usize,
        job: impl Fn(usize, &mut [T]) + Sync,
    ) -> Result<(), Cancelled> {
        let lot = lot.max(1);
        let n = out.len() / width;
        let lots: Vec<Mutex<&mut [T]>> = out.chunks_mut(lot * width).map(Mutex::new).collect();
        self.rows(n, lot, polls, |rows| {
            job(rows.start, &mut own(&lots[rows.start / lot]));
        })
    }
}

/// What a task alone may write: no other task locks it, so this never waits.
pub(crate) fn own<T>(part: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    part.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<'a, F: Fn() -> bool> From<&'a F> for Work<'a> {
    fn from(is_active: &'a F) -> Work<'a> {
        Work::alone(is_active)
    }
}

impl<'a> From<&'a dyn Fn() -> bool> for Work<'a> {
    fn from(is_active: &'a dyn Fn() -> bool) -> Work<'a> {
        Work::alone(is_active)
    }
}

impl std::fmt::Debug for Work<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Work")
            .field("most", &self.workers.most)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    fn workers(most: usize) -> Workers<'static> {
        Workers {
            most,
            now: None,
            on_start: None,
        }
    }

    #[test]
    fn every_row_is_written_once_on_any_number_of_threads() {
        for most in [1, 2, 3, 8] {
            for (n, lot) in [(0, 4), (1, 4), (1000, 7), (1000, 1000), (5, 0)] {
                let active = || true;
                let work = Work::alone(&active).with_workers(workers(most));
                let mut out = vec![0usize; n * 3];
                work.fill(&mut out, 3, lot, 1, |first, rows| {
                    for (i, v) in rows.iter_mut().enumerate() {
                        *v += first * 3 + i + 1;
                    }
                })
                .unwrap();
                assert!(out.iter().enumerate().all(|(i, &v)| v == i + 1));
            }
        }
    }

    #[test]
    fn one_thread_asks_for_every_row_and_stops_at_once() {
        let asked = Cell::new(0);
        let active = || {
            asked.set(asked.get() + 1);
            asked.get() < 26
        };
        let rows = AtomicUsize::new(0);
        let r = Work::alone(&active).rows(100, 4, 2, |r| {
            rows.fetch_add(r.len(), Ordering::Relaxed);
        });
        assert_eq!((r, asked.get()), (Err(Cancelled), 26));
        assert_eq!(rows.into_inner(), 12);
    }

    #[test]
    fn a_cancelled_stage_ends_on_every_thread() {
        let active = || false;
        let work = Work::alone(&active).with_workers(workers(4));
        assert_eq!(work.rows(usize::MAX / 2, 1, 1, |_| {}), Err(Cancelled));
    }

    #[test]
    fn helpers_leave_when_only_one_thread_is_allowed_any_more() {
        let asked = Cell::new(0);
        let now = || {
            asked.set(asked.get() + 1);
            if asked.get() < 3 {
                4
            } else {
                1
            }
        };
        let active = || true;
        let work = Work::alone(&active).with_workers(Workers {
            most: 4,
            now: Some(&now),
            on_start: None,
        });
        let caller = std::thread::current().id();
        let last = Mutex::new(Vec::new());
        work.rows(400, 1, 1, |r| {
            std::thread::sleep(std::time::Duration::from_micros(200));
            own(&last).push((r.start, std::thread::current().id()));
        })
        .unwrap();
        let mut done = last.into_inner().unwrap();
        assert_eq!(done.len(), 400);
        done.sort_by_key(|d| d.0);
        assert!(done[300..].iter().all(|d| d.1 == caller));
    }

    #[test]
    fn a_panic_in_a_task_reaches_the_caller() {
        for most in [1, 4] {
            let r = std::panic::catch_unwind(|| {
                let active = || true;
                Work::alone(&active)
                    .with_workers(workers(most))
                    .rows(100, 1, 1, |r| assert!(r.start != 50, "task 50"))
            });
            assert!(r.is_err());
        }
    }
}
