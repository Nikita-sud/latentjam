// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How long each stage of a press takes, written to standard error when `LJ_SMART_STAGES` is set
//! (to anything): the store load, the library sync, the snapshot's parts, the chain. Nothing is
//! measured or written otherwise. The desktop's addition, for profiling.

use std::sync::OnceLock;
use std::time::Instant;

/// Whether stage timings are written.
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LJ_SMART_STAGES").is_some())
}

static HEAP: OnceLock<fn() -> usize> = OnceLock::new();

/// Adds the live heap (bytes, as `probe` counts them) to every stage line: a measuring program
/// with a counting allocator passes its counter.
pub fn set_heap_probe(probe: fn() -> usize) {
    let _ = HEAP.set(probe);
}

/// A stage being timed: its time is written when it is dropped.
pub struct Stage(Option<(&'static str, Instant)>);

/// Starts timing `name` (nothing when timings are off).
pub fn t(name: &'static str) -> Stage {
    Stage(on().then(|| (name, Instant::now())))
}

impl Drop for Stage {
    fn drop(&mut self) {
        if let Some((name, at)) = self.0 {
            let heap = HEAP.get().map_or(String::new(), |live| {
                format!("  heap {:7.1} MB", live() as f64 / 1_048_576.0)
            });
            eprintln!(
                "[smart stage] {name:<28} {:8.2} ms{heap}",
                at.elapsed().as_secs_f64() * 1e3
            );
        }
    }
}
