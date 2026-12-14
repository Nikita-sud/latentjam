// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LATENTJAM_FRAMES=1`: once a second, how many times the window was built (views) and drawn
//! (draws), on stderr. A check of what an event costs: one wheel step should be one view and one
//! draw. `LATENTJAM_FRAMES=2` also names every message, to find what asked for the others.
//!
//! With the counts comes what the frames of that second took. `cost` is one frame from the
//! start of its work (the view built for it, or its drawing when no view was) to the moment
//! the frame was handed to the screen; with a renderer that waits for the display it includes
//! that wait. `gap` is the time between two frames handed over one after another, which is
//! what the eye gets: in a steady scroll a gap of two display periods is one missed frame.
//! Both are given as median / 95th percentile / worst, in milliseconds. `LATENTJAM_FRAMES=3`
//! also prints every frame as `[frame] <clock time, ms> <cost> <gap> <prepared>`, for sums of
//! one's own; `prepared` is the part of the cost before the drawing began (view and layout).
//! The end of a frame is only known on macOS; elsewhere the counts come alone.

use std::cell::{Cell, RefCell};
use std::sync::OnceLock;
use std::time::Instant;

thread_local! {
    static COUNTS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    static SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
    /// When the work for the frame now in the making began.
    static BEGAN: Cell<Option<Instant>> = const { Cell::new(None) };
    /// When the drawing of that frame began.
    static DRAWING: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Whether the end of the frame now in the making is already asked for.
    static WAITING: Cell<bool> = const { Cell::new(false) };
    /// When the frame before was handed over.
    static LAST: Cell<Option<Instant>> = const { Cell::new(None) };
    /// (cost, gap) of this second's frames, in milliseconds.
    static TIMES: RefCell<Vec<(f32, f32)>> = const { RefCell::new(Vec::new()) };
}

fn level() -> u8 {
    static LEVEL: OnceLock<u8> = OnceLock::new();
    *LEVEL.get_or_init(|| match std::env::var("LATENTJAM_FRAMES") {
        Ok(v) => v.trim().parse().unwrap_or(1),
        Err(_) => 0,
    })
}

fn on() -> bool {
    level() > 0
}

/// `LATENTJAM_FRAMES=2` also names every message.
pub fn message(m: &impl std::fmt::Debug) {
    if level() == 2 {
        let s = format!("{m:?}");
        eprintln!("[msg] {}", s.chars().take(60).collect::<String>());
    }
}

pub fn viewed() {
    if on() {
        COUNTS.with(|c| c.set((c.get().0 + 1, c.get().1)));
        // Several views may be built for one frame: its work began with the first.
        BEGAN.with(|b| {
            if b.get().is_none() {
                b.set(Some(Instant::now()));
            }
        });
    }
}

pub fn drawn() {
    if !on() {
        return;
    }
    COUNTS.with(|c| c.set((c.get().0, c.get().1 + 1)));
    let now = Instant::now();
    let began = BEGAN.with(|b| *b.get().get_or_insert(now));
    BEGAN.with(|b| b.set(Some(began)));
    DRAWING.with(|d| d.set(Some(now)));
    wait_for_the_end();
    let since = SINCE.with(|s| *s.get().get_or_insert(now));
    SINCE.with(|s| s.set(Some(since)));
    if now.duration_since(since).as_secs_f32() >= 1.0 {
        let (v, d) = COUNTS.with(|c| c.replace((0, 0)));
        SINCE.with(|s| s.set(Some(now)));
        let times = TIMES.with(|t| std::mem::take(&mut *t.borrow_mut()));
        eprintln!("[frames] {v} views, {d} draws{}", summary(&times));
    }
}

/// Asks to be told when the frame being drawn has been handed to the screen.
fn wait_for_the_end() {
    #[cfg(target_os = "macos")]
    if !WAITING.with(|w| w.replace(true)) {
        lj_platform::after_this_event(handed_over);
    }
}

#[cfg(target_os = "macos")]
fn handed_over() {
    WAITING.with(|w| w.set(false));
    let now = Instant::now();
    let Some(began) = BEGAN.with(|b| b.take()) else {
        return;
    };
    let cost = now.duration_since(began).as_secs_f32() * 1000.0;
    let gap = LAST
        .with(|l| l.replace(Some(now)))
        .map_or(0.0, |last| now.duration_since(last).as_secs_f32() * 1000.0);
    TIMES.with(|t| t.borrow_mut().push((cost, gap)));
    if level() == 3 {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        // How much of the cost went before the drawing began: the view and its layout.
        let prepared = DRAWING
            .with(|d| d.take())
            .map_or(0.0, |d| d.duration_since(began).as_secs_f32() * 1000.0);
        eprintln!("[frame] {at} {cost:.2} {gap:.2} {prepared:.2}");
    }
}

/// `; cost a/b/c ms, gap a/b/c ms` of the frames, or nothing when none was timed.
fn summary(times: &[(f32, f32)]) -> String {
    if times.is_empty() {
        return String::new();
    }
    let cost = three(times.iter().map(|t| t.0).collect());
    let gap = three(times.iter().map(|t| t.1).collect());
    format!("; cost {cost} ms, gap {gap} ms")
}

/// Median / 95th percentile / worst.
fn three(mut values: Vec<f32>) -> String {
    values.sort_by(f32::total_cmp);
    let at = |share: f32| values[((values.len() - 1) as f32 * share).round() as usize];
    format!("{:.1}/{:.1}/{:.1}", at(0.5), at(0.95), at(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_gives_median_95th_and_worst() {
        let times: Vec<(f32, f32)> = (1..=100).map(|i| (i as f32, 2.0 * i as f32)).collect();
        assert_eq!(
            summary(&times),
            "; cost 51.0/95.0/100.0 ms, gap 102.0/190.0/200.0 ms"
        );
    }

    #[test]
    fn no_timed_frames_no_summary() {
        assert_eq!(summary(&[]), "");
    }
}
