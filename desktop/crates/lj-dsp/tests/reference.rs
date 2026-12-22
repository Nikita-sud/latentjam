// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Rust port against the app's C++ (tests/ref/lj_dsp_ref, built by tests/ref/build.sh from
//! the real sources with the real flags), byte for byte.
//!
//! The tests are ignored: run them with `LJ_DSP_REF` set to the built driver and `-- --ignored`.
//! `LJ_DSP_CASES` scales the number of random sessions (default 1). The ffmpeg cross-check
//! additionally needs `ffmpeg` on the PATH.
//!
//! Script format (one command per line; PCM comes from the input file in command order, every
//! result goes to the output file in command order, little-endian):
//!   eq_create RATE CH                 -> u8 ok
//!   eq_settings EN L0..L9 BASS PRE
//!   eq_settle | eq_snap | eq_reset | eq_fade_in | eq_start_level HEXBITS
//!   eq_f32 N | eq_planar N            <- N*CH f32   -> N*CH f32
//!   eq_s16 N | eq_s16f N              <- N*CH i16   -> i32 written, written*CH i16 | f32
//!   eq_drain_s16 CAP | eq_drain_f32 CAP             -> i32 written, written*CH i16 | f32
//!   eq_query FRAMES                   -> f64 current, rising, pending_raise, level_ahead; i32 pending, latency
//!   eq_peak                           -> f64
//!   eq_response RATE EN L0..L9 BASS N <- N f32 Hz   -> f32 headroom, N f32 dB
//!   ld_create RATE CH                 -> u8 ok
//!   ld_add N                          <- N*CH f32   -> u8 ok
//!   ld_finish                         -> u8 ok, f64 lufs, f64 dBTP (0 when not ok)
//!   eb_create RATE CH DUAL            -> u8 ok      (libebur128 directly, the app's mode)
//!   eb_add N                          <- N*CH f32
//!   eb_report                         -> f64 global, per channel f64 sample peak, f64 true peak

use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::Command;

use lj_dsp::ebur128::{ChannelWeight, Ebur128};
use lj_dsp::{frequency_response, EqSettings, Equalizer, LoudnessMeter};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ty {
    U8,
    I16,
    I32,
    F32,
    F64,
}

impl Ty {
    fn size(self) -> usize {
        match self {
            Ty::U8 => 1,
            Ty::I16 => 2,
            Ty::I32 => 4,
            Ty::F32 => 4,
            Ty::F64 => 8,
        }
    }
}

/// Field-level comparison statistics of one or more sessions.
#[derive(Default, Debug)]
struct Stats {
    fields: usize,
    differing: usize,
    max_f32: f64,
    max_f64: f64,
    max_i16: i32,
    first: Option<String>,
}

impl Stats {
    fn add(&mut self, other: Stats) {
        self.fields += other.fields;
        self.differing += other.differing;
        self.max_f32 = self.max_f32.max(other.max_f32);
        self.max_f64 = self.max_f64.max(other.max_f64);
        self.max_i16 = self.max_i16.max(other.max_i16);
        if self.first.is_none() {
            self.first = other.first;
        }
    }
}

struct Session {
    name: String,
    script: String,
    input: Vec<u8>,
    output: Vec<u8>,
    /// (output offset, type, count, script line number)
    fields: Vec<(usize, Ty, usize, usize)>,
    lines: usize,
    eq: Option<Equalizer>,
    eq_channels: usize,
    meter: Option<LoudnessMeter>,
    meter_channels: usize,
    eb: Option<Ebur128>,
}

impl Session {
    fn new(name: &str) -> Self {
        Session {
            name: name.to_string(),
            script: String::new(),
            input: Vec::new(),
            output: Vec::new(),
            fields: Vec::new(),
            lines: 0,
            eq: None,
            eq_channels: 0,
            meter: None,
            meter_channels: 0,
            eb: None,
        }
    }

    fn line(&mut self, text: &str) {
        self.script.push_str(text);
        self.script.push('\n');
        self.lines += 1;
    }

    fn out(&mut self, ty: Ty, bytes: &[u8]) {
        let count = bytes.len() / ty.size();
        if count > 0 {
            self.fields.push((self.output.len(), ty, count, self.lines));
        }
        self.output.extend_from_slice(bytes);
    }

