// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The OpusHead's output gain is applied once, as RFC 7845 section 5.1 says: every decoded sample
//! is scaled by `10^(output_gain / (20 * 256))`. The Ogg reader and the Matroska codec both set
//! their decoder up through [`decoder_for_head`], so this is the gain both play (and the loudness
//! scan measures). The packets are synthetic: a CELT-only full-band TOC followed by seeded
//! pseudo-random bytes, which decode to noise.

use lj_codec_opus::{decoder_for_head, parse_head};

fn head(output_gain: i16) -> Vec<u8> {
    let mut h = b"OpusHead".to_vec();
    h.push(1); // version
    h.push(1); // channels
    h.extend_from_slice(&0u16.to_le_bytes()); // pre-skip
    h.extend_from_slice(&48_000u32.to_le_bytes());
    h.extend_from_slice(&output_gain.to_le_bytes());
    h.push(0); // mapping family
    h
}

fn packets() -> Vec<Vec<u8>> {
    let mut state = 0x2545_F491_u32;
    (0..6)
        .map(|_| {
            // Config 31 (CELT, full band, 20 ms), mono, one frame.
            let mut p = vec![31 << 3];
            for _ in 0..120 {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                p.push(state as u8);
            }
            p
        })
        .collect()
}

fn decode_all(output_gain: i16) -> Vec<f32> {
    let head = parse_head(&head(output_gain)).expect("head");
    assert_eq!(output_gain, head.output_gain);
    let mut decoder = decoder_for_head(&head).expect("decoder");
    let mut out = Vec::new();
    let mut pcm = vec![0f32; 5760];
    for p in packets() {
        let n = decoder.decode_float(Some(&p), &mut pcm, 5760, false, false);
        assert_eq!(960, n, "a 20 ms packet");
        out.extend_from_slice(&pcm[..n as usize]);
    }
    out
}

#[test]
fn the_header_gain_scales_every_sample_as_rfc_7845_says() {
    let plain = decode_all(0);
    let energy: f64 = plain.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    assert!(energy > 1e-3, "the synthetic packets must decode to sound");
    for gain in [-1536i16, -896, -1, 1, 256, 3 * 256] {
        let scale = 10f64.powf(f64::from(gain) / (20.0 * 256.0));
        let scaled = decode_all(gain);
        assert_eq!(plain.len(), scaled.len());
        for (i, (&a, &b)) in plain.iter().zip(&scaled).enumerate() {
            let want = f64::from(a) * scale;
            assert!(
                (f64::from(b) - want).abs() <= 1e-6 * want.abs().max(1e-3),
                "gain {gain}: sample {i} is {b}, want {want}"
            );
        }
    }
}

#[test]
fn the_head_gain_reaches_every_stream_decoder() {
    for gain in [0i16, -896] {
        let parsed = parse_head(&head(gain)).expect("head");
        let mut decoder = decoder_for_head(&parsed).expect("decoder");
        assert!(decoder
            .decoders_mut()
            .iter()
            .all(|d| d.gain() == i32::from(gain)));
    }
}
