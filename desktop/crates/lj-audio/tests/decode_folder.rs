// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Decodes and tag-reads every file in $LJ_TEST_MUSIC without any sound device, printing what it
// finds. Ignored by default because it needs real files:
//   LJ_TEST_MUSIC=~/Music cargo test -p lj-audio --test decode_folder -- --ignored --nocapture

use lj_audio::{AppDecoders, OwnTagReader};
use lj_core::DecoderFactory;
use lj_core::TagReader;

#[test]
#[ignore]
fn decode_every_file() {
    let Some(dir) = std::env::var_os("LJ_TEST_MUSIC") else {
        return;
    };
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    paths.sort();
    for p in paths {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        let tags = OwnTagReader.read(&p);
        let tag_line = match &tags {
            Ok(t) => format!("{:?} / {:?} / {} ms", t.title, t.artists, t.duration_ms),
            Err(e) => format!("tags failed: {e}"),
        };
        match AppDecoders.open(&p) {
            Ok(mut d) => {
                let fmt = d.format();
                let mut buf = Vec::new();
                let (mut frames, mut crossings, mut prev) = (0u64, 0u64, 0.0f32);
                while let Ok(n) = d.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    for f in buf.chunks_exact(usize::from(fmt.channels)) {
                        if prev < 0.0 && f[0] >= 0.0 {
                            crossings += 1;
                        }
                        prev = f[0];
                    }
                    frames += n as u64;
                }
                let secs = frames as f64 / f64::from(fmt.sample_rate);
                println!(
                    "{name}: {} Hz {} ch, {secs:.2} s, ~{:.0} Hz | {tag_line}",
                    fmt.sample_rate,
                    fmt.channels,
                    crossings as f64 / secs
                );
            }
            Err(e) => println!("{name}: cannot play: {e} | {tag_line}"),
        }
    }
}
