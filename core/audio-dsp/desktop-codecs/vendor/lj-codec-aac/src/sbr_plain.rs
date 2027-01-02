// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The high band's generation and adjustment band by band and slot by slot, as they were ported
//! from the phone decoder: the forms that work on whole rows must give the same bits.

use super::*;

/// One sample of one band.
#[derive(Clone, Copy)]
struct Cplx {
    re: f32,
    im: f32,
}

impl<const N: usize> Row<N> {
    fn at(&self, k: usize) -> Cplx {
        Cplx {
            re: self.re[k],
            im: self.im[k],
        }
    }
    fn put(&mut self, k: usize, x: Cplx) {
        (self.re[k], self.im[k]) = (x.re, x.im);
    }
}

/// High band generation, 4.6.18.6: each high band is a low band, flattened by a second order
/// predictor.
fn generate(b: &Bands, f: &FrameData, c: &mut ChannelState, made: &mut [Row<64>; STORED]) {
    // The chirp factors: how much of the prediction is taken back, per noise band.
    const NEW_CHIRP: [[f32; 4]; 4] = [
        [0.0, 0.6, 0.0, 0.0],
        [0.6, 0.75, 0.75, 0.75],
        [0.9, 0.9, 0.9, 0.9],
        [0.98, 0.98, 0.98, 0.98],
    ];
    for q in 0..b.noise_count as usize {
        let fresh = NEW_CHIRP[f.inverse_filtering[q] as usize][c.inverse_filtering[q] as usize];
        let mut value = if fresh < c.chirp[q] {
            0.75f32 * fresh + 0.25f32 * c.chirp[q]
        } else {
            0.90625f32 * fresh + 0.09375f32 * c.chirp[q]
        };
        if value < 0.015625f32 {
            value = 0.0;
        }
        if value > 0.99609375f32 {
            value = 0.99609375f32;
        }
        c.chirp[q] = value;
        c.inverse_filtering[q] = f.inverse_filtering[q];
    }

    let first = 2 * f.grid.border[0] as usize;
    let end = 2 * f.grid.border[f.grid.envelopes as usize] as usize;
    for row in made.iter_mut() {
        *row = Row::ZERO;
    }
    let mut target = b.kx;
    for p in 0..b.patch_count as usize {
        for x in 0..b.patch_bands[p] {
            let source = b.patch_start[p] + x;
            let tgt = target;
            target += 1;
            if !(0..32).contains(&source) || tgt >= 64 {
                continue;
            }
            let src = source as usize;
            let tg = tgt as usize;
            // The covariances of the low band with itself one and two slots back, over the
            // frame and six slots.
            let (mut r01re, mut r01im, mut r02re, mut r02im) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            let (mut r11, mut r12re, mut r12im, mut r22) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            for n in 0..SLOTS + 6 {
                let x0 = c.low[n + 2].at(src);
                let x1 = c.low[n + 1].at(src);
                let x2 = c.low[n].at(src);
                r01re += (x0.re * x1.re + x0.im * x1.im) as f64;
                r01im += (x0.im * x1.re - x0.re * x1.im) as f64;
                r02re += (x0.re * x2.re + x0.im * x2.im) as f64;
                r02im += (x0.im * x2.re - x0.re * x2.im) as f64;
                r11 += (x1.re * x1.re + x1.im * x1.im) as f64;
                r12re += (x1.re * x2.re + x1.im * x2.im) as f64;
                r12im += (x1.im * x2.re - x1.re * x2.im) as f64;
                r22 += (x2.re * x2.re + x2.im * x2.im) as f64;
            }
            let d = r22 * r11 - (r12re * r12re + r12im * r12im) / (1.0 + 1e-6);
            let (mut a0re, mut a0im, mut a1re, mut a1im) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
            if d != 0.0 {
                a1re = (r01re * r12re - r01im * r12im - r02re * r11) / d;
                a1im = (r01re * r12im + r01im * r12re - r02im * r11) / d;
            }
            if r11 != 0.0 {
                a0re = -(r01re + a1re * r12re + a1im * r12im) / r11;
                a0im = -(r01im + a1im * r12re - a1re * r12im) / r11;
            }
            if a0re * a0re + a0im * a0im >= 16.0 || a1re * a1re + a1im * a1im >= 16.0 {
                a0re = 0.0;
                a0im = 0.0;
                a1re = 0.0;
                a1im = 0.0;
            }

            let mut q = 0usize;
            while q + 1 < b.noise_count as usize && b.noise[q + 1] <= tgt {
                q += 1;
            }
            let bw = c.chirp[q];
            let bw2 = bw * bw;
            let c0re = a0re as f32 * bw;
            let c0im = a0im as f32 * bw;
            let c1re = a1re as f32 * bw2;
            let c1im = a1im as f32 * bw2;
            for s in first..end {
                let x0 = c.low[s + 2].at(src);
                let x1 = c.low[s + 1].at(src);
                let x2 = c.low[s].at(src);
                made[s].re[tg] = x0.re + c0re * x1.re - c0im * x1.im + c1re * x2.re - c1im * x2.im;
                made[s].im[tg] = x0.im + c0re * x1.im + c0im * x1.re + c1re * x2.im + c1im * x2.re;
            }
        }
    }
}

