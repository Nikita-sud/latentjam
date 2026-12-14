// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! CPU cost of the session's renderer per second of 48 kHz stereo output, in buffers only (no
//! sound device, nothing audible). Run with
//! `cargo run --release -p lj-playback --example playback_cpu`.
//!
//! The sources read a precomputed noise table, so what is timed is the renderer itself: the
//! table copy is measured on its own as "source only" for reference.

use std::time::Instant;

use lj_core::PcmFormat;
use lj_playback::session::{OpenedSource, PlaybackSession, SessionConfig, SourceOpener};
use lj_playback::source::{FnSource, PcmSource};
use lj_playback::TrackDescriptor;

const RATE: u64 = 48_000;
const BLOCK: usize = 512;
const SECONDS: u64 = 120;

fn noise() -> Vec<f32> {
    // A fixed pseudo-random table (xorshift), a little under full scale.
    let mut state = 0x2545_f491_u32;
    (0..65_536)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state as f32 / u32::MAX as f32 - 0.5) * 0.6
        })
        .collect()
}

struct NoiseOpener {
    table: std::sync::Arc<Vec<f32>>,
    track_frames: u64,
}

impl SourceOpener for NoiseOpener {
    fn open(&mut self, _track: &TrackDescriptor, _start_ms: i64) -> lj_core::Result<OpenedSource> {
        let table = self.table.clone();
        let mask = table.len() - 1;
        let source = FnSource::new(2, self.track_frames, move |frame, channel| {
            table[(frame as usize * 2 + channel) & mask]
        });
        Ok(OpenedSource {
            source: Box::new(source),
            pump: None,
            duration_ms: Some((self.track_frames * 1000 / RATE) as i64),
            start_ms: 0,
            link: None,
        })
    }
}

struct Run {
    total_ns: u128,
    total_frames: u64,
    overlap_ns: u128,
    overlap_frames: u64,
}

fn measure(equalizer: Option<lj_dsp::EqSettings>, crossfade_s: i32, track_s: u64) -> Run {
    let opener = NoiseOpener {
        table: std::sync::Arc::new(noise()),
        track_frames: track_s * RATE,
    };
    let config = SessionConfig {
        format: PcmFormat {
            sample_rate: RATE as u32,
            channels: 2,
        },
        max_block_frames: BLOCK,
        equalizer: equalizer.is_some(),
        ring_frames: 4096,
    };
    let (mut session, mut renderer) = PlaybackSession::new(opener, config);
    if let (Some(settings), Some(control)) = (equalizer, session.equalizer()) {
        control.set_settings(&settings);
    }
    session.set_crossfade_seconds(crossfade_s);
    let tracks: Vec<TrackDescriptor> = (0..(SECONDS / track_s + 2))
        .map(|i| TrackDescriptor::titled(&format!("t{i}"), "t"))
        .collect();
    session.play(tracks, 0);
    let mut buffer = vec![0f32; BLOCK * 2];
    let mut run = Run {
        total_ns: 0,
        total_frames: 0,
        overlap_ns: 0,
        overlap_frames: 0,
    };
    let overlap_s = crossfade_s as u64;
    let mut frame = 0u64;
    while frame < SECONDS * RATE {
        session.poll();
        let started = Instant::now();
        renderer.render(&mut buffer);
        let ns = started.elapsed().as_nanos();
        std::hint::black_box(&buffer);
        // With tracks of `track_s` seconds overlapping by `overlap_s`, a new track starts every
        // `track_s - overlap_s` seconds and each seam overlaps for its first `overlap_s` seconds.
        if overlap_s > 0 {
            let period = (track_s - overlap_s) * RATE;
            let into = frame % period;
            if frame >= period && into + BLOCK as u64 <= overlap_s * RATE {
                run.overlap_ns += ns;
                run.overlap_frames += BLOCK as u64;
            }
        }
        run.total_ns += ns;
        run.total_frames += BLOCK as u64;
        frame += BLOCK as u64;
    }
    run
}

fn source_only() -> f64 {
    let table = std::sync::Arc::new(noise());
    let mask = table.len() - 1;
    let mut source = FnSource::new(2, SECONDS * RATE, move |frame, channel| {
        table[(frame as usize * 2 + channel) & mask]
    });
    let mut buffer = vec![0f32; BLOCK * 2];
    let started = Instant::now();
    while !source.ended() {
        source.read(&mut buffer);
        std::hint::black_box(&buffer);
    }
    started.elapsed().as_nanos() as f64 / SECONDS as f64
}

fn per_second(ns: u128, frames: u64) -> f64 {
    ns as f64 / (frames as f64 / RATE as f64)
}

fn main() {
    let eq = lj_dsp::EqSettings {
        enabled: true,
        levels: [700, 600, 450, 250, -150, 500, -350, 450, 600, 700],
        bass: 730,
        preamp: -600,
    };
    let source = source_only();
    let plain = measure(None, 0, 30);
    let at_rest = measure(Some(lj_dsp::EqSettings::default()), 0, 30);
    let with_eq = measure(Some(eq), 0, 30);
    let crossfade = measure(None, 3, 9);
    let crossfade_eq = measure(Some(eq), 3, 9);
    println!("48 kHz stereo, {BLOCK}-frame blocks, {SECONDS} s each; microseconds of CPU per second of output");
    println!("source only (noise table copy): {:8.1}", source / 1000.0);
    println!(
        "plain (gapless queue, no EQ):   {:8.1}",
        per_second(plain.total_ns, plain.total_frames) / 1000.0
    );
    println!(
        "equalizer at rest (tone off, level 0 dB): {:8.1}",
        per_second(at_rest.total_ns, at_rest.total_frames) / 1000.0
    );
    println!(
        "with equalizer (10 bands, bass, preamp, limiter): {:8.1}",
        per_second(with_eq.total_ns, with_eq.total_frames) / 1000.0
    );
    println!(
        "during crossfade, no EQ:        {:8.1}   (whole run {:.1})",
        per_second(crossfade.overlap_ns, crossfade.overlap_frames) / 1000.0,
        per_second(crossfade.total_ns, crossfade.total_frames) / 1000.0
    );
    println!(
        "during crossfade, with EQ:      {:8.1}   (whole run {:.1})",
        per_second(crossfade_eq.overlap_ns, crossfade_eq.overlap_frames) / 1000.0,
        per_second(crossfade_eq.total_ns, crossfade_eq.total_frames) / 1000.0
    );
}
