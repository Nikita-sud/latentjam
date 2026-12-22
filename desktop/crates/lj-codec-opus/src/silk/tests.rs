// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! SILK decoder tests. The reference comparison runs only when `LJ_SILK_TRACE_LIST` names a
//! list of traces written by the test-only C harness (`silk_trace`, linked against the libopus
//! reference decoder); each line is `BITFILE TRACEFILE RATE CHANNELS LOSSMODE`. The harness
//! logic below mirrors that harness line by line.

use super::{DecControl, SilkDecoder};
use crate::range::RangeDecoder;

/// Frames of one Opus packet (RFC 6716 section 3.2), as the harness parses them.
fn parse_frames(d: &[u8]) -> Option<Vec<&[u8]>> {
    let toc = *d.first()?;
    let mut d = &d[1..];
    let read_size = |d: &mut &[u8]| -> Option<usize> {
        let mut s = *d.first()? as usize;
        *d = &d[1..];
        if s >= 252 {
            s += 4 * *d.first()? as usize;
            *d = &d[1..];
        }
        Some(s)
    };
    match toc & 3 {
        0 => Some(vec![d]),
        1 => {
            if !d.len().is_multiple_of(2) {
                return None;
            }
            let h = d.len() / 2;
            Some(vec![&d[..h], &d[h..]])
        }
        2 => {
            let s = read_size(&mut d)?;
            if s > d.len() {
                return None;
            }
            Some(vec![&d[..s], &d[s..]])
        }
        _ => {
            let b = *d.first()?;
            d = &d[1..];
            let n = (b & 63) as usize;
            let cbr = b & 128 == 0;
            let mut pad = 0usize;
            if b & 64 != 0 {
                loop {
                    let t = *d.first()? as usize;
                    d = &d[1..];
                    pad += if t == 255 { 254 } else { t };
                    if t != 255 {
                        break;
                    }
                }
            }
            if n < 1 || d.len() < pad {
                return None;
            }
            let len = d.len() - pad;
            let d = &d[..len];
            if cbr {
                if !len.is_multiple_of(n) {
                    return None;
                }
                return Some(
                    (0..n)
                        .map(|i| &d[i * (len / n)..(i + 1) * (len / n)])
                        .collect(),
                );
            }
            let mut d = d;
            let mut sizes = Vec::new();
            let mut tot = 0;
            for _ in 0..n - 1 {
                let s = read_size(&mut d)?;
                sizes.push(s);
                tot += s;
            }
            if tot > d.len() {
                return None;
            }
            sizes.push(d.len() - tot);
            let mut v = Vec::new();
            for s in sizes {
                v.push(&d[..s]);
                d = &d[s..];
            }
            Some(v)
        }
    }
}

struct Harness {
    dec: SilkDecoder,
    ctl: DecControl,
    trace: Vec<i32>,
}

impl Harness {
    fn run_frame(&mut self, d: &[u8], toc: u8, lost: i32, api_ch: i32, rate: i32) {
        let mut rd = RangeDecoder::new(d);
        let config = toc >> 3;
        self.ctl.n_channels_internal = if toc & 4 != 0 { 2 } else { 1 };
        self.ctl.n_channels_api = api_ch;
        self.ctl.api_sample_rate = rate;
        self.ctl.internal_sample_rate = if config < 4 {
            8000
        } else if config < 8 {
            12000
        } else {
            16000
        };
        let ms = if config < 12 {
            [10, 20, 40, 60][(config & 3) as usize]
        } else if config & 1 != 0 {
            20
        } else {
            10
        };
        self.ctl.payload_size_ms = ms;
        let frame_size = ms * rate / 1000;
        let mut done = 0;
        let mut pcm = vec![0i16; 5760 * 2];
        loop {
            let mut n = 0;
            let ret = self
                .dec
                .decode(&mut self.ctl, lost, done == 0, &mut rd, &mut pcm, &mut n);
            self.trace.push(ret);
            self.trace.push(n);
            for &s in &pcm[..(n * api_ch) as usize] {
                self.trace.push(s as i32);
            }
            self.trace.push(rd.rng as i32);
            self.trace.push(rd.tell());
            self.trace.push(self.ctl.prev_pitch_lag);
            if ret != 0 || n <= 0 {
                break;
            }
            done += n;
            if done >= frame_size {
                break;
            }
        }
    }
}