/// High band adjustment, 4.6.18.7: gains towards the transmitted envelope, plus the noise floor
/// and sinusoids.
fn adjust(h: &Header, b: &Bands, f: &FrameData, c: &mut ChannelState, made: &[Row<64>; STORED]) {
    const LIMITER_GAIN: [f32; 4] = [0.70795, 1.0, 1.41254, 1.0e10];
    const SMOOTH: [f32; SMOOTHING + 1] = [
        0.33333333333333,
        0.30150283239582,
        0.21816949906249,
        0.11516383427084,
        0.03183050093751,
    ];
    const SINE_RE: [f32; 4] = [1.0, 0.0, -1.0, 0.0];
    const SINE_IM: [f32; 4] = [0.0, 1.0, 0.0, -1.0];
    let g = &f.grid;
    let kx = b.kx as usize;
    let m = b.m as usize;
    let transient_before = if c.transient_at_end { 0 } else { -1 };
    let mut sine_now = [false; 64];

    for e in 0..g.envelopes as usize {
        let table: &[i32] = if g.high_resolution[e] != 0 {
            &b.high
        } else {
            &b.low
        };
        let table_count = if g.high_resolution[e] != 0 {
            b.high_count
        } else {
            b.low_count
        } as usize;
        let first = 2 * g.border[e] as usize;
        let end = 2 * g.border[e + 1] as usize;
        let at_transient = e as i32 == g.transient || e as i32 == transient_before;
        let mut wanted = [0.0f32; 64];
        let mut floor_ratio = [0.0f32; 64];
        let mut present = [0.0f32; 64];
        let mut sine_level = [0.0f32; 64];
        let mut noise_level = [0.0f32; 64];
        let mut gain = [0.0f32; 64];
        let mut sine_band = [false; 64];
        let mut sine_here = [false; 64];

        for i in 0..table_count {
            for k in table[i]..table[i + 1] {
                wanted[k as usize - kx] = f.energy[e][i];
            }
        }
        let noise_envelope = if g.noise_envelopes > 1 && g.border[e] >= g.noise_border[1] {
            1
        } else {
            0
        };
        for i in 0..b.noise_count as usize {
            for k in b.noise[i]..b.noise[i + 1] {
                floor_ratio[k as usize - kx] = f.noise[noise_envelope][i];
            }
        }
        // A sinusoid sits in the middle of its high resolution band; one that is new this frame
        // starts at the transient, an older one goes on from the frame's start.
        for i in 0..b.high_count as usize {
            if !f.harmonic[i] {
                continue;
            }
            let centre = ((b.high[i] + b.high[i + 1]) >> 1) as usize;
            sine_here[centre - kx] = e as i32 >= g.transient || c.sine[centre];
        }
        for i in 0..table_count {
            let mut any = false;
            for k in table[i]..table[i + 1] {
                any = any || sine_here[k as usize - kx];
            }
            for k in table[i]..table[i + 1] {
                sine_band[k as usize - kx] = any;
            }
        }
        if e == g.envelopes as usize - 1 {
            for k in 0..m {
                sine_now[k + kx] = sine_here[k];
            }
        }

        // The energy the generated high band has now.
        if h.interpol_freq != 0 {
            for k in 0..m {
                let mut sum = 0.0f32;
                for row in made.iter().take(end).skip(first) {
                    let v = row.at(k + kx);
                    sum += v.re * v.re + v.im * v.im;
                }
                present[k] = sum / (end - first) as f32;
            }
        } else {
            for i in 0..table_count {
                let mut sum = 0.0f32;
                for k in table[i]..table[i + 1] {
                    for row in made.iter().take(end).skip(first) {
                        let v = row.at(k as usize);
                        sum += v.re * v.re + v.im * v.im;
                    }
                }
                sum /= ((end - first) as i32 * (table[i + 1] - table[i])) as f32;
                for k in table[i]..table[i + 1] {
                    present[k as usize - kx] = sum;
                }
            }
        }

        for k in 0..m {
            let q = floor_ratio[k];
            noise_level[k] = (wanted[k] * q / (1.0f32 + q)).sqrt();
            sine_level[k] = if sine_here[k] {
                (wanted[k] / (1.0f32 + q)).sqrt()
            } else {
                0.0
            };
            if sine_band[k] {
                gain[k] = (wanted[k] / (1.0f32 + present[k]) * q / (1.0f32 + q)).sqrt();
            } else {
                gain[k] = (wanted[k]
                    / ((1.0f32 + present[k]) * (1.0f32 + if at_transient { 0.0f32 } else { q })))
                .sqrt();
            }
        }
        // The limiter keeps a gain from running far above the average of its band; what that
        // takes away from the band's energy is then given back to all of the band alike, up to
        // a bound.
        for i in 0..b.limiter_count as usize {
            let from = (b.limiter[i] - b.kx) as usize;
            let to = (b.limiter[i + 1] - b.kx) as usize;
            let mut sum_wanted = 1.0e-12f32;
            let mut sum_present = 1.0e-12f32;
            for k in from..to {
                sum_wanted += wanted[k];
                sum_present += present[k];
            }
            let ceiling = cmin(
                (sum_wanted / sum_present).sqrt() * LIMITER_GAIN[h.limiter_gains as usize],
                1.0e5f32,
            );
            let mut sum_made = 1.0e-12f32;
            for k in from..to {
                if gain[k] > ceiling {
                    noise_level[k] = noise_level[k] * ceiling / gain[k];
                    gain[k] = ceiling;
                }
                sum_made += present[k] * gain[k] * gain[k] + sine_level[k] * sine_level[k];
                if sine_level[k] == 0.0 && !at_transient {
                    sum_made += noise_level[k] * noise_level[k];
                }
            }
            let boost = cmin((sum_wanted / sum_made).sqrt(), 1.584893192f32);
            for k in from..to {
                gain[k] *= boost;
                noise_level[k] *= boost;
                sine_level[k] *= boost;
            }
        }

        if !c.smoothing_primed {
            for n in 0..SMOOTHING {
                c.gain[n][..m].copy_from_slice(&gain[..m]);
                c.noise_level[n][..m].copy_from_slice(&noise_level[..m]);
            }
            c.smoothing_primed = true;
        }
        let smooth = h.smoothing_mode == 0 && !at_transient;
        for s in first..end {
            for k in 0..m {
                let mut gain_now = gain[k];
                let mut noise_now = noise_level[k];
                if smooth {
                    gain_now *= SMOOTH[0];
                    noise_now *= SMOOTH[0];
                    for n in 1..=SMOOTHING {
                        gain_now += SMOOTH[n] * c.gain[SMOOTHING - n][k];
                        noise_now += SMOOTH[n] * c.noise_level[SMOOTHING - n][k];
                    }
                }
                c.noise_index = (c.noise_index + 1) & 511;
                let src = made[s].at(k + kx);
                let mut value = Cplx {
                    re: gain_now * src.re,
                    im: gain_now * src.im,
                };
                if sine_level[k] != 0.0 {
                    value.re += sine_level[k] * SINE_RE[c.sine_index];
                    value.im += sine_level[k]
                        * SINE_IM[c.sine_index]
                        * (if (k + kx) & 1 != 0 { -1.0f32 } else { 1.0f32 });
                } else if !at_transient {
                    value.re += noise_now * SBR_NOISE[2 * c.noise_index];
                    value.im += noise_now * SBR_NOISE[2 * c.noise_index + 1];
                }
                // The first slots may still belong to the last frame's final envelope.
                if s as i32 >= c.tail_end {
                    c.high[s].put(k + kx, value);
                }
            }
            c.sine_index = (c.sine_index + 1) & 3;
            for n in 0..SMOOTHING - 1 {
                let (lo, hi) = c.gain.split_at_mut(n + 1);
                lo[n][..m].copy_from_slice(&hi[0][..m]);
                let (lo, hi) = c.noise_level.split_at_mut(n + 1);
                lo[n][..m].copy_from_slice(&hi[0][..m]);
            }
            c.gain[SMOOTHING - 1][..m].copy_from_slice(&gain[..m]);
            c.noise_level[SMOOTHING - 1][..m].copy_from_slice(&noise_level[..m]);
        }
    }
    c.sine = sine_now;
    c.transient_at_end = g.transient == g.envelopes;
}