    fn out_u8(&mut self, v: bool) {
        self.out(Ty::U8, &[v as u8]);
    }
    fn out_i32(&mut self, v: i32) {
        self.out(Ty::I32, &v.to_le_bytes());
    }
    fn out_f64(&mut self, v: f64) {
        self.out(Ty::F64, &v.to_le_bytes());
    }
    fn out_f32s(&mut self, v: &[f32]) {
        let b: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.out(Ty::F32, &b);
    }
    fn out_i16s(&mut self, v: &[i16]) {
        let b: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        self.out(Ty::I16, &b);
    }
    fn in_f32s(&mut self, v: &[f32]) {
        self.input.extend(v.iter().flat_map(|x| x.to_le_bytes()));
    }
    fn in_i16s(&mut self, v: &[i16]) {
        self.input.extend(v.iter().flat_map(|x| x.to_le_bytes()));
    }

    fn eq(&mut self) -> &mut Equalizer {
        self.eq.as_mut().expect("eq_create first")
    }

    fn eq_create(&mut self, rate: u32, channels: usize) {
        self.line(&format!("eq_create {rate} {channels}"));
        self.eq = Equalizer::new(rate, channels);
        if std::env::var_os("LJ_DSP_SLOW").is_some() {
            if let Some(eq) = self.eq.as_mut() {
                eq.set_idle_fast_path(false);
            }
        }
        self.eq_channels = channels;
        let ok = self.eq.is_some();
        self.out_u8(ok);
    }

    fn eq_settings(&mut self, s: &EqSettings) {
        let mut text = format!("eq_settings {}", s.enabled as i32);
        for l in s.levels {
            let _ = write!(text, " {l}");
        }
        let _ = write!(text, " {} {}", s.bass, s.preamp);
        self.line(&text);
        self.eq().set_settings(s);
    }

    fn eq_simple(&mut self, op: &str) {
        self.line(op);
        let eq = self.eq();
        match op {
            "eq_settle" => eq.settle_preamp(),
            "eq_snap" => eq.snap_preamp(),
            "eq_reset" => eq.reset(),
            "eq_fade_in" => eq.fade_in(),
            _ => unreachable!(),
        }
    }

    fn eq_start_level(&mut self, level: f64) {
        self.line(&format!("eq_start_level {:x}", level.to_bits()));
        self.eq().start_level(level);
    }

    fn eq_f32(&mut self, data: &[f32], planar: bool) {
        let ch = self.eq_channels;
        let frames = data.len() / ch;
        self.line(&format!(
            "{} {frames}",
            if planar { "eq_planar" } else { "eq_f32" }
        ));
        self.in_f32s(&data[..frames * ch]);
        let mut buf = data[..frames * ch].to_vec();
        if planar {
            let mut planes: Vec<Vec<f32>> = (0..ch)
                .map(|c| (0..frames).map(|i| buf[i * ch + c]).collect())
                .collect();
            let mut refs: Vec<&mut [f32]> = planes.iter_mut().map(|p| p.as_mut_slice()).collect();
            self.eq().process_planar(&mut refs);
            for (c, plane) in planes.iter().enumerate() {
                for (i, v) in plane.iter().enumerate() {
                    buf[i * ch + c] = *v;
                }
            }
        } else {
            self.eq().process_f32(&mut buf);
        }
        self.out_f32s(&buf);
    }

    fn eq_s16(&mut self, data: &[i16], float_out: bool) {
        let ch = self.eq_channels;
        let frames = data.len() / ch;
        self.line(&format!(
            "{} {frames}",
            if float_out { "eq_s16f" } else { "eq_s16" }
        ));
        self.in_i16s(&data[..frames * ch]);
        if float_out {
            let mut out = vec![0.0f32; frames * ch];
            let n = self.eq().render_s16_to_f32(&data[..frames * ch], &mut out);
            self.out_i32(n as i32);
            self.out_f32s(&out[..n * ch]);
        } else {
            let mut out = vec![0i16; frames * ch];
            let n = self.eq().render_s16(&data[..frames * ch], &mut out);
            self.out_i32(n as i32);
            self.out_i16s(&out[..n * ch]);
        }
    }

    fn eq_drain(&mut self, capacity: usize, float_out: bool) {
        let ch = self.eq_channels;
        self.line(&format!(
            "{} {capacity}",
            if float_out {
                "eq_drain_f32"
            } else {
                "eq_drain_s16"
            }
        ));
        if float_out {
            let mut out = vec![0.0f32; capacity * ch];
            let n = self.eq().drain_f32(&mut out);
            self.out_i32(n as i32);
            self.out_f32s(&out[..n * ch]);
        } else {
            let mut out = vec![0i16; capacity * ch];
            let n = self.eq().drain_s16(&mut out);
            self.out_i32(n as i32);
            self.out_i16s(&out[..n * ch]);
        }
    }

