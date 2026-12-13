// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Command-line companion of the tests:
//!   aac_tool packets IN OUT.ljap    the access units of IN (MP4 or ADTS) as a packet file for
//!                                   the C++ reference program (tests/ref/lj_aac_ref.cpp)
//!   aac_tool raw IN OUT.f32         every access unit decoded by the Rust frame decoder, as the
//!                                   reference program writes them (no trimming, nothing dropped)
//!   aac_tool play IN OUT.f32        the decoder's output as a player gets it (gapless, trial)
//!   aac_tool info IN                format, trims and lengths

use std::fs;
use std::io::Write;
use std::path::Path;

use lj_codec_aac::{open_reader, FrameDecoder, MAX_OUTPUT};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: aac_tool packets|raw|play|info IN [OUT]");
        std::process::exit(2);
    }
    let mut r = open_reader(Path::new(&args[2])).unwrap_or_else(|e| {
        eprintln!("{}: {e}", args[2]);
        std::process::exit(3)
    });
    let asc = r.audio_specific_config().to_vec();
    match args[1].as_str() {
        "packets" => {
            let mut out = Vec::new();
            out.extend_from_slice(b"LJAP");
            out.extend_from_slice(&(asc.len() as u32).to_le_bytes());
            out.extend_from_slice(&asc);
            let mut p = Vec::new();
            for i in 0..r.packet_count() {
                r.packet_payload(i, &mut p).expect("packet");
                out.extend_from_slice(&(p.len() as u32).to_le_bytes());
                out.extend_from_slice(&p);
            }
            fs::write(&args[3], out).expect("write");
        }
        "raw" => {
            let mut d = FrameDecoder::new();
            assert!(d.configure(&asc));
            let mut pcm = vec![0.0f32; MAX_OUTPUT];
            let mut f = fs::File::create(&args[3]).expect("create");
            let mut p = Vec::new();
            let mut errors = 0;
            for i in 0..r.packet_count() {
                r.packet_payload(i, &mut p).expect("packet");
                if d.decode(&p, &mut pcm).is_err() {
                    errors += 1;
                }
                let n = d.frame_samples() * d.channels();
                let bytes: Vec<u8> = pcm[..n].iter().flat_map(|v| v.to_le_bytes()).collect();
                f.write_all(&bytes).expect("write");
            }
            println!(
                "{} {} {} {}",
                d.sample_rate(),
                d.channels(),
                r.packet_count(),
                errors
            );
        }
        "play" => {
            let mut f = fs::File::create(&args[3]).expect("create");
            let mut buf = Vec::new();
            let mut frames = 0u64;
            while let Some(b) = r.read_block(&mut buf).expect("decode") {
                frames += b.frames as u64;
                let bytes: Vec<u8> = buf.iter().flat_map(|v| v.to_le_bytes()).collect();
                f.write_all(&bytes).expect("write");
            }
            println!("{} {} {}", r.sample_rate(), r.channels(), frames);
        }
        _ => {
            println!(
                "container={:?} asc={} rate={} channels={} frame={} sbr={} lead={} packets={} start_trim={} total={} trims={:?}",
                r.container(),
                asc.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                r.sample_rate(),
                r.channels(),
                r.frame_samples(),
                r.sbr(),
                r.lead_packet(),
                r.packet_count(),
                r.start_trim(),
                r.total_frames(),
                r.gapless_trims()
            );
        }
    }
}