/// xorshift64*
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 8) as usize % n
    }
    /// Between -1 and 1 times a power of two between 2^-`down` and 2^`up`, or a zero of either
    /// sign.
    fn value(&mut self, down: usize, up: usize) -> f32 {
        match self.below(20) {
            0 => 0.0,
            1 => -0.0,
            _ => {
                let part = self.below(1 << 24) as f32 / (1 << 23) as f32 - 1.0;
                part * 2.0f32.powi(self.below(down + up + 1) as i32 - down as i32)
            }
        }
    }
    fn cplx(&mut self) -> Cplx {
        Cplx {
            re: self.value(30, 16),
            im: self.value(30, 16),
        }
    }
}

fn bits<const N: usize>(v: &Row<N>, bands: std::ops::Range<usize>) -> Vec<(u32, u32)> {
    let (re, im) = (&v.re[bands.clone()], &v.im[bands]);
    re.iter()
        .zip(im)
        .map(|(re, im)| (re.to_bits(), im.to_bits()))
        .collect()
}

fn row_bits(v: &[f32]) -> Vec<u32> {
    v.iter().map(|x| x.to_bits()).collect()
}

#[test]
fn whole_rows_keep_the_bits_of_single_bands() {
    let mut r = Rng(11);
    let (mut headers, mut transients, mut sines) = (0, 0, 0);
    while headers < 300 {
        let h = Header {
            amp_res: 0,
            start_freq: r.below(16) as i32,
            stop_freq: r.below(15) as i32,
            xover_band: r.below(4) as i32,
            freq_scale: r.below(4) as i32,
            alter_scale: r.below(2) as i32,
            noise_bands: r.below(4) as i32,
            limiter_bands: r.below(4) as i32,
            limiter_gains: r.below(4) as i32,
            interpol_freq: r.below(2) as i32,
            smoothing_mode: r.below(2) as i32,
        };
        let rate = [22050, 32000, 44100, 48000, 88200][r.below(5)];
        let mut b = Bands::default();
        if !master_table(&h, rate, &mut b) || !derived_tables(&h, rate, &mut b) {
            continue;
        }
        headers += 1;
        let (mut fast, mut slow) = (ChannelState::new(), ChannelState::new());
        // Frame after frame, so that what one leaves for the next counts too.
        for _ in 0..6 {
            let mut f = FrameData::default();
            let g = &mut f.grid;
            g.envelopes = 1 + r.below(MAX_ENVELOPES) as i32;
            g.noise_envelopes = if g.envelopes > 1 { 2 } else { 1 };
            g.border[0] = r.below(4) as i32;
            for e in 0..g.envelopes as usize {
                let last = e + 1 == g.envelopes as usize;
                g.border[e + 1] = if last {
                    16 + r.below(4) as i32
                } else {
                    g.border[e] + 1 + r.below(3) as i32
                };
                g.high_resolution[e] = r.below(2) as i32;
            }
            g.noise_border = [g.border[0], g.border[1], g.border[g.envelopes as usize]];
            g.transient = r.below(g.envelopes as usize + 2) as i32 - 1;
            transients += (g.transient >= 0) as i32;
            for v in f.inverse_filtering.iter_mut() {
                *v = r.below(4) as i32;
            }
            for v in f.harmonic.iter_mut() {
                *v = r.below(5) == 0;
                sines += *v as i32;
            }
            for v in f.energy.as_flattened_mut() {
                *v = r.value(20, 40).abs();
            }
            for v in f.noise.as_flattened_mut() {
                *v = r.value(12, 6).abs();
            }
            let tail = r.below(8) as i32;
            for (fast, slow) in fast.low.iter_mut().zip(&mut slow.low) {
                for k in 0..32 {
                    fast.put(k, r.cplx());
                }
                *slow = *fast;
            }
            let mut made = [[Row::ZERO; STORED]; 2];
            for (c, made) in [&mut fast, &mut slow].into_iter().zip(&mut made) {
                c.tail_end = tail;
                // Whatever the last frame made must be gone.
                *made = [Row {
                    re: [3.0; 64],
                    im: [4.0; 64],
                }; STORED];
            }
            super::generate(&b, &f, &mut fast, &mut made[0]);
            generate(&b, &f, &mut slow, &mut made[1]);
            // Only what the adjustment takes of it is made.
            let slots = 2 * f.grid.border[0] as usize
                ..2 * f.grid.border[f.grid.envelopes as usize] as usize;
            let high = b.kx as usize..(b.kx + b.m) as usize;
            for s in slots {
                let (a, b) = (&made[0][s], &made[1][s]);
                assert_eq!(
                    bits(a, high.clone()),
                    bits(b, high.clone()),
                    "made in slot {s} by {h:?}"
                );
            }
            super::adjust(&h, &b, &f, &mut fast, &made[0]);
            adjust(&h, &b, &f, &mut slow, &made[1]);
            for (s, (a, b)) in fast.high.iter().zip(&slow.high).enumerate() {
                assert_eq!(
                    bits(a, 0..64),
                    bits(b, 0..64),
                    "adjusted slot {s} by {h:?} {f:?}"
                );
            }
            for (a, b) in fast.gain.iter().zip(&slow.gain) {
                assert_eq!(row_bits(a), row_bits(b));
            }
            for (a, b) in fast.noise_level.iter().zip(&slow.noise_level) {
                assert_eq!(row_bits(a), row_bits(b));
            }
            assert_eq!(row_bits(&fast.chirp), row_bits(&slow.chirp));
            assert_eq!(fast.sine, slow.sine);
            assert_eq!(
                (fast.noise_index, fast.sine_index, fast.transient_at_end),
                (slow.noise_index, slow.sine_index, slow.transient_at_end)
            );
        }
    }
    assert!(transients > 100 && sines > 1000);
}

