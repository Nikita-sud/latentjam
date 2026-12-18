// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Deterministic mutation runs for the container readers' tests (lj-codecs' Ogg reader,
//! lj-mp4, lj-mkv through lj-codec-mkv): seeds the readers' own test writers build, and the
//! files of `tools/fuzz/corpus`, damaged by a seeded generator (bit flips, random bytes, runs,
//! truncation, a stretch duplicated or deleted, size-like fields made huge), each run on a
//! worker thread under three limits:
//!
//! - no panic (the worker's panic fails the test and names the input);
//! - no unbounded allocation: a counting allocator (this test binary only) tracks the worker
//!   thread's live bytes, and an input whose peak over its start passes the cap fails;
//! - no endless loop: an input that does not finish in time fails (the reader's own loops),
//!   and the exercising code counts its iterations against a bound of its own.
//!
//! Every error must be a clean `Err`, which the readers' signatures already make the only
//! other way out.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

struct Tracking;

thread_local! {
    static LIVE: Cell<i64> = const { Cell::new(0) };
    static PEAK: Cell<i64> = const { Cell::new(0) };
}

fn grow(by: i64) {
    // `try_with`: the thread's slots may already be gone while the thread ends.
    let _ = LIVE.try_with(|l| {
        let v = l.get() + by;
        l.set(v);
        let _ = PEAK.try_with(|p| p.set(p.get().max(v)));
    });
}

// SAFETY: every call goes to the system allocator with the caller's arguments unchanged; the
// bookkeeping touches only const-initialised thread-locals, which never allocate.
unsafe impl GlobalAlloc for Tracking {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        grow(layout.size() as i64);
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        grow(layout.size() as i64);
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        grow(new_size as i64 - layout.size() as i64);
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        grow(-(layout.size() as i64));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static TRACKING: Tracking = Tracking;

/// Deterministic pseudo-random numbers (xorshift64*).
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// Values a damaged size or count field might hold: the largest of each width, the EBML
/// "unknown size" and longest-vint patterns, and an MP4 64-bit size.
const HUGE: [&[u8]; 8] = [
    &[0xFF, 0xFF, 0xFF, 0xFF],
    &[0x7F, 0xFF, 0xFF, 0xFF],
    &[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
    &[0x01, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF],
    &[0x00, 0x00, 0x00, 0x01],
    &[0x0F, 0xFF, 0xFF, 0xFF],
    &[0x80, 0x00, 0x00, 0x00],
    &[0xFF],
];

/// One damaged copy of `seed`: one to three damages (most often one, so that the reader gets
/// past the damage into the rest), of the kinds below.
pub fn mutant(seed: &[u8], r: &mut Rng) -> Vec<u8> {
    let mut d = seed.to_vec();
    let damages = [1, 1, 1, 2, 2, 3][r.below(6) as usize];
    for _ in 0..damages {
        if d.is_empty() {
            break;
        }
        let i = r.below(d.len() as u64) as usize;
        match r.below(8) {
            0 => d[i] ^= 1 << r.below(8),
            1 => d[i] = r.next() as u8,
            2 => {
                let len = (1 + r.below(16) as usize).min(d.len() - i);
                for b in &mut d[i..i + len] {
                    *b = r.next() as u8;
                }
            }
            3 => d.truncate(i),
            4 => {
                // A stretch duplicated in place.
                let len = (1 + r.below(64) as usize).min(d.len() - i);
                let copy = d[i..i + len].to_vec();
                d.splice(i..i, copy);
            }
            5 => {
                let len = (1 + r.below(64) as usize).min(d.len() - i);
                d.drain(i..i + len);
            }
            _ => {
                let v = HUGE[r.below(HUGE.len() as u64) as usize];
                let len = v.len().min(d.len() - i);
                d[i..i + len].copy_from_slice(&v[..len]);
            }
        }
    }
    d
}

/// The files of `tools/fuzz/corpus/<target>`.
pub fn corpus(target: &str) -> Vec<(String, Vec<u8>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tools/fuzz/corpus")
        .join(target);
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_file())
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read(&p).unwrap())
        })
        .collect();
    out.sort();
    assert!(!out.is_empty(), "empty corpus {}", dir.display());
    out
}

/// Runs `exercise` over every seed, every truncation of the seeds up to `cuts` bytes, and
/// `per_seed` mutants of each, on a worker thread: no panic, no input over `time`, and no
/// input whose allocation peak passes `cap(input length)`.
pub fn run(
    name: &str,
    seeds: Vec<(String, Vec<u8>)>,
    per_seed: usize,
    cuts: usize,
    cap: fn(usize) -> i64,
    time: Duration,
    exercise: fn(&[u8]),
) {
    let (tx, rx) = mpsc::channel::<(usize, String)>();
    let worker = std::thread::spawn(move || {
        let mut r = Rng(0x00C0_FFEE_D00D_F00D);
        let mut n = 0usize;
        let mut one = |what: String, input: Vec<u8>| {
            let _ = tx.send((n, what.clone()));
            let start = LIVE.with(Cell::get);
            PEAK.with(|p| p.set(start));
            exercise(&input);
            let peak = PEAK.with(Cell::get) - start;
            assert!(
                peak <= cap(input.len()),
                "{what}: {peak} bytes at the peak for {} bytes of input",
                input.len()
            );
            n += 1;
        };
        for (seed_name, seed) in &seeds {
            one(format!("seed {seed_name}"), seed.clone());
            for cut in 0..seed.len().min(cuts) {
                one(format!("{seed_name} cut at {cut}"), seed[..cut].to_vec());
            }
            for k in 0..per_seed {
                let m = mutant(seed, &mut r);
                one(format!("{seed_name} mutant {k}"), m);
            }
        }
        n
    });
    let mut last = (0, String::from("the start"));
    loop {
        match rx.recv_timeout(time) {
            Ok(m) => last = m,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                panic!("{name}: input {} ({}) runs past {time:?}", last.0, last.1)
            }
        }
    }
    match worker.join() {
        Ok(n) => eprintln!("{name}: {n} inputs"),
        Err(e) => {
            eprintln!("{name}: input {} ({}) failed", last.0, last.1);
            std::panic::resume_unwind(e)
        }
    }
}