    fn eq_query(&mut self, frames: i32) {
        self.line(&format!("eq_query {frames}"));
        let eq = self.eq.as_ref().unwrap();
        let v = [
            eq.current_level(),
            eq.rising_level(),
            eq.pending_raise_level(),
            eq.level_ahead(frames),
        ];
        let (p, l) = (eq.pending_frames() as i32, eq.latency_frames() as i32);
        for x in v {
            self.out_f64(x);
        }
        self.out_i32(p);
        self.out_i32(l);
    }

    fn eq_peak(&mut self) {
        self.line("eq_peak");
        let v = self.eq().take_peak_level();
        self.out_f64(v);
    }

    fn eq_response(&mut self, rate: i32, s: &EqSettings, freqs: &[f32]) {
        let mut text = format!("eq_response {rate} {}", s.enabled as i32);
        for l in s.levels {
            let _ = write!(text, " {l}");
        }
        let _ = write!(text, " {} {}", s.bass, freqs.len());
        self.line(&text);
        self.in_f32s(freqs);
        let mut out = vec![0.0f32; freqs.len()];
        let headroom = frequency_response(rate, s.enabled, &s.levels, s.bass, freqs, &mut out);
        self.out(Ty::F32, &headroom.to_le_bytes());
        self.out_f32s(&out);
    }

    fn ld_create(&mut self, rate: u32, channels: usize) {
        self.line(&format!("ld_create {rate} {channels}"));
        self.meter = LoudnessMeter::new(rate, channels);
        self.meter_channels = channels;
        let ok = self.meter.is_some();
        self.out_u8(ok);
    }

    fn ld_add(&mut self, data: &[f32]) {
        let ch = self.meter_channels;
        let frames = data.len() / ch;
        self.line(&format!("ld_add {frames}"));
        self.in_f32s(&data[..frames * ch]);
        let ok = self.meter.as_mut().unwrap().add(&data[..frames * ch]);
        self.out_u8(ok);
    }

    fn ld_finish(&mut self) -> Option<lj_dsp::Loudness> {
        self.line("ld_finish");
        let r = self.meter.as_mut().unwrap().finish();
        self.out_u8(r.is_some());
        self.out_f64(r.map_or(0.0, |r| r.lufs));
        self.out_f64(r.map_or(0.0, |r| r.true_peak_dbtp));
        r
    }

    fn eb_create(&mut self, rate: u32, channels: usize, dual: bool) {
        self.line(&format!("eb_create {rate} {channels} {}", dual as i32));
        let mut eb = Ebur128::new(channels, rate);
        if dual {
            if let Some(eb) = eb.as_mut() {
                eb.set_channel(0, ChannelWeight::DualMono);
            }
        }
        let ok = eb.is_some();
        self.eb = eb;
        self.out_u8(ok);
    }

    fn eb_add(&mut self, data: &[f32]) {
        let ch = self.eb.as_ref().unwrap().channels();
        let frames = data.len() / ch;
        self.line(&format!("eb_add {frames}"));
        self.in_f32s(&data[..frames * ch]);
        self.eb.as_mut().unwrap().add_frames(&data[..frames * ch]);
    }

    fn eb_report(&mut self) {
        self.line("eb_report");
        let eb = self.eb.as_ref().unwrap();
        let mut v = vec![eb.loudness_global()];
        for c in 0..eb.channels() {
            v.push(eb.sample_peak(c).unwrap());
            v.push(eb.true_peak(c).unwrap());
        }
        for x in v {
            self.out_f64(x);
        }
    }

