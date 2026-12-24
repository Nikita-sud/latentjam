// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The threads the map's long stages may use (the desktop's addition: the phone lays out on one).
//!
//! Every task given out here writes outputs of its own (one row's neighbours, one point's
//! force), each computed by exactly the code a single thread would run for it, and every sum over
//! rows is added up by the calling thread in row order. So neither the number of threads nor which
//! of them took which task can change a bit of the map.
//!
//! The threads live for one stage ([`team`] joins them before it returns) and sleep between its
//! rounds; nothing is left at rest.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use super::layout_progress::{Control, LayoutStage};

/// How many threads a layout may use.
#[derive(Clone, Copy)]
pub struct Workers<'a> {
    /// Threads at most, the calling one included.
    pub most: usize,
    /// How many of them may work now, asked again and again while the layout runs (music starts,
    /// the power cord goes); `None`: always `most`.
    pub now: Option<&'a dyn Fn() -> usize>,
    /// Run first on every thread started (the app lowers the thread's priority).
    pub on_start: Option<fn()>,
}

impl Workers<'_> {
    /// Everything on the calling thread.
    pub const ONE: Workers<'static> = Workers {
        most: 1,
        now: None,
        on_start: None,
    };

    /// Threads that may work now, the calling one included.
    pub fn allowed(&self) -> usize {
        let most = self.most.max(1);
        self.now.map_or(most, |now| now().clamp(1, most))
    }
}

/// One round: `tasks` tasks of phase `phase`.
struct Round<P> {
    /// `Some` while the round takes helpers.
    phase: Option<P>,
    tasks: usize,
    /// Helpers that may still join, and those at work.
    open: usize,
    busy: usize,
    panicked: bool,
    stop: bool,
}

/// The calling thread's side of a running [`team`].
pub(crate) struct Team<'t, P, W> {
    round: &'t Mutex<Round<P>>,
    start: &'t Condvar,
    done: &'t Condvar,
    next: &'t AtomicUsize,
    work: &'t W,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Counts a helper out of its round, also when its task panicked.
struct Leave<'t, P> {
    round: &'t Mutex<Round<P>>,
    done: &'t Condvar,
}

impl<P> Drop for Leave<'_, P> {
    fn drop(&mut self) {
        let mut r = lock(self.round);
        r.busy -= 1;
        r.panicked |= std::thread::panicking();
        if r.busy == 0 {
            self.done.notify_one();
        }
    }
}

/// Sends the helpers home when the calling thread is done, also when it panicked.
struct Dismiss<'t, P> {
    round: &'t Mutex<Round<P>>,
    start: &'t Condvar,
}

impl<P> Drop for Dismiss<'_, P> {
    fn drop(&mut self) {
        let mut r = lock(self.round);
        r.stop = true;
        r.phase = None;
        self.start.notify_all();
    }
}

fn help<P: Copy, W: Fn(P, usize)>(team: &Team<P, W>) {
    loop {
        let (phase, tasks) = {
            let mut r = lock(team.round);
            loop {
                if r.stop {
                    return;
                }
                if let (Some(phase), true) = (r.phase, r.open > 0) {
                    r.open -= 1;
                    r.busy += 1;
                    break (phase, r.tasks);
                }
                r = team.start.wait(r).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let _leave = Leave {
            round: team.round,
            done: team.done,
        };
        loop {
            let task = team.next.fetch_add(1, Ordering::Relaxed);
            if task >= tasks {
                break;
            }
            (team.work)(phase, task);
        }
    }
}

/// Runs `main` with up to `workers.most - 1` helper threads waiting for its rounds; `work(phase,
/// task)` is one task. Returns once every helper has ended.
pub(crate) fn team<P, W, R>(
    workers: &Workers,
    work: W,
    main: impl FnOnce(&mut Team<P, W>) -> R,
) -> R
where
    P: Copy + Send,
    W: Fn(P, usize) + Sync,
{
    let round = Mutex::new(Round {
        phase: None,
        tasks: 0,
        open: 0,
        busy: 0,
        panicked: false,
        stop: false,
    });
    let (start, done, next) = (Condvar::new(), Condvar::new(), AtomicUsize::new(0));
    let side = || Team {
        round: &round,
        start: &start,
        done: &done,
        next: &next,
        work: &work,
    };
    let on_start = workers.on_start;
    std::thread::scope(|scope| {
        let _dismiss = Dismiss {
            round: &round,
            start: &start,
        };
        for _ in 1..workers.most.max(1) {
            let helper = side();
            let started = std::thread::Builder::new()
                .name("map worker".into())
                .spawn_scoped(scope, move || {
                    if let Some(f) = on_start {
                        f();
                    }
                    help(&helper);
                });
            // Fewer threads than allowed only means slower.
            if started.is_err() {
                break;
            }
        }
        main(&mut side())
    })
}

impl<P: Copy, W: Fn(P, usize)> Team<'_, P, W> {
    /// Runs `work(phase, 0..tasks)` on up to `threads` threads, this one included, and returns
    /// when all are done. `poll(taken)` runs on this thread before each task it takes, with the
    /// number of tasks taken by then; `false` ends the round early (tasks begun are finished), and
    /// so does this function's answer.
    pub(crate) fn run(
        &mut self,
        phase: P,
        tasks: usize,
        threads: usize,
        poll: &mut dyn FnMut(usize) -> bool,
    ) -> bool {
        let helpers = threads.min(tasks).saturating_sub(1);
        if helpers == 0 {
            for task in 0..tasks {
                if !poll(task) {
                    return false;
                }
                (self.work)(phase, task);
            }
            return true;
        }
        self.next.store(0, Ordering::Relaxed);
        {
            let mut r = lock(self.round);
            r.phase = Some(phase);
            r.tasks = tasks;
            r.open = helpers;
        }
        for _ in 0..helpers {
            self.start.notify_one();
        }
        let mut alive = true;
        // Also when a task or `poll` panics here, no helper may be left inside the round.
        let _wait = Finish {
            round: self.round,
            done: self.done,
        };
        loop {
            let taken = self.next.load(Ordering::Relaxed);
            if taken >= tasks {
                break;
            }
            if !poll(taken) {
                self.next.store(tasks, Ordering::Relaxed);
                alive = false;
                break;
            }
            let task = self.next.fetch_add(1, Ordering::Relaxed);
            if task >= tasks {
                break;
            }
            (self.work)(phase, task);
        }
        alive
    }

    /// [`Self::run`] without a poll, for rounds of well under a millisecond a task.
    pub(crate) fn all(&mut self, phase: P, tasks: usize, threads: usize) {
        self.run(phase, tasks, threads, &mut |_| true);
    }
}

/// Closes a round to helpers still asleep and waits for those at work.
struct Finish<'t, P> {
    round: &'t Mutex<Round<P>>,
    done: &'t Condvar,
}

