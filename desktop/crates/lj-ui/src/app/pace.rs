// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How often the analysis' status reaches the window. Every status that reaches it draws a
//! frame, and while the library is analysed the status changes about twice a second; only the
//! analysis' own card in Settings needs every change. Elsewhere the sidebar's quiet line follows
//! once in four seconds, and a change of state (paused, finished, stopped) comes at once.

use std::time::{Duration, Instant};

use lj_app_analysis::State;

/// The gap between two statuses while the analysis' card is not on screen.
pub const QUIET: Duration = Duration::from_secs(4);

/// Whether a changed status goes to the window now. `watched`: the analysis' card (or its list of
/// failures) is on screen.
pub fn send_now(watched: bool, sent: &State, now: &State, since_sent: Duration) -> bool {
    watched || sent != now || since_sent >= QUIET
}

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
            State::Stopped("models".into()),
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
}