    /// Runs the C++ on the same script and compares every field.
    fn compare(&self, reference: &PathBuf, dir: &std::path::Path) -> Stats {
        let tag = self.name.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
        let (script, input, output) = (
            dir.join(format!("{tag}.txt")),
            dir.join(format!("{tag}.in")),
            dir.join(format!("{tag}.out")),
        );
        std::fs::write(&script, &self.script).unwrap();
        std::fs::write(&input, &self.input).unwrap();
        let status = Command::new(reference)
            .arg(&script)
            .arg(&input)
            .arg(&output)
            .status()
            .expect("run the reference driver");
        assert!(status.success(), "{}: reference failed", self.name);
        let theirs = std::fs::read(&output).unwrap();
        let _ = std::fs::remove_file(&script);
        let _ = std::fs::remove_file(&input);
        let _ = std::fs::remove_file(&output);
        let mut stats = Stats::default();
        assert_eq!(
            theirs.len(),
            self.output.len(),
            "{}: output length differs (C++ {} bytes, Rust {})",
            self.name,
            theirs.len(),
            self.output.len()
        );
        for &(offset, ty, count, line) in &self.fields {
            for k in 0..count {
                let at = offset + k * ty.size();
                let (a, b) = (
                    &theirs[at..at + ty.size()],
                    &self.output[at..at + ty.size()],
                );
                stats.fields += 1;
                if a == b {
                    continue;
                }
                stats.differing += 1;
                let what = match ty {
                    Ty::F32 => {
                        let (x, y) = (
                            f32::from_le_bytes(a.try_into().unwrap()),
                            f32::from_le_bytes(b.try_into().unwrap()),
                        );
                        stats.max_f32 = stats.max_f32.max((x as f64 - y as f64).abs());
                        format!("f32 C++ {x:e} Rust {y:e}")
                    }
                    Ty::F64 => {
                        let (x, y) = (
                            f64::from_le_bytes(a.try_into().unwrap()),
                            f64::from_le_bytes(b.try_into().unwrap()),
                        );
                        stats.max_f64 = stats.max_f64.max((x - y).abs());
                        format!("f64 C++ {x:e} Rust {y:e}")
                    }
                    Ty::I16 => {
                        let (x, y) = (
                            i16::from_le_bytes(a.try_into().unwrap()),
                            i16::from_le_bytes(b.try_into().unwrap()),
                        );
                        stats.max_i16 = stats.max_i16.max((x as i32 - y as i32).abs());
                        format!("i16 C++ {x} Rust {y}")
                    }
                    _ => format!("{ty:?} C++ {a:?} Rust {b:?}"),
                };
                if stats.first.is_none() {
                    let text = self.script.lines().nth(line - 1).unwrap_or("?");
                    stats.first = Some(format!(
                        "{}: script line {line} `{}` item {k}: {what}",
                        self.name,
                        &text[..text.len().min(80)]
                    ));
                }
            }
        }
        stats
    }
}

fn reference() -> PathBuf {
    PathBuf::from(std::env::var_os("LJ_DSP_REF").expect("LJ_DSP_REF is not set"))
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-dsp-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cases() -> usize {
    std::env::var("LJ_DSP_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo + 1) as u64) as i64
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len() as u64) as usize]
    }
}

/// Signal kinds. Each returns interleaved f32 for `frames` frames starting at `start`.
#[derive(Clone, Copy, Debug)]
enum Signal {
    Sine,
    Sweep,
    Noise,
    Impulses,
    Music,
    Loud,
    Special,
    Silence,
    Quiet,
}

const SIGNALS: [Signal; 9] = [
    Signal::Sine,
    Signal::Sweep,
    Signal::Noise,
    Signal::Impulses,
    Signal::Music,
    Signal::Loud,
    Signal::Special,
    Signal::Silence,
    Signal::Quiet,
];

fn signal(
    kind: Signal,
    rng: &mut Rng,
    rate: u32,
    ch: usize,
    start: usize,
    frames: usize,
) -> Vec<f32> {
    let fs = rate as f64;
    let mut out = vec![0.0f32; frames * ch];
    let tau = std::f64::consts::TAU;
    for i in 0..frames {
        let t = (start + i) as f64 / fs;
        for c in 0..ch {
            let v = match kind {
                Signal::Sine => 0.5 * (tau * (220.0 * (c + 1) as f64) * t).sin(),
                Signal::Sweep => {
                    // Exponential sweep 20 Hz .. 0.45 fs over 4 s, repeating.
                    let tt = t % 4.0;
                    let (f0, f1) = (20.0, 0.45 * fs);
                    let k = (f1 / f0).ln() / 4.0;
                    0.7 * (tau * f0 * ((k * tt).exp() - 1.0) / k + c as f64).sin()
                }
                Signal::Noise => (rng.unit() * 2.0 - 1.0) * 0.6,
                Signal::Impulses => {
                    if (start + i) % 997 == c * 13 {
                        if (start + i).is_multiple_of(2) {
                            1.0
                        } else {
                            -0.8
                        }
                    } else {
                        0.0
                    }
                }
                Signal::Music => {
                    let beat = (t * 2.0) % 1.0;
                    let env = (-beat * 6.0).exp();
                    let tone = (tau * 55.0 * t).sin() * 0.5
                        + (tau * 110.0 * t).sin() * 0.25
                        + (tau * 440.0 * 1.5f64.powf(((t * 0.5) as i64 % 4) as f64) * t).sin()
                            * 0.15;
                    let hat = if beat < 0.05 {
                        (rng.unit() - 0.5) * 0.6
                    } else {
                        0.0
                    };
                    (tone * env + hat) * if c % 2 == 0 { 1.0 } else { 0.8 }
                }
                Signal::Loud => 2.5 * (tau * 60.0 * t).sin() + (rng.unit() - 0.5),
                Signal::Special => match rng.below(12) {
                    0 => f64::NAN,
                    1 => f64::INFINITY,
                    2 => f64::NEG_INFINITY,
                    3 => f32::from_bits(1 + rng.below(0x7f_ffff) as u32) as f64,
                    4 => -(f32::from_bits(1 + rng.below(0x7f_ffff) as u32) as f64),
                    5 => -0.0,
                    6 => 1e30,
                    7 => f32::MIN_POSITIVE as f64,
                    _ => (rng.unit() - 0.5) * 1e-3,
                },
                Signal::Silence => 0.0,
                Signal::Quiet => (rng.unit() - 0.5) * 1e-36,
            };
            out[i * ch + c] = v as f32;
        }
    }
    out
}

