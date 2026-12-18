// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The frame decoder allocates nothing per frame once it runs: not for mono, stereo or 5.1, not
//! with SBR, and not for coupling channel elements, dependently or independently switched (their
//! state is made once per element tag, the first time the tag comes).
//!
//! A counting global allocator (this test binary only) counts the allocations of the thread
//! that decodes.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use lj_codec_aac::{FrameDecoder, MAX_OUTPUT};

struct Counting;

thread_local! {
    static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
}

fn count() {
    // `try_with`: the thread's slot may already be gone while the thread ends.
    let _ = ALLOCATIONS.try_with(|c| c.set(c.get() + 1));
}

// SAFETY: every call goes to the system allocator with the caller's arguments unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

fn allocations() -> u64 {
    ALLOCATIONS.with(Cell::get)
}

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: usize,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        for i in (0..count).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (value >> i) & 1 != 0 {
                *self.bytes.last_mut().unwrap() |= 0x80 >> (self.used % 8);
            }
            self.used += 1;
        }
    }
}

/// A long-window channel whose first `bands` bands are noise (no spectral data to write; every
/// band after the first is a scalefactor delta of 0, whose code is the single bit 0).
fn noise(w: &mut Bits, bands: u32, short: bool) {
    w.put(120, 8);
    w.put(0, 1);
    if short {
        w.put(2, 2);
        w.put(0, 1);
        w.put(bands, 4);
        w.put(0x7f, 7);
        w.put(13, 4);
        w.put(bands, 3);
    } else {
        w.put(0, 2);
        w.put(0, 1);
        w.put(bands, 6);
        w.put(0, 1);
        w.put(13, 4);
        w.put(bands, 5);
    }
    w.put(256 + 30, 9);
    for _ in 1..bands {
        w.put(0, 1);
    }
    w.put(0, 3); // no pulse, TNS or gain control
}

fn element(w: &mut Bits, id: u32, tag: u32) {
    w.put(id, 3);
    w.put(tag, 4);
    if id == 1 {
        w.put(0, 1);
        noise(w, 20, false);
    }
    noise(w, 20, false);
}

/// A coupling channel into the single element of tag 0 and both channels of the pair of tag 0:
/// band-wise gains (dependent) or common ones.
fn coupling(w: &mut Bits, tag: u32, independent: bool, short: bool) {
    w.put(2, 3);
    w.put(tag, 4);
    w.put(independent as u32, 1);
    w.put(1, 3); // two targets
    w.put(0, 1);
    w.put(0, 4);
    w.put(1, 1);
    w.put(0, 4);
    w.put(1, 1);
    w.put(1, 1);
    w.put(1, 1); // after TNS
    w.put(1, 1); // signed
    w.put(1, 2);
    let bands = if short { 5 } else { 12 };
    noise(w, bands, short);
    for list in 1..3 {
        if independent || list == 2 {
            if !independent {
                w.put(1, 1);
            }
            w.put(0, 1);
        } else {
            w.put(0, 1);
            for _ in 0..bands {
                w.put(0, 1);
            }
        }
    }
}

fn config(object_type: u32, rate: u32, channels: u32) -> Vec<u8> {
    let mut w = Bits::default();
    w.put(object_type, 5);
    w.put(rate, 4);
    w.put(channels, 4);
    if object_type == 5 {
        w.put(rate - 3, 4);
        w.put(2, 5);
    }
    w.put(0, 3);
    w.bytes
}

fn steady_state_allocations(config: &[u8], unit: &[u8], couplings: u64) -> u64 {
    let start = allocations();
    let mut d = FrameDecoder::new();
    assert!(d.configure(config));
    // The counter counts: making a decoder allocates.
    assert!(allocations() > start);
    let mut out = vec![0.0f32; MAX_OUTPUT];
    for _ in 0..4 {
        d.decode(unit, &mut out).expect("decodes");
    }
    let before = allocations();
    for _ in 0..50 {
        d.decode(unit, &mut out).expect("decodes");
    }
    let after = allocations();
    assert_eq!(d.coupling_elements(), 54 * couplings);
    after - before
}

#[test]
fn no_allocation_per_frame() {
    let unit = |ids: &[u32], cces: &[(u32, bool, bool)]| {
        let mut w = Bits::default();
        for &id in ids {
            element(&mut w, id, 0);
        }
        for &(tag, independent, short) in cces {
            coupling(&mut w, tag, independent, short);
        }
        w.put(7, 3);
        w.bytes
    };
    let cases: [(&str, Vec<u8>, Vec<u8>); 7] = [
        ("mono", config(2, 4, 1), unit(&[0], &[])),
        ("stereo", config(2, 4, 2), unit(&[1], &[])),
        ("5.1", config(2, 4, 6), unit(&[0, 1, 1, 3], &[])),
        ("5.1 HE-AAC", config(5, 7, 6), unit(&[0, 1, 1, 3], &[])),
        (
            "3.0 with dependent coupling",
            config(2, 4, 3),
            unit(&[0, 1], &[(0, false, false), (1, false, false)]),
        ),
        (
            "3.0 with independent coupling",
            config(2, 4, 3),
            unit(&[0, 1], &[(2, true, true), (3, true, false)]),
        ),
        (
            "5.1 HE-AAC with both",
            config(5, 7, 6),
            unit(&[0, 1, 1, 3], &[(0, false, false), (9, true, true)]),
        ),
    ];
    for (name, config, unit) in &cases {
        let couplings = if name.contains("coupling") || name.contains("both") {
            2
        } else {
            0
        };
        assert_eq!(
            steady_state_allocations(config, unit, couplings),
            0,
            "{name}"
        );
    }
}
