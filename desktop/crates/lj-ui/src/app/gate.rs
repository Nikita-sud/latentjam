// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Which of the player's reports reach the window.
//!
//! Every report that reaches the window draws a frame. A window nobody can see needs none, and a
//! window that is on screen while its owner works in another program needs the seek line and the
//! clock only now and then: the graphics driver of macOS keeps a block of some 300 MB for as long
//! as frames come more often than about once in a second and a half, and lets it go when they
//! stop. So a hidden window gets nothing, a calm one gets a report every three seconds, and a
//! change that matters (another track, pause, the queue, the volume, a seek) always goes through
//! at once.
//!
//! On macOS the seek line and the clock are a picture of their own (`crate::patch`): then a
//! steady report (only the position moved, and by as much as the time) needs no frame at all,
//! in or out of use, and goes to the picture alone.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use lj_player::PlayerState;

use crate::patch::Route;

/// The gap between two reports to a calm window. Longer than the driver's own patience (frames
/// 1.6 s apart still kept the block in most samples of the macOS measurement of 2026-12-14).
pub const CALM_PERIOD_MS: i64 = 3_000;
/// A position this far from where steady playing would have put it is a seek, and is shown.
const SEEK_SLACK_MS: i64 = 1_500;

/// All of a report but the position: what must be shown the moment it changes.
#[derive(Clone, PartialEq, Debug)]
pub struct Rest(String);

impl Rest {
    pub fn of(s: &PlayerState) -> Rest {
        Rest(format!(
            "{:?}|{}|{}|{:p}|{}|{}|{:?}|{:?}|{}|{}|{:p}|{}|{}|{}|{:?}|{}|{:?}|{:?}|{:?}|{}|{:?}|{}|{}|{:?}|{}|{:?}|{:?}",
            s.track.as_ref().map(|t| &t.id),
            s.playing,
            s.duration_ms,
            Arc::as_ptr(&s.queue),
            s.queue.len(),
            s.queue_index,
            s.repeat,
            s.shuffle_mode,
            s.smart_available,
            s.smart_planning,
            Arc::as_ptr(&s.smart_continuations),
            s.volume.to_bits(),
            s.crossfade_seconds,
            s.normalize_volume,
            s.normalization,
            s.adaptive_crossfade,
            s.equalizer,
            s.sleep_timer,
            s.last_error,
            // Settings → Sound's device list and output level follow these.
            s.output_choice.to_stored(),
            s.output_device.as_ref().map(|d| (&d.id, &d.name)),
            s.output_fell_back,
            s.output_route,
            // The answer to a "Clear history" the window waits for.
            s.history_clearing,
            s.file_failures,
            // The equalizer's graph follows it.
            s.stream_rate,
            // The same song begun again (an arrow held on the seek line ends there).
            s.play_number,
        ))
    }
}

/// The last report that was let through.
#[derive(Clone, Debug)]
pub struct Sent {
    pub rest: Rest,
    pub position_ms: i64,
    pub playing: bool,
    pub at_ms: i64,
}

/// Whether a report goes to the window. `calm`: the window is on screen but its owner is
/// elsewhere, and nothing in it follows the position closely (no lyrics, no big player).
pub fn passes(
    shown: bool,
    calm: bool,
    last: Option<&Sent>,
    rest: &Rest,
    position_ms: i64,
    now_ms: i64,
) -> bool {
    if !shown {
        return false;
    }
    let Some(last) = last else {
        return true;
    };
    if !calm || *rest != last.rest {
        return true;
    }
    let since = now_ms - last.at_ms;
    jumped(last, position_ms, now_ms) || since >= CALM_PERIOD_MS
}

/// The position is not where steady playing since `last` would have put it: a seek.
fn jumped(last: &Sent, position_ms: i64, now_ms: i64) -> bool {
    let since = now_ms - last.at_ms;
    let expected = last.position_ms + if last.playing { since } else { 0 };
    (position_ms - expected).abs() > SEEK_SLACK_MS
}