fn random_settings(rng: &mut Rng) -> EqSettings {
    let mut levels = [0i32; 10];
    let style = rng.below(5);
    for l in levels.iter_mut() {
        *l = match style {
            0 => 0,
            1 => rng.pick(&[-1500, -600, 0, 300, 1500]),
            2 => rng.range(-1500, 1500) as i32,
            3 => rng.range(-2500, 2500) as i32, // out of range: clamped
            _ => (rng.range(-30, 30) * 50) as i32,
        };
    }
    let preset = rng.below(7);
    if preset < 5 {
        levels = [
            [0; 10],
            [700, 600, 450, 250, 0, 0, 0, 0, 0, 0],
            [0, 0, 0, 0, 0, 100, 250, 450, 600, 700],
            [-200, -150, 0, 200, 400, 500, 400, 200, 0, -100],
            [500, 350, 100, 0, -150, 100, 300, 450, 500, 350],
        ][preset as usize];
    }
    EqSettings {
        enabled: rng.below(4) != 0,
        levels,
        bass: rng.pick(&[0, 0, 250, 500, 1000, 1200, -5]),
        preamp: rng.pick(&[
            0, 0, 0, -50, -300, -600, -1200, -1800, -2400, -3000, 600, -4000,
        ]),
    }
}

fn random_eq_session(seed: u64) -> Session {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let rate = rng.pick(&[
        8000u32, 11025, 16000, 22050, 32000, 44100, 44100, 48000, 48000, 88200, 96000, 176400,
        192000, 384000, 768000, 1000,
    ]);
    let ch = rng.pick(&[1usize, 1, 2, 2, 2, 3, 4, 6, 8, 32]);
    let mut s = Session::new(&format!("eq seed {seed} {rate} Hz x{ch}"));
    s.eq_create(rate, ch);
    let settings = random_settings(&mut rng);
    s.eq_settings(&settings);
    s.eq_simple("eq_reset");
    let mut position = 0usize;
    let mut kind = rng.pick(&SIGNALS);
    let steps = 20 + rng.below(40);
    let max_block = rng.pick(&[64u64, 512, 4096, rate as u64 / 4]).max(1);
    for _ in 0..steps {
        let action = rng.below(100);
        match action {
            0..=9 => {
                let st = random_settings(&mut rng);
                s.eq_settings(&st);
            }
            10..=12 => s.eq_simple("eq_settle"),
            13..=14 => s.eq_simple("eq_snap"),
            15..=16 => s.eq_simple("eq_reset"),
            17..=18 => s.eq_simple("eq_fade_in"),
            19 => {
                let u = rng.unit();
                let level = rng.pick(&[0.0, 0.25, 0.5, 1.0, 1.5, u]);
                s.eq_start_level(level);
            }
            20..=24 => {
                let f = rng.pick(&[0, 1, 100, 4800, 96000]);
                s.eq_query(f);
            }
            25..=27 => s.eq_peak(),
            28..=30 => kind = rng.pick(&SIGNALS),
            31..=36 => {
                let cap = rng.range(0, rate as i64 / 100 + 3) as usize;
                let f = rng.below(2) == 0;
                s.eq_drain(cap, f);
            }
            _ => {
                let frames = 1 + rng.below(max_block) as usize;
                let data = signal(kind, &mut rng, rate, ch, position, frames);
                position += frames;
                match rng.below(4) {
                    0 => s.eq_f32(&data, false),
                    1 => s.eq_f32(&data, true),
                    r => {
                        let pcm: Vec<i16> = data
                            .iter()
                            .map(|x| {
                                let v = if x.is_finite() {
                                    *x as f64 * 32767.0
                                } else {
                                    0.0
                                };
                                v.clamp(-32768.0, 32767.0) as i16
                            })
                            .collect();
                        s.eq_s16(&pcm, r == 3);
                    }
                }
            }
        }
    }
    s.eq_query(1000);
    s.eq_peak();
    s
}

