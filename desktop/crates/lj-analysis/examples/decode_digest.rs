// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Digests of what the decoders give, to compare two builds of the code bit for bit. Std only.
//!
//! ```text
//! decode_digest windows <folder>   per file and window (the track's windows and the head): the
//!                                  model input as `decode_window` gives it (each window opened
//!                                  anew): its valid samples and a hash of every f32's bits
//! decode_digest track <folder>     the same windows as the analysis takes them for one track
//!                                  (`AudioSession::embed`'s window source)
//! decode_digest raw <folder>       per file: the decoder's whole output (every block's frame
//!                                  count and every sample's bits, as playback reads it), the
//!                                  first 11 s after a seek to each window start on a fresh
//!                                  decoder, and a series of seeks (forward and back) on one
//! ```
//!
//! Lines are `file key value`; two builds agree when their outputs are equal (`cmp`).

use std::path::{Path, PathBuf};

use lj_analysis::audio::decode::{self, decode_window, probe_duration_ms};
use lj_analysis::audio::{window_starts_ms, DecodedWindow, WindowError, SAMPLE_RATE};
use lj_analysis::audio::{WINDOW_MS, WINDOW_SAMPLES};

struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    fn u64(&mut self, v: u64) {
        for b in v.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn f32s(&mut self, v: &[f32]) {
        for x in v {
            self.0 = (self.0 ^ u64::from(x.to_bits())).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .expect("the folder")
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.is_file()
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .collect();
    files.sort();
    files
}

fn name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

fn window_line(r: &Result<DecodedWindow, WindowError>) -> String {
    match r {
        Ok(w) => {
            let mut h = Fnv::new();
            h.f32s(&w.waveform);
            format!("{} {} {:016x}", w.waveform.len(), w.valid_samples, h.0)
        }
        Err(e) => format!("ERR {e:?}"),
    }
}

/// The starts the analysis may ask for: the track's windows, then the head.
fn starts(path: &Path) -> (Option<i64>, Vec<i64>) {
    let d = probe_duration_ms(path).ok().flatten().map(|d| d as i64);
    let mut s = window_starts_ms(d);
    if d.is_some_and(|d| d > WINDOW_MS) {
        s.push(0);
    }
    (d, s)
}

fn windows(folder: &Path) {
    for f in files_in(folder) {
        let (d, starts) = starts(&f);
        println!("{} duration {d:?}", name(&f));
        for s in starts {
            let r = decode_window(&f, s, SAMPLE_RATE, WINDOW_SAMPLES);
            println!("{} w{s} {}", name(&f), window_line(&r));
        }
    }
}

fn track(folder: &Path) {
    for f in files_in(folder) {
        let (d, starts) = starts(&f);
        println!("{} duration {d:?}", name(&f));
        let mut source = track_source(&f);
        for s in starts {
            let r = source(s);
            println!("{} w{s} {}", name(&f), window_line(&r));
        }
    }
}

/// The window source `AudioSession::embed` uses.
fn track_source(f: &Path) -> impl FnMut(i64) -> Result<DecodedWindow, WindowError> + '_ {
    let mut windows = lj_analysis::audio::TrackWindows::new(f, SAMPLE_RATE, WINDOW_SAMPLES);
    move |s| windows.window(s)
}

/// Reads up to `frames` frames (all when `None`) into the hash; the frames read and the end.
fn read_into(d: &mut dyn lj_core::Decoder, frames: Option<usize>, h: &mut Fnv) -> (usize, String) {
    let mut block = Vec::new();
    let mut got = 0usize;
    loop {
        if frames.is_some_and(|n| got >= n) {
            return (got, "more".into());
        }
        match d.read(&mut block) {
            Ok(0) => return (got, "end".into()),
            Ok(n) => {
                h.u64(n as u64);
                h.f32s(&block);
                got += n;
            }
            Err(e) => return (got, format!("err:{e}")),
        }
    }
}

type Opener = fn(&Path) -> lj_core::Result<Box<dyn lj_core::Decoder>>;
type NotOurs = fn(&lj_core::Error) -> bool;

/// Which decoder of the chain takes the file, each tried alone in order.
fn winner(f: &Path) -> String {
    let chain: [(&str, Opener, NotOurs); 7] = [
        ("codecs", lj_codecs::open, lj_codecs::is_not_our_format),
        (
            "alac",
            lj_codec_alac::open,
            lj_codec_alac::is_not_our_format,
        ),
        (
            "vorbis",
            lj_codec_vorbis::open,
            lj_codec_vorbis::is_not_our_format,
        ),
        (
            "opus",
            lj_codec_opus::open,
            lj_codec_opus::is_not_our_format,
        ),
        ("mkv", lj_codec_mkv::open, lj_codec_mkv::is_not_our_format),
        ("aac", lj_codec_aac::open, lj_codec_aac::is_not_our_format),
        ("mp3", lj_codec_mp3::open, lj_codec_mp3::is_not_our_format),
    ];
    let mut tried = String::new();
    for (label, open, not_ours) in chain {
        match open(f) {
            Ok(_) => return format!("{tried}{label}"),
            Err(e) if not_ours(&e) => tried.push_str(&format!("-{label} ")),
            Err(e) => return format!("{tried}{label}:err:{e}"),
        }
    }
    format!("{tried}none")
}

fn raw(folder: &Path) {
    for f in files_in(folder) {
        let n = name(&f);
        println!("{n} winner {}", winner(&f));
        let opened = decode::open(&f);
        let (mut d, kind) = match opened {
            Ok(Some(x)) => x,
            Ok(None) => {
                println!("{n} open none");
                continue;
            }
            Err(e) => {
                println!("{n} open err {e}");
                continue;
            }
        };
        let fmt = d.format();
        println!(
            "{n} open {kind:?} {} {} {:?}",
            fmt.sample_rate,
            fmt.channels,
            d.duration_ms()
        );
        let mut h = Fnv::new();
        let (got, end) = read_into(d.as_mut(), None, &mut h);
        println!("{n} full {got} {end} {:016x}", h.0);
        let (_, starts) = starts(&f);
        let eleven = fmt.sample_rate as usize * 11;
        for &s in &starts {
            let Ok(Some((mut d, _))) = decode::open(&f) else {
                continue;
            };
            let landed = d.seek(s as u64);
            let mut h = Fnv::new();
            let (got, end) = read_into(d.as_mut(), Some(eleven), &mut h);
            println!("{n} seek{s} {landed:?} {got} {end} {:016x}", h.0);
        }
        // One decoder, seeks forward and back.
        let Ok(Some((mut d, _))) = decode::open(&f) else {
            continue;
        };
        let dur = d.duration_ms().unwrap_or(60_000);
        let series = [
            dur / 3,
            dur / 7,
            dur * 2 / 3,
            0,
            dur / 2,
            dur.saturating_sub(500),
        ];
        let mut h = Fnv::new();
        for s in series {
            let landed = d.seek(s);
            let (got, end) = read_into(d.as_mut(), Some(fmt.sample_rate as usize), &mut h);
            h.u64(got as u64);
            println!("{n} series{s} {landed:?} {got} {end} {:016x}", h.0);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let folder = args.get(2).map(PathBuf::from);
    match (args.get(1).map(String::as_str), folder) {
        (Some("windows"), Some(f)) => windows(&f),
        (Some("track"), Some(f)) => track(&f),
        (Some("raw"), Some(f)) => raw(&f),
        _ => {
            eprintln!("usage: decode_digest windows|track|raw <folder>");
            std::process::exit(2);
        }
    }
}
