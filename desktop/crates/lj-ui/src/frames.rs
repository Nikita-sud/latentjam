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
//! A frame's work starts with the first message after the frame before (or its first view).
//! Only macOS tells when a frame reached the screen; on Linux and Windows a frame ends when the
//! window's widgets are drawn ([`drawing_done`]), before the renderer fills the pixels.
//!
//! Any level also reports a window step that kept the thread longer than a frame:
//! `[slow] update <message> <ms>` and `[slow] view <ms>`.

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

pub fn on() -> bool {
    level() > 0
}

/// `LATENTJAM_FRAMES=2` also names every message. A message's work begins the frame it asks
/// for, when no frame is in the making yet.
pub fn message(m: &impl std::fmt::Debug) {
    if !on() {
        return;
    }
    BEGAN.with(|b| {
        if b.get().is_none() {
            b.set(Some(Instant::now()));
        }
    });
    if level() == 2 {
        eprintln!("[msg] {}", name_of(m));
    }
}

/// The variant names of a message, outer to inner (`X::StatsReady`), from its `Debug` text.
/// Only the first few dozen characters are ever formatted: a message carrying a whole library
/// costs the same as one carrying nothing.
fn name_of(m: &impl std::fmt::Debug) -> String {
    /// Takes characters until it has `room` of them, then refuses more, which ends the
    /// formatting (derived `Debug` stops at the first refused write).
    struct Head {
        text: String,
        room: usize,
    }
    impl std::fmt::Write for Head {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            for c in s.chars() {
                if self.room == 0 {
                    return Err(std::fmt::Error);
                }
                self.text.push(c);
                self.room -= 1;
            }
            Ok(())
        }
    }
    let mut head = Head {
        text: String::new(),
        room: 64,
    };
    let _ = std::fmt::write(&mut head, format_args!("{m:?}"));
    variant_path(&head.text)
}

/// `A(B(C { .. }))` → `A::B::C`: names joined while each is followed by `(` and another name.
fn variant_path(text: &str) -> String {
    let mut names: Vec<&str> = Vec::new();
    let mut rest = text;
    loop {
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let name = &rest[..end];
        if name.is_empty() || !name.starts_with(|c: char| c.is_alphabetic() || c == '_') {
            break;
        }
        names.push(name);
        match rest[end..].strip_prefix('(') {
            Some(inner) => rest = inner,
            None => break,
        }
    }
    names.join("::")
}

/// A step longer than this is reported: one frame at 60 Hz.
const SLOW_MS: f32 = 16.7;

/// The start of a step of the window's thread to time (`None` when nothing is reported).
pub fn step() -> Option<Instant> {
    on().then(Instant::now)
}

/// Reports the step begun at `began` when it took longer than a frame, named by `name`.
pub fn step_done(began: Option<Instant>, name: impl FnOnce() -> String) {
    let Some(began) = began else {
        return;
    };
    let ms = began.elapsed().as_secs_f32() * 1000.0;
    if ms > SLOW_MS {
        eprintln!("[slow] {} {ms:.1} ms", name());
    }
}

/// [`name_of`] for callers outside this module.
pub fn name(m: &impl std::fmt::Debug) -> String {
    name_of(m)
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

/// The window's drawing is done (called after the root's `draw`). On Linux and Windows this is
/// the end of a frame's own work: what follows (the software renderer filling the pixels, the
/// GPU's work, handing the picture to the screen) is not seen from here, so there `cost` is from
/// the frame's first message or view to the end of its drawing. macOS waits for the hand-over.
pub fn drawing_done() {
    #[cfg(not(target_os = "macos"))]
    if on() {
        handed_over();
    }
}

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
    fn a_message_is_named_by_its_variants_only() {
        #[derive(Debug)]
        #[allow(dead_code)]
        enum Inner {
            StatsReady(u64, Vec<u32>),
            Plain,
        }
        #[derive(Debug)]
        #[allow(dead_code)]
        enum Outer {
            X(Inner),
            Scrolled { y: f32 },
            Big(Vec<String>),
        }
        let big: Vec<String> = (0..100_000).map(|i| format!("track {i}")).collect();
        assert_eq!(name_of(&Outer::Big(big)), "Big");
        assert_eq!(
            name_of(&Outer::X(Inner::StatsReady(3, vec![1; 100_000]))),
            "X::StatsReady"
        );
        assert_eq!(name_of(&Outer::X(Inner::Plain)), "X::Plain");
        assert_eq!(name_of(&Outer::Scrolled { y: 1.0 }), "Scrolled");
        assert_eq!(
            variant_path("Player(PlayerState { a: 1 })"),
            "Player::PlayerState"
        );
    }

    #[test]
    fn no_timed_frames_no_summary() {
        assert_eq!(summary(&[]), "");
    }
}