fn report(what: &str, sessions: usize, stats: &Stats) {
    println!(
        "{what}: {sessions} sessions, {} fields compared, {} differ; max |diff| f32 {:e}, f64 {:e}, i16 {}",
        stats.fields, stats.differing, stats.max_f32, stats.max_f64, stats.max_i16
    );
    if let Some(first) = &stats.first {
        println!("  first difference: {first}");
    }
}

#[test]
#[ignore = "needs LJ_DSP_REF, the C++ built by tests/ref/build.sh"]
fn equalizer_matches_cpp() {
    let reference = reference();
    let dir = scratch("eq");
    let n = 300 * cases();
    let mut total = Stats::default();
    let only: Option<u64> = std::env::var("LJ_DSP_SEED")
        .ok()
        .and_then(|v| v.parse().ok());
    for seed in 0..n as u64 {
        if only.is_some_and(|o| o != seed) {
            continue;
        }
        let session = random_eq_session(seed);
        if only.is_some() {
            print!("{}", session.script);
        }
        total.add(session.compare(&reference, &dir));
    }
    let _ = std::fs::remove_dir_all(&dir);
    report("equalizer (random sessions)", n, &total);
    assert_eq!(total.differing, 0, "{:?}", total.first);
}

/// The C++ test's scenarios, run through both: a check that the hand-written cases hit the same
/// values too.
#[test]
#[ignore = "needs LJ_DSP_REF, the C++ built by tests/ref/build.sh"]
fn equalizer_scenarios_match_cpp() {
    let reference = reference();
    let dir = scratch("eqs");
    let mut total = Stats::default();
    let mut count = 0;
    let mut levels = [1200i32; 10];
    // Boosted tone, loud low sine, split stream with drains (the C++ test's EOS cases).
    for ch in [1usize, 2, 6] {
        for pre in [-600, -1800] {
            let mut s = Session::new(&format!("scenario eos {ch} {pre}"));
            s.eq_create(48000, ch);
            s.eq_settings(&EqSettings {
                enabled: true,
                levels,
                bass: 1000,
                preamp: pre,
            });
            s.eq_simple("eq_reset");
            let pcm: Vec<i16> = (0..9000 * ch)
                .map(|k| {
                    let (i, c) = (k / ch, k % ch);
                    (12000.0
                        * (std::f64::consts::TAU * (60.0 + 40.0 * c as f64) * i as f64 / 48000.0)
                            .sin()) as i16
                })
                .collect();
            s.eq_s16(&pcm[..4321 * ch], pre == -1800);
            s.eq_drain(7, pre == -1800);
            s.eq_drain(9000, pre == -1800);
            s.eq_s16(&pcm[4321 * ch..], pre == -1800);
            s.eq_drain(9000, pre == -1800);
            s.eq_query(0);
            total.add(s.compare(&reference, &dir));
            count += 1;
        }
    }
    // Level changes across an ended stream.
    for rising in [true, false] {
        for cut in [1100usize, 1240, 1241, 1700, 31000] {
            let mut s = Session::new(&format!("scenario level seam {rising} {cut}"));
            s.eq_create(48000, 2);
            let (from, to) = if rising { (-1800, 0) } else { (0, -1800) };
            s.eq_settings(&EqSettings {
                preamp: from,
                ..Default::default()
            });
            s.eq_simple("eq_reset");
            let steady = vec![16384i16; 60000 * 2];
            s.eq_s16(&steady[..2000], true);
            s.eq_settings(&EqSettings {
                preamp: to,
                ..Default::default()
            });
            s.eq_s16(&steady[2000..cut * 2], true);
            s.eq_drain(60000, true);
            s.eq_s16(&steady[cut * 2..], true);
            s.eq_drain(60000, true);
            total.add(s.compare(&reference, &dir));
            count += 1;
        }
    }
    // Responses for the UI: 121 log-spaced points, many settings and rates.
    let mut rng = Rng(77);
    let mut s = Session::new("scenario responses");
    for rate in [8000, 16000, 22050, 44100, 48000, 96000, 192000, 768000] {
        for _ in 0..40 {
            let st = random_settings(&mut rng);
            let top = 20000f64.min(0.49 * rate as f64);
            let freqs: Vec<f32> = (0..121)
                .map(|i| (20.0 * (top / 20.0).powf(i as f64 / 120.0)) as f32)
                .collect();
            s.eq_response(rate, &st, &freqs);
        }
    }
    s.eq_response(-1, &EqSettings::default(), &[100.0]);
    total.add(s.compare(&reference, &dir));
    count += 1;
    // The C++ test's last block: alternating curve under concurrent-style rapid publication,
    // here serialized between blocks.
    let mut s = Session::new("scenario rapid publication");
    s.eq_create(48000, 2);
    s.eq_simple("eq_reset");
    for i in 0..400i32 {
        for (j, l) in levels.iter_mut().enumerate() {
            *l = if (i as usize + j) % 2 == 1 {
                1200
            } else {
                -1200
            };
        }
        s.eq_settings(&EqSettings {
            enabled: i % 3 != 0,
            levels,
            bass: i % 1001,
            preamp: (i % 73) * 50 - 3000,
        });
        if i % 7 == 0 {
            s.eq_simple("eq_settle");
        }
        if i % 11 == 0 {
            s.eq_simple("eq_snap");
        }
        let block: Vec<f32> = (0..512)
            .map(|j| if j % 2 == 1 { 0.2 } else { -0.2 })
            .collect();
        s.eq_f32(&block, false);
    }
    total.add(s.compare(&reference, &dir));
    count += 1;
    let _ = std::fs::remove_dir_all(&dir);
    report("equalizer (scenarios)", count, &total);
    assert_eq!(total.differing, 0, "{:?}", total.first);
}