/// What a frame with a high band leaves out of the low one is there when a later frame looks at
/// it.
#[test]
fn bands_left_out_of_the_analysis_are_made_when_wanted() {
    let mut r = Rng(3);
    let mut b = Bands::default();
    let h = Header {
        start_freq: 2,
        stop_freq: 5,
        freq_scale: 2,
        alter_scale: 1,
        noise_bands: 2,
        limiter_bands: 2,
        ..Header::default()
    };
    assert!(master_table(&h, 44100, &mut b) && derived_tables(&h, 44100, &mut b));
    let (mut part, mut whole) = (ChannelState::new(), ChannelState::new());
    let mut left_out = 0;
    for frame in 0..60 {
        let core: [f32; FRAME] = std::array::from_fn(|_| r.value(20, 0));
        let active = r.below(3) != 0;
        part.analyse(&core, active.then_some(&b));
        whole.analyse(&core, None);
        if active {
            // As the last frame's slots are cut in `part`.
            for (a, b) in part.low[..HF_GEN].iter().zip(&whole.low) {
                let end = part.analysed;
                for (a, b) in bits(a, 0..end).into_iter().zip(bits(b, 0..end)) {
                    assert!(a == b || a == (0, 0), "frame {frame}");
                }
            }
            left_out += 32 - part.analysed;
        } else {
            for (a, b) in part.low[..HF_GEN].iter().zip(&whole.low) {
                assert_eq!(bits(a, 0..32), bits(b, 0..32), "frame {frame}");
            }
        }
        for (a, b) in part.low[HF_GEN..].iter().zip(&whole.low[HF_GEN..]) {
            let end = part.analysed;
            assert_eq!(bits(a, 0..end), bits(b, 0..end), "frame {frame}");
        }
    }
    assert!(left_out > 0);
}

/// Where the processor has wider registers, the tests above are of the code for those.
#[test]
fn the_high_band_keeps_its_bits_with_four_lanes_too() {
    crate::wide::narrow(|| {
        whole_rows_keep_the_bits_of_single_bands();
        bands_left_out_of_the_analysis_are_made_when_wanted();
    });
}