fn read_bit_file(b: &[u8]) -> Vec<&[u8]> {
    let mut v = Vec::new();
    let mut o = 0usize;
    while o + 8 <= b.len() {
        let l = u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]) as usize;
        if o + 8 + l > b.len() {
            break;
        }
        v.push(&b[o + 8..o + 8 + l]);
        o += 8 + l;
    }
    v
}

/// The Rust side of the harness: same packet walk, same loss pattern.
fn trace_of(bits: &[u8], rate: i32, api_ch: i32, lossmode: u32) -> Vec<i32> {
    let pk = read_bit_file(bits);
    let mut h = Harness {
        dec: SilkDecoder::new(),
        ctl: DecControl::default(),
        trace: Vec::new(),
    };
    let mut prev_celt = false;
    let mut have_silk = false;
    let mut prev_toc = 0u8;
    for i in 0..pk.len() {
        let d = pk[i];
        let lost = d.is_empty() || (lossmode != 0 && i % 7 == 3);
        if lost {
            let nd: &[u8] = if i + 1 < pk.len() { pk[i + 1] } else { &[] };
            let fec =
                lossmode == 2 && !nd.is_empty() && (nd[0] >> 3) < 16 && !prev_celt && have_silk;
            let fr = if fec { parse_frames(nd) } else { None };
            if let Some(fr) = fr.filter(|f| !f.is_empty()) {
                h.run_frame(fr[0], nd[0], 2, api_ch, rate);
            } else if !prev_celt && have_silk {
                h.run_frame(&[], prev_toc, 1, api_ch, rate);
            }
            continue;
        }
        if d[0] >> 3 >= 16 {
            prev_celt = true;
            continue;
        }
        if prev_celt {
            h.dec.init();
            prev_celt = false;
        }
        let Some(fr) = parse_frames(d) else { continue };
        if fr.is_empty() {
            continue;
        }
        for f in fr {
            h.run_frame(f, d[0], 0, api_ch, rate);
        }
        have_silk = true;
        prev_toc = d[0];
    }
    h.trace
}