fn random_loudness_session(seed: u64) -> Session {
    let mut rng = Rng(seed.wrapping_mul(0xd1b5_4a32_d192_ed03) | 1);
    let rate = rng.pick(&[
        8000u32, 11025, 16000, 22050, 32000, 44100, 48000, 88200, 96000, 176400, 192000, 7999,
        192001,
    ]);
    let ch = rng.pick(&[1usize, 2, 2, 3]);
    let mut s = Session::new(&format!("loudness seed {seed} {rate} Hz x{ch}"));
    s.ld_create(rate, ch);
    if s.meter.is_none() {
        return s;
    }
    let seconds = rng.pick(&[0.3, 0.4, 1.0, 3.0, 7.5]);
    let total = (rate as f64 * seconds) as usize;
    let mut position = 0usize;
    let mut kind = rng.pick(&[
        Signal::Sine,
        Signal::Sweep,
        Signal::Noise,
        Signal::Music,
        Signal::Quiet,
    ]);
    let mut gain = 1.0f32;
    while position < total {
        if rng.below(8) == 0 {
            kind = rng.pick(&[
                Signal::Sine,
                Signal::Sweep,
                Signal::Noise,
                Signal::Music,
                Signal::Impulses,
                Signal::Silence,
                Signal::Quiet,
            ]);
            gain = rng.pick(&[1.0, 0.1, 0.01, 0.001, 1.4]);
        }
        let frames = (1 + rng.below(4096) as usize).min(total - position);
        let mut data = signal(kind, &mut rng, rate, ch, position, frames);
        for x in data.iter_mut() {
            *x *= gain;
        }
        if rng.below(400) == 0 {
            data[0] = rng.pick(&[f32::NAN, 33.0, -40.0]);
        }
        position += frames;
        s.ld_add(&data);
    }
    if rng.below(30) == 0 {
        let big = signal(Signal::Noise, &mut rng, rate, ch, 0, 4097);
        s.ld_add(&big);
    }
    s.ld_finish();
    s.ld_finish();
    s
}