/// Where a report goes. `picture`: the seek line and the clock are a picture on screen that
/// steady reports can move alone (and nothing else in the window follows the position).
pub fn route(
    shown: bool,
    calm: bool,
    picture: bool,
    last: Option<&Sent>,
    rest: &Rest,
    position_ms: i64,
    now_ms: i64,
) -> Route {
    if !shown {
        return Route::Drop;
    }
    if picture {
        return match last {
            Some(last) if *rest == last.rest && !jumped(last, position_ms, now_ms) => Route::Patch,
            _ => Route::Update,
        };
    }
    if passes(shown, calm, last, rest, position_ms, now_ms) {
        Route::Update
    } else {
        Route::Drop
    }
}

/// The gate as the player's listener holds it.
#[derive(Clone)]
pub struct Gate {
    pub shown: Arc<AtomicBool>,
    pub calm: Arc<AtomicBool>,
    last: Arc<Mutex<Option<Sent>>>,
    start: Instant,
}

impl Gate {
    pub fn new(shown: Arc<AtomicBool>) -> Gate {
        Gate {
            shown,
            calm: Arc::new(AtomicBool::new(false)),
            last: Arc::new(Mutex::new(None)),
            start: Instant::now(),
        }
    }

    /// True when this report is to be drawn; it is then remembered as the last one shown.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn take(&self, s: &PlayerState) -> bool {
        self.route(s, false) == Route::Update
    }

    /// Where this report goes (see [`route`]); a report that goes anywhere is remembered as the
    /// last one shown.
    pub fn route(&self, s: &PlayerState, picture: bool) -> Route {
        let now_ms = i64::try_from(self.start.elapsed().as_millis()).unwrap_or(i64::MAX);
        let rest = Rest::of(s);
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let to = route(
            self.shown.load(Ordering::Relaxed),
            self.calm.load(Ordering::Relaxed),
            picture,
            last.as_ref(),
            &rest,
            s.position_ms,
            now_ms,
        );
        if to != Route::Drop {
            *last = Some(Sent {
                rest,
                position_ms: s.position_ms,
                playing: s.playing,
                at_ms: now_ms,
            });
        }
        to
    }

    /// Forgets the last report, so the next one is drawn whatever it holds (the window came back).
    pub fn reset(&self) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rest(n: u8) -> Rest {
        Rest(format!("r{n}"))
    }

    fn sent(position_ms: i64, playing: bool, at_ms: i64) -> Sent {
        Sent {
            rest: rest(1),
            position_ms,
            playing,
            at_ms,
        }
    }

    #[test]
    fn a_window_nobody_sees_gets_nothing() {
        assert!(!passes(false, false, None, &rest(1), 0, 0));
        assert!(!passes(
            false,
            true,
            Some(&sent(0, true, 0)),
            &rest(2),
            9_000,
            9_000
        ));
    }

    #[test]
    fn the_first_report_and_every_report_to_a_window_in_use_are_shown() {
        assert!(passes(true, true, None, &rest(1), 0, 0));
        assert!(passes(
            true,
            false,
            Some(&sent(0, true, 0)),
            &rest(1),
            500,
            500
        ));
    }

    #[test]
    fn a_calm_window_follows_the_position_every_three_seconds() {
        let last = sent(10_000, true, 1_000);
        assert!(!passes(true, true, Some(&last), &rest(1), 10_500, 1_500));
        assert!(!passes(true, true, Some(&last), &rest(1), 12_500, 3_500));
        assert!(passes(true, true, Some(&last), &rest(1), 13_000, 4_000));
    }

    #[test]
    fn a_calm_window_shows_a_change_and_a_seek_at_once() {
        let last = sent(10_000, true, 1_000);
        assert!(passes(true, true, Some(&last), &rest(2), 10_500, 1_500));
        assert!(passes(true, true, Some(&last), &rest(1), 60_000, 1_500));
        assert!(passes(true, true, Some(&last), &rest(1), 2_000, 1_500));
    }

    #[test]
    fn a_paused_calm_window_is_left_alone_until_three_seconds_pass() {
        let last = sent(10_000, false, 1_000);
        assert!(!passes(true, true, Some(&last), &rest(1), 10_000, 2_000));
        assert!(passes(true, true, Some(&last), &rest(1), 10_000, 4_000));
    }

    #[test]
    fn with_the_picture_steady_reports_skip_the_window_in_use_or_not() {
        let last = sent(10_000, true, 1_000);
        for calm in [false, true] {
            assert_eq!(
                route(true, calm, true, Some(&last), &rest(1), 10_500, 1_500),
                Route::Patch
            );
        }
        // Paused, the position stays where it was: steady too.
        let paused = sent(10_000, false, 1_000);
        assert_eq!(
            route(true, false, true, Some(&paused), &rest(1), 10_000, 9_000),
            Route::Patch
        );
    }

    #[test]
    fn with_the_picture_a_change_a_seek_or_a_first_report_still_reach_the_window() {
        let last = sent(10_000, true, 1_000);
        assert_eq!(
            route(true, false, true, None, &rest(1), 0, 0),
            Route::Update
        );
        assert_eq!(
            route(true, true, true, Some(&last), &rest(2), 10_500, 1_500),
            Route::Update
        );
        assert_eq!(
            route(true, true, true, Some(&last), &rest(1), 60_000, 1_500),
            Route::Update
        );
        assert_eq!(
            route(true, false, true, Some(&last), &rest(1), 2_000, 1_500),
            Route::Update
        );
    }

    #[test]
    fn a_window_nobody_sees_gets_no_picture_either() {
        let last = sent(10_000, true, 1_000);
        assert_eq!(
            route(false, false, true, Some(&last), &rest(1), 10_500, 1_500),
            Route::Drop
        );
    }

    #[test]
    fn without_the_picture_the_route_is_the_old_gate() {
        let last = sent(10_000, true, 1_000);
        assert_eq!(
            route(true, true, false, Some(&last), &rest(1), 10_500, 1_500),
            Route::Drop
        );
        assert_eq!(
            route(true, false, false, Some(&last), &rest(1), 10_500, 1_500),
            Route::Update
        );
        assert_eq!(
            route(true, true, false, Some(&last), &rest(1), 13_000, 4_000),
            Route::Update
        );
    }

    #[test]
    fn steady_reports_move_the_mark_seeks_are_measured_from() {
        let gate = Gate::new(Arc::new(AtomicBool::new(true)));
        let mut s = PlayerState {
            playing: true,
            ..PlayerState::default()
        };
        assert_eq!(gate.route(&s, true), Route::Update);
        // Reports a few milliseconds apart in a test: a position that moves far is a seek,
        // one that stays is steady, and the next is measured from the last steady one.
        s.position_ms = 1_000;
        assert_eq!(gate.route(&s, true), Route::Patch);
        s.position_ms = 3_000;
        assert_eq!(gate.route(&s, true), Route::Update);
        s.position_ms = 3_100;
        assert_eq!(gate.route(&s, true), Route::Patch);
        gate.shown.store(false, Ordering::Relaxed);
        assert_eq!(gate.route(&s, true), Route::Drop);
    }

    #[test]
    fn the_gate_remembers_what_it_let_through() {
        let gate = Gate::new(Arc::new(AtomicBool::new(true)));
        gate.calm.store(true, Ordering::Relaxed);
        let s = PlayerState::default();
        assert!(gate.take(&s));
        assert!(!gate.take(&s));
        gate.reset();
        assert!(gate.take(&s));
        gate.shown.store(false, Ordering::Relaxed);
        gate.reset();
        assert!(!gate.take(&s));
    }
}
