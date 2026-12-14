// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `LATENTJAM_FRAMES=1`: once a second, how many times the window was built (views) and drawn
//! (draws), on stderr. A check of what an event costs: one wheel step should be one view and one
//! draw. `LATENTJAM_FRAMES=2` also names every message, to find what asked for the others.

use std::cell::Cell;
use std::sync::OnceLock;
use std::time::Instant;

thread_local! {
    static COUNTS: Cell<(u32, u32)> = const { Cell::new((0, 0)) };
    static SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LATENTJAM_FRAMES").is_some())
}

/// `LATENTJAM_FRAMES=2` also names every message.
pub fn message(m: &impl std::fmt::Debug) {
    static ALL: OnceLock<bool> = OnceLock::new();
    if *ALL.get_or_init(|| std::env::var("LATENTJAM_FRAMES").as_deref() == Ok("2")) {
        let s = format!("{m:?}");
        eprintln!("[msg] {}", s.chars().take(60).collect::<String>());
    }
}

pub fn viewed() {
    if on() {
        COUNTS.with(|c| c.set((c.get().0 + 1, c.get().1)));
    }
}

pub fn drawn() {
    if !on() {
        return;
    }
    COUNTS.with(|c| c.set((c.get().0, c.get().1 + 1)));
    let now = Instant::now();
    let since = SINCE.with(|s| *s.get().get_or_insert(now));
    SINCE.with(|s| s.set(Some(since)));
    if now.duration_since(since).as_secs_f32() >= 1.0 {
        let (v, d) = COUNTS.with(|c| c.replace((0, 0)));
        SINCE.with(|s| s.set(Some(now)));
        eprintln!("[frames] {v} views, {d} draws");
    }
}