#[test]
#[ignore = "needs LJ_SILK_TRACE_LIST, the traces tests/run-traces.sh makes with the reference libopus"]
fn matches_reference_traces() {
    let list = std::env::var_os("LJ_SILK_TRACE_LIST").expect("LJ_SILK_TRACE_LIST is not set");
    let list = std::fs::read_to_string(list).expect("trace list");
    let mut runs = 0;
    let mut calls = 0usize;
    let mut failed = Vec::new();
    for line in list.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let bits = std::fs::read(f[0]).expect("bit file");
        let want: Vec<i32> = {
            let b = std::fs::read(f[1]).expect("trace file");
            let mut v = Vec::new();
            let mut o = 0;
            // ret, n, samples (i16) ..., rng, tell, lag: samples are 2 bytes, the rest 4.
            while o < b.len() {
                let rd4 = |o: usize| i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
                let ret = rd4(o);
                let n = rd4(o + 4);
                v.push(ret);
                v.push(n);
                o += 8;
                let ch: usize = f[3].parse().unwrap();
                for _ in 0..n.max(0) as usize * ch {
                    v.push(i16::from_le_bytes([b[o], b[o + 1]]) as i32);
                    o += 2;
                }
                v.push(rd4(o));
                v.push(rd4(o + 4));
                v.push(rd4(o + 8));
                o += 12;
            }
            v
        };
        let got = trace_of(
            &bits,
            f[2].parse().unwrap(),
            f[3].parse().unwrap(),
            f[4].parse().unwrap(),
        );
        runs += 1;
        calls += want.len();
        if got != want {
            let at = got.iter().zip(&want).position(|(a, b)| a != b);
            failed.push(format!(
                "{line}: len {} vs {}, first difference at {at:?}",
                got.len(),
                want.len()
            ));
        }
    }
    eprintln!("SILK traces compared: {runs} runs, {calls} values");
    assert!(
        failed.is_empty(),
        "{} of {runs} differ:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

/// Deterministic pseudo-random bytes (xorshift64*).
fn rng_bytes(seed: u64, n: usize) -> Vec<u8> {
    let mut s = seed | 1;
    (0..n)
        .map(|_| {
            s ^= s >> 12;
            s ^= s << 25;
            s ^= s >> 27;
            (s.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as u8
        })
        .collect()
}

#[test]
fn garbage_never_panics() {
    let mut dec = SilkDecoder::new();
    let mut pcm = vec![0i16; 5760 * 2];
    for seed in 0..1500u64 {
        let len = (seed % 200) as usize;
        let data = rng_bytes(seed, len);
        let config = (seed % 16) as u8;
        let stereo = seed % 3 == 0;
        let toc = config << 3 | if stereo { 4 } else { 0 };
        // The API rate and channel count are fixed for a decoder's life (as in libopus,
        // where changing them means a new decoder).
        let rate = [8000, 12000, 16000, 24000, 48000][(seed / 300 % 5) as usize];
        let api = if (seed / 300).is_multiple_of(2) { 2 } else { 1 };
        if seed % 300 == 0 {
            dec = SilkDecoder::new();
        }
        let mut h = Harness {
            dec: std::mem::take(&mut dec),
            ctl: DecControl::default(),
            trace: Vec::new(),
        };
        let lost = [0, 0, 0, 1, 2][(seed % 5) as usize];
        h.run_frame(&data, toc, lost, api, rate);
        dec = h.dec;
        let _ = &mut pcm;
    }
}

/// Whole numbers of 16 bits from `rng_bytes`, with every few of them at an end of the range.
fn rng_i16(seed: u64, n: usize) -> Vec<i16> {
    let pairs = rng_bytes(seed, 2 * n);
    let pairs = pairs.as_chunks::<2>().0.iter().enumerate();
    pairs
        .map(|(i, &b)| match i % 7 {
            0 => i16::MIN,
            3 => i16::MAX,
            _ => i16::from_le_bytes(b),
        })
        .collect()
}

/// The filters that sum whole windows, against the reference's sums term by term.
#[test]
fn window_sums_keep_the_references_values() {
    use super::decode::lpc_synthesis;
    use super::macros::*;
    use super::resampler::INTERPOLATION_TAPS;
    use super::sigproc::lpc_analysis_filter;
    use super::tables::SILK_RESAMPLER_FRAC_FIR_12 as FIR;

    for seed in 1..200u64 {
        let len = 40 + seed as usize % 57;
        let a: [i16; 16] = rng_i16(seed, 16).try_into().unwrap();
        let sound = rng_i16(seed + 1000, len);

        for d in [6, 8, 10, 12, 14, 16] {
            let mut got = vec![0i16; len];
            lpc_analysis_filter(&mut got, &sound, &a[..d], len, d);
            for i in 0..len {
                let want = if i < d {
                    0
                } else {
                    let sum = (0..d).fold(0i32, |s, j| {
                        s.wrapping_add(smulbb(sound[i - 1 - j] as i32, a[j] as i32))
                    });
                    let left = lshift(sound[i] as i32, 12).wrapping_sub(sum);
                    sat16(rshift_round(left, 12)) as i16
                };
                assert_eq!(got[i], want, "seed {seed} order {d} at {i}");
            }
        }

        let wide = |seed| -> Vec<i32> {
            let (hi, lo) = (rng_i16(seed, len + 16), rng_i16(seed + 7, len + 16));
            let both = hi.iter().zip(&lo);
            both.map(|(&h, &l)| ((h as i32) << 16) | (l as u16 as i32))
                .collect()
        };
        let (start, res) = (wide(seed + 2000), wide(seed + 3000));
        let gain = wide(seed + 4000)[1] >> 6;
        for order in [10usize, 16] {
            let (mut state, mut got) = (start.clone(), vec![0i16; len]);
            if order == 10 {
                lpc_synthesis::<10>(&mut state, &res, &a, gain, &mut got);
            } else {
                lpc_synthesis::<16>(&mut state, &res, &a, gain, &mut got);
            }
            let mut plain = start.clone();
            for i in 0..len {
                let mut p = (order >> 1) as i32;
                for j in 0..order {
                    p = smlawb(p, plain[16 + i - j - 1], a[j] as i32);
                }
                plain[16 + i] = add_sat32(res[i], lshift_sat32(p, 4));
                let want = sat16(rshift_round(smulww(plain[16 + i], gain), 8)) as i16;
                assert_eq!(got[i], want, "seed {seed} order {order} at {i}");
            }
            assert_eq!(state, plain);
        }
    }

    for (row, taps) in INTERPOLATION_TAPS.iter().enumerate() {
        for c in 0..4 {
            assert_eq!(taps[c], FIR[row * 4 + c]);
            assert_eq!(taps[4 + c], FIR[(11 - row) * 4 + 3 - c]);
        }
    }
}