impl<P> Drop for Finish<'_, P> {
    fn drop(&mut self) {
        let mut r = lock(self.round);
        r.phase = None;
        r.open = 0;
        while r.busy > 0 {
            r = self.done.wait(r).unwrap_or_else(PoisonError::into_inner);
        }
        let panicked = r.panicked;
        drop(r);
        assert!(
            !panicked || std::thread::panicking(),
            "a map worker panicked"
        );
    }
}

/// `items` in lots of `lot`, each lot for one task alone.
pub(crate) fn lots<T>(items: &mut [T], lot: usize) -> Vec<Mutex<&mut [T]>> {
    items.chunks_mut(lot.max(1)).map(Mutex::new).collect()
}

/// The lot a task owns: no other task locks it, so this never waits.
pub(crate) fn own<T>(lot: &Mutex<T>) -> MutexGuard<'_, T> {
    lock(lot)
}

/// Runs `work` over `n` rows in tasks of `lot`; `false` when cancelled. A thread alone polls and
/// reports for every row (`polls` times), as the Kotlin does; with others at work, once for each
/// task it takes.
pub(crate) fn by_rows(
    workers: &Workers,
    stage: LayoutStage,
    n: usize,
    lot: usize,
    polls: usize,
    control: &mut Control,
    work: impl Fn((), usize) + Sync,
) -> bool {
    let mut reported = 0usize;
    let alive = team(workers, work, |team| {
        team.run((), n.div_ceil(lot), workers.allowed(), &mut |taken| {
            let taken = taken * lot;
            let rows = if workers.most > 1 {
                taken..taken + 1
            } else {
                taken..n.min(taken + lot)
            };
            for done in rows {
                if done > 0 {
                    control.report(stage, done, n);
                    reported = done;
                }
                if !(0..polls).all(|_| control.is_active()) {
                    return false;
                }
            }
            true
        })
    });
    if alive && reported < n {
        control.report(stage, n, n);
    }
    alive
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workers(most: usize) -> Workers<'static> {
        Workers {
            most,
            now: None,
            on_start: None,
        }
    }

    #[test]
    fn every_task_of_every_round_runs_once() {
        for most in [1, 2, 3, 8] {
            let mut out = vec![0u32; 1000];
            {
                let lots = lots(&mut out, 7);
                team(
                    &workers(most),
                    |add: u32, task| {
                        for v in own(&lots[task]).iter_mut() {
                            *v += add;
                        }
                    },
                    |team| {
                        for round in 0..200 {
                            // Fewer threads than there are, too.
                            team.all(round, lots.len(), 1 + round as usize % most);
                        }
                    },
                );
            }
            assert!(out.iter().all(|&v| v == (0..200).sum::<u32>()));
        }
    }

    #[test]
    fn a_false_poll_ends_the_round_and_one_thread_polls_before_every_task() {
        let ran = AtomicUsize::new(0);
        let count = |_: (), _: usize| {
            ran.fetch_add(1, Ordering::Relaxed);
        };
        let polled = team(&workers(1), count, |team| {
            let mut polls = Vec::new();
            assert!(!team.run((), 10, 1, &mut |t| {
                polls.push(t);
                t < 4
            }));
            polls
        });
        assert_eq!(polled, [0, 1, 2, 3, 4]);
        assert_eq!(ran.swap(0, Ordering::Relaxed), 4);
        team(&workers(4), count, |team| {
            assert!(!team.run((), 1_000_000, 4, &mut |_| false));
            // The team goes on after a cancelled round.
            ran.store(0, Ordering::Relaxed);
            assert!(team.run((), 100, 4, &mut |_| true));
        });
        assert_eq!(ran.load(Ordering::Relaxed), 100);
    }

    #[test]
    fn a_panic_in_a_task_reaches_the_caller() {
        for most in [1, 4] {
            let r = std::panic::catch_unwind(|| {
                team(
                    &workers(most),
                    |(), task| assert!(task != 50, "task 50"),
                    |team| team.all((), 100, most),
                );
            });
            assert!(r.is_err());
        }
    }

    #[test]
    fn the_allowance_stays_within_the_most() {
        let now = || 20;
        let w = Workers {
            most: 3,
            now: Some(&now),
            on_start: None,
        };
        assert_eq!(w.allowed(), 3);
        let now = || 0;
        assert_eq!(
            Workers {
                now: Some(&now),
                ..w
            }
            .allowed(),
            1
        );
        assert_eq!(Workers::ONE.allowed(), 1);
    }
}
