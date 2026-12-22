// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How often the analysis' status reaches the window. Every status that reaches it draws a
//! frame, and while the library is analysed the status changes about twice a second; only the
//! analysis' own card in Settings needs every change. Elsewhere the sidebar's quiet line follows
//! once in four seconds, and a change of state (paused, finished, stopped) comes at once.
//!
//! The thread that keeps the pace sleeps until something happens ([`Wake`]): a new status, the
//! window back on screen, the card shown, the window gone. It never wakes on a clock but to send
//! a status that waits for its turn.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use lj_app_analysis::State;

/// The gap between two statuses while the analysis' card is not on screen.
pub const QUIET: Duration = Duration::from_secs(4);

/// Whether a changed status goes to the window now. `watched`: the analysis' card (or its list of
/// failures) is on screen.
pub fn send_now(watched: bool, sent: &State, now: &State, since_sent: Duration) -> bool {
    watched || sent != now || since_sent >= QUIET
}

/// The least gap between two statuses: the period the thread once looked at the status with,
/// so the window never gets them more often than it did.
pub const LEAST_GAP: Duration = Duration::from_millis(500);

/// The pace as the analysis' thread keeps it.
pub struct Pace {
    sent_state: State,
    sent_at: Instant,
    pending: bool,
}

impl Pace {
    /// `state` was sent at `at`.
    pub fn new(state: State, at: Instant) -> Pace {
        Pace {
            sent_state: state,
            sent_at: at,
            pending: false,
        }
    }

    /// The status changed since it was last read.
    pub fn changed(&mut self) {
        self.pending = true;
    }

    /// A change waits to be sent.
    pub fn pending(&self) -> bool {
        self.pending
    }

    /// When the waiting status (in `state`) may go, as things stand; `None` when none waits.
    pub fn due(&self, watched: bool, state: &State) -> Option<Instant> {
        if !self.pending {
            return None;
        }
        let wait = if send_now(watched, &self.sent_state, state, Duration::ZERO) {
            LEAST_GAP
        } else {
            QUIET.max(LEAST_GAP)
        };
        Some(self.sent_at + wait)
    }

    /// Whether the waiting status (in `state`) goes now; if so it counts as sent.
    pub fn send(&mut self, watched: bool, state: &State, now: Instant) -> bool {
        if !self.pending {
            return false;
        }
        let go = send_now(
            watched,
            &self.sent_state,
            state,
            now.saturating_duration_since(self.sent_at),
        );
        if go {
            self.pending = false;
            self.sent_state = state.clone();
            self.sent_at = now;
        }
        go
    }
}

/// What wakes the analysis' thread.
#[derive(Default)]
pub struct Wake {
    bell: Mutex<Bell>,
    rung: Condvar,
}

#[derive(Default)]
struct Bell {
    rung: bool,
    closed: bool,
}

/// Why [`Wake::wait`] returned.
#[derive(Debug, PartialEq, Eq)]
pub enum Woke {
    Rung,
    Due,
    Closed,
}

impl Wake {
    /// Something changed: the thread looks.
    pub fn ring(&self) {
        self.bell
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .rung = true;
        self.rung.notify_all();
    }

    /// The window is gone: the thread ends.
    pub fn close(&self) {
        self.bell
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .closed = true;
        self.rung.notify_all();
    }

    /// Sleeps until rung or closed, or until `until` (never, if `None`).
    pub fn wait(&self, until: Option<Instant>) -> Woke {
        let mut bell = self.bell.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if bell.closed {
                return Woke::Closed;
            }
            if bell.rung {
                bell.rung = false;
                return Woke::Rung;
            }
            bell = match until {
                None => self.rung.wait(bell).unwrap_or_else(PoisonError::into_inner),
                Some(at) => {
                    let now = Instant::now();
                    if now >= at {
                        return Woke::Due;
                    }
                    self.rung
                        .wait_timeout(bell, at - now)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
    }
}

/// The window's hold on its analysis thread: when the window goes, the thread is told to end.
pub struct WakeGuard(pub std::sync::Arc<Wake>);

impl Drop for WakeGuard {
    fn drop(&mut self) {
        self.0.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_waits_four_seconds_unless_the_card_is_shown() {
        let s = State::Running;
        assert!(!send_now(false, &s, &s, Duration::from_millis(500)));
        assert!(!send_now(false, &s, &s, Duration::from_millis(3_999)));
        assert!(send_now(false, &s, &s, QUIET));
        assert!(send_now(true, &s, &s, Duration::from_millis(500)));
    }

    #[test]
    fn a_change_of_state_comes_at_once() {
        let run = State::Running;
        for next in [
            State::Paused,
            State::Done,
            State::Stopped(lj_app_analysis::StopReason::Models),
            State::WaitingBattery,
        ] {
            assert!(send_now(false, &run, &next, Duration::ZERO), "{next:?}");
        }
    }

    #[test]
    fn a_held_change_goes_out_later_and_only_once() {
        let t0 = Instant::now();
        let mut pace = Pace::new(State::Running, t0);
        assert!(!pace.send(false, &State::Running, t0));
        pace.changed();
        assert!(!pace.send(false, &State::Running, t0 + Duration::from_secs(1)));
        assert!(pace.pending());
        assert!(pace.send(false, &State::Running, t0 + Duration::from_secs(4)));
        assert!(!pace.pending());
        assert!(!pace.send(false, &State::Running, t0 + Duration::from_secs(9)));
        // Measured from the last one sent.
        pace.changed();
        assert!(!pace.send(false, &State::Running, t0 + Duration::from_secs(6)));
        assert!(pace.send(false, &State::Paused, t0 + Duration::from_secs(6)));
        pace.changed();
        assert!(pace.send(true, &State::Paused, t0 + Duration::from_secs(6)));
    }

    #[test]
    fn a_waiting_status_is_due_at_the_least_gap_or_after_the_quiet() {
        let t0 = Instant::now();
        let mut pace = Pace::new(State::Running, t0);
        assert_eq!(pace.due(false, &State::Running), None);
        pace.changed();
        assert_eq!(pace.due(false, &State::Running), Some(t0 + QUIET));
        assert_eq!(pace.due(true, &State::Running), Some(t0 + LEAST_GAP));
        assert_eq!(pace.due(false, &State::Paused), Some(t0 + LEAST_GAP));
        // What `due` names, `send` lets through.
        assert!(pace.send(false, &State::Running, t0 + QUIET));
        assert_eq!(pace.due(false, &State::Running), None);
    }

    #[test]
    fn the_wake_sleeps_until_rung_due_or_closed() {
        let wake = std::sync::Arc::new(Wake::default());
        let soon = Instant::now() + Duration::from_millis(20);
        assert_eq!(wake.wait(Some(soon)), Woke::Due);
        wake.ring();
        assert_eq!(wake.wait(None), Woke::Rung);
        let ringer = {
            let wake = wake.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                drop(WakeGuard(wake));
            })
        };
        assert_eq!(wake.wait(None), Woke::Closed);
        ringer.join().unwrap();
        // Closed stays closed.
        wake.ring();
        assert_eq!(wake.wait(None), Woke::Closed);
    }
}
