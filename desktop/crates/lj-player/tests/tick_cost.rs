// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A tick, a state told and a place saved cost the same whatever the queue's length: none of
//! them copies the queue. What is allocated on the player's thread is counted. No sound device
//! is opened.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Instant;

use common::*;
use lj_player::{Command, SleepRequest, SleepTimerState, TrackDescriptor};

struct Counting;

thread_local! {
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

fn count(bytes: usize) {
    let _ = BYTES.try_with(|b| b.set(b.get() + bytes));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(layout.size());
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        System.dealloc(at, layout)
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(size);
        System.realloc(at, layout, size)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const ROWS: usize = 50_000;
const TICKS: usize = 200;

#[test]
fn a_tick_does_not_copy_the_queue() {
    let dir = temp_dir("tick-cost");
    let path = dir.join("song.wav");
    write_wav(&path, RATE, &level(3277, 30.0, RATE));
    let tracks: Vec<TrackDescriptor> = (0..ROWS)
        .map(|i| track(&path, &format!("s{i}"), 30_000))
        .collect();
    let timers = [
        ("no timer", None),
        ("a countdown", Some(SleepRequest::Minutes(30))),
        ("the end of the track", Some(SleepRequest::EndOfTrack)),
    ];
    for (what, timer) in timers {
        let mut rig = Rig::new(config(Some(dir.join("data"))));
        rig.send(Command::PlayTracks {
            tracks: tracks.clone(),
            index: ROWS / 2,
        });
        if let Some(timer) = timer {
            rig.send(Command::SleepTimer(timer));
        }
        rig.run_ms(1_000);
        let (bytes, began) = (BYTES.get(), Instant::now());
        for _ in 0..TICKS {
            rig.render_block();
        }
        let (bytes, took) = (BYTES.get() - bytes, began.elapsed());
        println!(
            "{what}: {} bytes and {} us a tick",
            bytes / TICKS,
            took.as_micros() / TICKS as u128
        );
        let state = rig.core.publish_now();
        assert!(state.playing);
        assert_eq!(state.sleep_timer == SleepTimerState::Off, timer.is_none());
        // A row is some hundred bytes: a copy of the queue would be millions.
        assert!(
            bytes / TICKS < 200_000,
            "{what}: {} bytes a tick",
            bytes / TICKS
        );
    }
}