#[test]
#[ignore = "needs LJ_DSP_REF, the C++ built by tests/ref/build.sh"]
fn loudness_matches_cpp() {
    let reference = reference();
    let dir = scratch("ld");
    let n = 150 * cases();
    let mut total = Stats::default();
    for seed in 0..n as u64 {
        total.add(random_loudness_session(seed).compare(&reference, &dir));
    }
    // The library directly: more channels, peaks per channel, 192 kHz without the interpolator.
    let mut rng = Rng(4242);
    let mut m = 0;
    for rate in [8000u32, 44100, 48000, 96000, 192000, 384000] {
        for ch in [1usize, 2, 4, 5, 6, 8] {
            let mut s = Session::new(&format!("ebur128 {rate} x{ch}"));
            s.eb_create(rate, ch, ch == 1 && rate == 48000);
            let mut position = 0;
            for _ in 0..12 {
                let frames = 1 + rng.below(rate as u64 / 3) as usize;
                let kind = rng.pick(&[
                    Signal::Sine,
                    Signal::Sweep,
                    Signal::Noise,
                    Signal::Music,
                    Signal::Impulses,
                ]);
                let data = signal(kind, &mut rng, rate, ch, position, frames);
                position += frames;
                s.eb_add(&data);
                if rng.below(3) == 0 {
                    s.eb_report();
                }
            }
            s.eb_report();
            total.add(s.compare(&reference, &dir));
            m += 1;
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    report("loudness (random sessions + ebur128 direct)", n + m, &total);
    assert_eq!(total.differing, 0, "{:?}", total.first);
}

/// ffmpeg-generated material through both meters, and ffmpeg's own `ebur128` filter as an
/// independent check of the integrated loudness (not the reference: it differs by design).
#[test]
#[ignore = "needs LJ_DSP_REF, the C++ built by tests/ref/build.sh"]
fn ffmpeg_material() {
    let reference = reference();
    if Command::new("ffmpeg").arg("-version").output().is_err() {
        println!("note: ffmpeg not found; skipping");
        return;
    }
    let dir = scratch("ff");
    let sources: &[(&str, u32, usize)] = &[
        (
            "sine=frequency=1000:sample_rate=48000:duration=20,volume=-20.0dB",
            48000,
            2,
        ),
        (
            "sine=frequency=1000:sample_rate=44100:duration=20,volume=-23.0dB",
            44100,
            2,
        ),
        (
            "anoisesrc=color=pink:sample_rate=48000:duration=30:amplitude=0.3:seed=7",
            48000,
            2,
        ),
        (
            "anoisesrc=color=white:sample_rate=44100:duration=15:amplitude=0.2:seed=3",
            44100,
            2,
        ),
        (
            "anoisesrc=color=brown:sample_rate=96000:duration=12:amplitude=0.5:seed=9",
            96000,
            2,
        ),
        (
            "aevalsrc=0.5*sin(2*PI*(20+t*1000)*t):s=48000:d=20",
            48000,
            2,
        ),
        (
            "aevalsrc=0.3*sin(2*PI*440*t)*(gt(mod(t\\,4)\\,2)+0.03):s=44100:d=24",
            44100,
            2,
        ),
        (
            "aevalsrc=0.8*sin(2*PI*3000*t)*sin(2*PI*0.5*t):s=32000:d=16",
            32000,
            2,
        ),
        (
            "sine=frequency=997:sample_rate=192000:duration=8,volume=-18dB",
            192000,
            2,
        ),
        (
            "sine=frequency=1000:sample_rate=48000:duration=20,volume=-20.0dB",
            48000,
            1,
        ),
        (
            "anoisesrc=color=pink:sample_rate=22050:duration=20:amplitude=0.25:seed=5",
            22050,
            1,
        ),
    ];
    let mut total = Stats::default();
    for (i, &(src, rate, ch)) in sources.iter().enumerate() {
        let raw = dir.join(format!("{i}.f32"));
        let ok = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", src, "-ac"])
            .arg(ch.to_string())
            .args(["-f", "f32le", "-c:a", "pcm_f32le"])
            .arg(&raw)
            .status()
            .unwrap()
            .success();
        assert!(ok, "ffmpeg failed for {src}");
        let bytes = std::fs::read(&raw).unwrap();
        let data: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let mut s = Session::new(&format!("ffmpeg {i}"));
        s.ld_create(rate, ch);
        for chunk in data.chunks(4096 * ch) {
            s.ld_add(chunk);
        }
        let ours = s.ld_finish();
        total.add(s.compare(&reference, &dir));
        // ffmpeg's ebur128 (summary has 0.1 LU resolution; it counts mono once, not as dual mono).
        let out = Command::new("ffmpeg")
            .args(["-v", "info", "-nostats", "-f", "f32le", "-ar"])
            .arg(rate.to_string())
            .args(["-ac"])
            .arg(ch.to_string())
            .arg("-i")
            .arg(&raw)
            .args(["-af", "ebur128=peak=true", "-f", "null", "-"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stderr);
        let summary = log.rsplit("Summary:").next().unwrap_or("");
        let grab = |key: &str| -> Option<f64> {
            let at = summary.find(key)? + key.len();
            summary[at..].split_whitespace().next()?.parse().ok()
        };
        let (fi, fp) = (grab("I:"), grab("Peak:"));
        let ours = ours.expect("a measurable source");
        println!(
            "ffmpeg cross-check {src} ({ch} ch): ours I {:.3} LUFS TP {:.3} dBTP | ffmpeg I {:?} TP {:?} | dI {:+.3}{}",
            ours.lufs,
            ours.true_peak_dbtp,
            fi,
            fp,
            fi.map_or(f64::NAN, |f| ours.lufs - f),
            if ch == 1 { " (mono: ours is dual mono, +3.01 expected)" } else { "" }
        );
        let _ = std::fs::remove_file(&raw);
    }
    let _ = std::fs::remove_dir_all(&dir);
    report("loudness (ffmpeg material)", sources.len(), &total);
    assert_eq!(total.differing, 0, "{:?}", total.first);
}
