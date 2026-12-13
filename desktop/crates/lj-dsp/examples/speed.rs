// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Speed of the equalizer and the loudness meter, x realtime, on the same material and settings
//! as `tests/ref/lj_dsp_ref bench` (60 s of stereo 44.1 kHz noise, 512-frame blocks for the
//! equalizer, 4096-frame chunks for the meter). Run with `cargo run --release --example speed`.

use std::time::Instant;

use lj_dsp::{EqSettings, Equalizer, LoudnessMeter};

const RATE: u32 = 44100;
const SECONDS: usize = 60;

fn signal() -> Vec<f32> {
    let mut s = vec![0.0f32; RATE as usize * SECONDS * 2];
    let mut x: u64 = 0x1234567;
    for v in s.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *v = ((x >> 40) as i64 - (1 << 23)) as f32 / (1 << 23) as f32 * 0.25;
    }
    s
}

fn bench_eq(signal: &[f32], settings: &EqSettings, fast_path: bool) -> f64 {
    let mut eq = Equalizer::new(RATE, 2).unwrap();
    eq.set_idle_fast_path(fast_path);
    eq.set_settings(settings);
    eq.reset();
    let mut block = vec![0.0f32; 512 * 2];
    let start = Instant::now();
    for chunk in signal.chunks_exact(block.len()) {
        block.copy_from_slice(chunk);
        eq.process_f32(&mut block);
    }
    std::hint::black_box(&block);
    start.elapsed().as_secs_f64()
}

fn bench_loudness(signal: &[f32]) -> f64 {
    let start = Instant::now();
    let mut m = LoudnessMeter::new(RATE, 2).unwrap();
    for chunk in signal.chunks(4096 * 2) {
        m.add(chunk);
    }
    std::hint::black_box(m.finish());
    start.elapsed().as_secs_f64()
}

fn main() {
    let s = signal();
    let audio = SECONDS as f64;
    let mut levels = [0i32; 10];
    for (i, l) in levels.iter_mut().enumerate() {
        *l = (if i % 2 == 1 { -1 } else { 1 }) * (300 + 100 * i as i32);
    }
    let active = EqSettings {
        enabled: true,
        levels,
        bass: 500,
        preamp: -600,
    };
    bench_eq(&s, &active, true);
    let t = bench_eq(&s, &active, true);
    println!(
        "Rust equalizer, 10 bands + bass, stereo 44.1 kHz: {:.1} x realtime ({t:.3} s for {SECONDS} s)",
        audio / t
    );
    let flat = EqSettings::default();
    let t = bench_eq(&s, &flat, true);
    println!(
        "Rust equalizer, bypass (flat, unity level), stereo 44.1 kHz: {:.1} x realtime ({t:.3} s)",
        audio / t
    );
    let t = bench_eq(&s, &flat, false);
    println!(
        "Rust equalizer, bypass without the idle shortcut (as the C++ does it): {:.1} x realtime ({t:.3} s)",
        audio / t
    );
    let t = bench_loudness(&s);
    println!(
        "Rust loudness meter, stereo 44.1 kHz: {:.1} x realtime ({t:.3} s)",
        audio / t
    );
}
