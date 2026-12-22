// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests of the CELT decoder.

use super::*;

#[test]
fn garbage_never_panics() {
    let mut seed = 0x1234_5678u32;
    for &(rate, ch) in &[(48000, 2usize), (48000, 1), (16000, 2), (8000, 1)] {
        let mut d = CeltDecoder::new(rate, ch).unwrap();
        let ds = resampling_factor(rate);
        for k in 0..2000 {
            seed = mathops::celt_lcg_rand(seed);
            let len = (seed >> 16) as usize % 300;
            let mut pkt = vec![0u8; len];
            for b in pkt.iter_mut() {
                seed = mathops::celt_lcg_rand(seed);
                *b = (seed >> 24) as u8;
            }
            let fs = [120usize, 240, 480, 960][k % 4] / ds;
            let mut pcm = vec![0.0f32; fs * ch];
            let data = if k % 7 == 3 { None } else { Some(&pkt[..]) };
            let r = d.decode_with_ec(data, &mut pcm, fs, None, false);
            assert!(r == fs as i32 || r < 0, "{r}");
            assert!(pcm.iter().all(|v| v.is_finite()));
        }
    }
}

fn rd_u32(t: &[u8], p: &mut usize) -> u32 {
    let v = u32::from_le_bytes(t[*p..*p + 4].try_into().unwrap());
    *p += 4;
    v
}

/// Compares against traces of the reference `celt_decode_with_ec` made by the test-only C
/// harness (`celt_trace.c`, conformance container only). Each trace record holds what the
/// reference decoded (end band, stream channels, frame size, the frame bytes or a loss) and
/// what it produced (return value, final range, output samples), plus the encoder's final range
/// from the `.bit` file. `LJ_CELT_TRACE_LIST` names a file of lines `rate channels tracefile
/// [exact|approx|garbage]`.
#[test]
#[ignore = "needs LJ_CELT_TRACE_LIST, the traces tests/run-traces.sh makes with the reference libopus"]
fn matches_reference_traces() {
    let list = std::env::var_os("LJ_CELT_TRACE_LIST").expect("LJ_CELT_TRACE_LIST is not set");
    let list = std::fs::read_to_string(list).unwrap();
    let (mut runs, mut frames, mut rng_checked, mut fails) = (0, 0u64, 0u64, 0);
    let (mut max_abs, mut sq, mut nvals) = (0.0f64, 0.0f64, 0u64);
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let rate: i32 = f[0].parse().unwrap();
        let ch: usize = f[1].parse().unwrap();
        let trace = std::fs::read(f[2]).unwrap();
        let mode = f.get(3).copied().unwrap_or("exact");
        let exact = mode != "approx";
        // Garbage packets carry no encoder ranges.
        let check_enc = mode != "garbage";
        let mut d = CeltDecoder::new(rate, ch).unwrap();
        let mut tp = 0usize;
        let mut nframes = 0u64;
        let mut pcm = vec![0.0f32; 960 * 2];
        let mut ok = true;
        let mut packet_had_loss = false;
        while tp < trace.len() {
            let lost = trace[tp] != 0;
            tp += 1;
            let cret = rd_u32(&trace, &mut tp) as i32;
            let crng = rd_u32(&trace, &mut tp);
            let enc_rng = rd_u32(&trace, &mut tp);
            let last = rd_u32(&trace, &mut tp) == 1;
            let end_band = rd_u32(&trace, &mut tp) as i32;
            let stream_channels = rd_u32(&trace, &mut tp) as usize;
            let fs = rd_u32(&trace, &mut tp) as usize;
            let flen = rd_u32(&trace, &mut tp) as i32;
            let data = if flen >= 0 {
                let b = &trace[tp..tp + flen as usize];
                tp += flen as usize;
                Some(b)
            } else {
                None
            };
            assert_eq!(lost, data.is_none());
            packet_had_loss |= lost;
            d.set_end_band(end_band);
            d.set_stream_channels(stream_channels);
            d.set_start_band(0);
            let r = d.decode_with_ec(data, &mut pcm, fs, None, false);
            if r != cret || d.final_range() != crng {
                if ok {
                    eprintln!(
                        "{}: frame {nframes}: ret {r} vs {cret}, rng {:08x} vs {crng:08x}",
                        f[2],
                        d.final_range()
                    );
                }
                ok = false;
            }
            // A frame of 0 or 1 byte is concealed, and the encoder stores range 0 for it; .bit
            // files made from Ogg files carry no encoder ranges at all (0 everywhere).
            if last && check_enc && !packet_had_loss && flen > 1 && enc_rng != 0 {
                assert_eq!(
                    d.final_range(),
                    enc_rng,
                    "{} frame {nframes}: encoder range",
                    f[2]
                );
                rng_checked += 1;
            }
            if last {
                packet_had_loss = false;
            }
            if cret > 0 {
                for &v in pcm.iter().take(cret as usize * ch) {
                    let c = f32::from_le_bytes(trace[tp..tp + 4].try_into().unwrap());
                    tp += 4;
                    let diff = (v as f64 - c as f64).abs();
                    max_abs = max_abs.max(diff);
                    sq += diff * diff;
                    nvals += 1;
                    if exact && v.to_bits() != c.to_bits() {
                        if ok {
                            eprintln!("{}: frame {nframes}: {v:e} vs {c:e}", f[2]);
                        }
                        ok = false;
                    }
                }
            }
            nframes += 1;
            frames += 1;
        }
        runs += 1;
        if !ok {
            fails += 1;
        }
    }
    eprintln!(
        "celt traces: {runs} runs, {frames} frames, {nvals} values, {rng_checked} encoder ranges \
         checked, {fails} runs differ; max abs {max_abs:e}, rms {:e}",
        (sq / nvals.max(1) as f64).sqrt()
    );
    assert_eq!(fails, 0);
}
