// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The official Opus test vectors (RFC 6716 / RFC 8251 `.bit` files). Ignored unless
//! asked for (`-- --ignored`): `LJ_OPUS_VECTORS` names their directory, or several separated by
//! `:`.
//!
//! Every packet is decoded at 48/24/16/12/8 kHz into mono and stereo, and the decoder's final
//! range (`OPUS_GET_FINAL_RANGE`) must equal the encoder's value stored in the `.bit` file
//! wherever `opus_demo` checks it: any desync of the range decoder, SILK or CELT shows up
//! here. The audio itself is checked against the vectors' `.dec` files by `opus_compare` in
//! `run-conformance.sh`, and bit for bit against the reference decoder there too.

use std::fs;
use std::path::PathBuf;

use lj_codec_opus::decoder::OpusDecoder;

fn dirs() -> Vec<PathBuf> {
    std::env::var("LJ_OPUS_VECTORS")
        .expect("LJ_OPUS_VECTORS is not set")
        .split(':')
        .map(PathBuf::from)
        .collect()
}

/// (payload, encoder final range) per packet.
fn packets(data: &[u8]) -> Vec<(Vec<u8>, u32)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 8 <= data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let rng = u32::from_be_bytes(data[pos + 4..pos + 8].try_into().unwrap());
        pos += 8;
        if len > 1500 || pos + len > data.len() {
            break;
        }
        out.push((data[pos..pos + len].to_vec(), rng));
        pos += len;
    }
    out
}

#[test]
#[ignore = "needs LJ_OPUS_VECTORS, the official Opus test vectors (README.md)"]
fn final_range_matches_encoder_on_every_packet() {
    let mut files = 0;
    let mut checked = 0u64;
    for dir in dirs() {
        let mut bits: Vec<PathBuf> = fs::read_dir(&dir)
            .expect("vector dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "bit"))
            .collect();
        bits.sort();
        for p in bits {
            let pk = packets(&fs::read(&p).unwrap());
            files += 1;
            for rate in [48000, 24000, 16000, 12000, 8000] {
                for ch in [1usize, 2] {
                    let mut dec = OpusDecoder::new(rate, ch).unwrap();
                    let mut pcm = vec![0f32; 48000 * 2 * ch];
                    for (i, (data, enc)) in pk.iter().enumerate() {
                        let n = dec.decode_float(
                            if data.is_empty() { None } else { Some(data) },
                            &mut pcm,
                            if data.is_empty() {
                                dec.last_packet_duration()
                            } else {
                                96000
                            },
                            false,
                        );
                        assert!(n > 0, "{}: packet {i}: error {n}", p.display());
                        assert!(pcm[..n as usize * ch].iter().all(|v| v.is_finite()));
                        let lost_prev = i == 0 || pk[i - 1].0.is_empty();
                        if *enc != 0 && !data.is_empty() && !lost_prev {
                            assert_eq!(
                                dec.final_range(),
                                *enc,
                                "{} at {rate} Hz, {ch} ch: range mismatch in packet {i}",
                                p.display()
                            );
                            checked += 1;
                        }
                    }
                }
            }
        }
    }
    eprintln!("{files} vector files, {checked} final ranges equal to the encoder's");
}
