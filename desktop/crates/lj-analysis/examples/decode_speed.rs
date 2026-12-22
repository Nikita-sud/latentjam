// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How long the decoders take for whole files, opening included, on one thread. Std only.
//!
//! ```text
//! decode_speed <folder> [runs]   per file a line `name frames median-ms` (one unmeasured run first)
//! ```
//!
//! `desktop/tools/decoder-bench/reference.c` prints the same for libavcodec.

use std::path::Path;
use std::time::Instant;

use lj_analysis::audio::decode;

fn decode_all(file: &Path) -> Option<usize> {
    let (mut decoder, _) = decode::open(file).ok()??;
    let mut block = Vec::new();
    let mut frames = 0;
    loop {
        match decoder.read(&mut block) {
            Ok(0) => return Some(frames),
            Ok(n) => frames += n,
            Err(_) => return None,
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let folder = args.next().expect("a folder of songs");
    let runs: usize = args.next().map_or(3, |n| n.parse().expect("a number"));
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .expect("the folder")
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    for file in files {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let Some(frames) = decode_all(&file) else {
            println!("{name} - -");
            continue;
        };
        let mut ms: Vec<f64> = (0..runs.max(1))
            .map(|_| {
                let started = Instant::now();
                decode_all(&file);
                started.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        ms.sort_by(f64::total_cmp);
        println!("{name} {frames} {:.3}", ms[ms.len() / 2]);
    }
}
