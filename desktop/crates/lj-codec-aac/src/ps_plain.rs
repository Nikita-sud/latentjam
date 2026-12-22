// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The hybrid filters, the decorrelator and the mixing band by band, as they were ported from the
//! phone decoder: the forms that take the bands of a slot side by side must give the same sound.

use super::*;

impl<const N: usize> Row<N> {
    fn sample(&self, k: usize) -> Cplx {
        Cplx {
            re: self.re[k],
            im: self.im[k],
        }
    }
}

/// The signal state, by band and slot.
struct Plain {
    hybrid_history: [[Cplx; HYBRID_DELAY]; HYBRID_QMF],
    sub: Vec<[Cplx; SLOTS]>,
    side: Vec<[Cplx; SLOTS]>,
    entry: Vec<[Cplx; 2]>,
    link_in: Vec<[[Cplx; 5]; LINKS]>,
    link_out: Vec<[[Cplx; 5]; LINKS]>,
    delay: Vec<[Cplx; LONG_DELAY]>,
    peak: [f32; MAX_BANDS],
    smooth: [f32; MAX_BANDS],
    smooth_diff: [f32; MAX_BANDS],
    link_phase: Vec<[[f32; 2]; LINKS]>,
    entry_phase: Vec<[f32; 2]>,
    decay: Vec<f32>,
}

impl Plain {
    fn new(l: &Layout) -> Self {
        const FRACTION: [f64; LINKS] = [0.43, 0.75, 0.347];
        let turn = |fraction: f64, k: usize| {
            let angle = -PI * fraction * l.centre[k];
            [angle.cos() as f32, angle.sin() as f32]
        };
        Plain {
            hybrid_history: [[ZERO; HYBRID_DELAY]; HYBRID_QMF],
            sub: vec![[ZERO; SLOTS]; MAX_SUB],
            side: vec![[ZERO; SLOTS]; MAX_SUB],
            entry: vec![[ZERO; 2]; MAX_SUB],
            link_in: vec![[[ZERO; 5]; LINKS]; MAX_SUB],
            link_out: vec![[[ZERO; 5]; LINKS]; MAX_SUB],
            delay: vec![[ZERO; LONG_DELAY]; MAX_SUB],
            peak: [0.0; MAX_BANDS],
            smooth: [0.0; MAX_BANDS],
            smooth_diff: [0.0; MAX_BANDS],
            link_phase: (0..l.sub)
                .map(|k| std::array::from_fn(|m| turn(FRACTION[m], k)))
                .collect(),
            entry_phase: (0..l.sub).map(|k| turn(0.39, k)).collect(),
            decay: (0..l.sub)
                .map(|k| {
                    if k > l.decay_cutoff {
                        cmax(0.0f32, 1.0f32 - 0.05f32 * (k - l.decay_cutoff) as f32)
                    } else {
                        1.0
                    }
                })
                .collect(),
        }
    }

    fn split(
        &mut self,
        filters: &[HybridFilter],
        wide: bool,
        l: &Layout,
        mono: &[Row<64>; SLOTS],
        ahead: &[Row<32>],
    ) {
        for p in 0..l.hybrid_qmf {
            let mut line = [ZERO; SLOTS + HYBRID_TAPS - 1];
            line[..HYBRID_DELAY].copy_from_slice(&self.hybrid_history[p]);
            for n in 0..SLOTS {
                line[HYBRID_DELAY + n] = mono[n].sample(p);
            }
            for n in 0..HYBRID_DELAY {
                line[HYBRID_DELAY + SLOTS + n] = ahead[n].sample(p);
            }
            let filter = &filters[p];
            for n in 0..SLOTS {
                let mut split = [ZERO; 12];
                for (q, sp) in split.iter_mut().enumerate().take(filter.count) {
                    let mut re = 0.0f32;
                    let mut im = 0.0f32;
                    for j in 0..HYBRID_TAPS {
                        let x = line[n + HYBRID_TAPS - 1 - j];
                        re += filter.tap[j].re[q] * x.re - filter.tap[j].im[q] * x.im;
                        im += filter.tap[j].re[q] * x.im + filter.tap[j].im[q] * x.re;
                    }
                    *sp = Cplx { re, im };
                }
                if wide {
                    let base = if p == 0 {
                        0
                    } else if p == 1 {
                        12
                    } else {
                        20 + 4 * (p - 2)
                    };
                    for q in 0..filter.count {
                        self.sub[base + q][n] = split[q];
                    }
                } else if p == 0 {
                    // Eight bands become six: the two at negative frequencies first, the upper
                    // ones in pairs.
                    self.sub[0][n] = split[6];
                    self.sub[1][n] = split[7];
                    self.sub[2][n] = split[0];
                    self.sub[3][n] = split[1];
                    self.sub[4][n] = Cplx {
                        re: split[2].re + split[5].re,
                        im: split[2].im + split[5].im,
                    };
                    self.sub[5][n] = Cplx {
                        re: split[3].re + split[4].re,
                        im: split[3].im + split[4].im,
                    };
                } else if p == 1 {
                    // An odd QMF band runs downwards in frequency.
                    self.sub[6][n] = split[1];
                    self.sub[7][n] = split[0];
                } else {
                    self.sub[8][n] = split[0];
                    self.sub[9][n] = split[1];
                }
            }
        }
        // `mono` is also the output: everything that is needed of the input is copied before
        // the output is written.
        for p in 0..HYBRID_QMF {
            for n in 0..HYBRID_DELAY {
                self.hybrid_history[p][n] = mono[SLOTS - HYBRID_DELAY + n].sample(p);
            }
        }
        for k in l.hybrid_sub..l.sub {
            let qmf = l.qmf_of[k];
            for n in 0..SLOTS {
                self.sub[k][n] = mono[n].sample(qmf);
            }
        }
    }

    /// The decorrelated copy of `sub` into `side`, 8.6.4.5: all-pass chains, attenuated where a
    /// transient is.
    fn decorrelate(&mut self, l: &Layout) {
        const LINK_GAIN: [f32; LINKS] = [0.65143905753106, 0.56471812200776, 0.48954165955695];
        const LINK_DELAY: [usize; LINKS] = [3, 4, 5];
        let (link_phase, entry_phase, decay) = (&self.link_phase, &self.entry_phase, &self.decay);
        // How much of the decorrelated signal each stereo band lets through in each slot.
        let mut pass = [[0.0f32; SLOTS]; MAX_BANDS];
        let mut power = [[0.0f32; SLOTS]; MAX_BANDS];
        for k in 0..l.sub {
            let p = &mut power[l.parameter[k]];
            for n in 0..SLOTS {
                let x = self.sub[k][n];
                p[n] += x.re * x.re + x.im * x.im;
            }
        }
        for b in 0..l.bands {
            for n in 0..SLOTS {
                let now = power[b][n];
                self.peak[b] = cmax(0.76592833836465f32 * self.peak[b], now);
                self.smooth[b] += 0.25f32 * (now - self.smooth[b]);
                self.smooth_diff[b] += 0.25f32 * (self.peak[b] - now - self.smooth_diff[b]);
                let transient = 1.5f32 * self.smooth_diff[b];
                pass[b][n] = if transient > self.smooth[b] {
                    self.smooth[b] / transient
                } else {
                    1.0
                };
            }
        }
        for k in 0..l.sub {
            let gain = &pass[l.parameter[k]];
            if k >= l.allpass {
                let lag = if k >= l.short_delay { 1 } else { LONG_DELAY };
                let line = &mut self.delay[k];
                for n in 0..SLOTS {
                    let out = line[LONG_DELAY - lag];
                    line.copy_within(1..LONG_DELAY, 0);
                    line[LONG_DELAY - 1] = self.sub[k][n];
                    self.side[k][n] = Cplx {
                        re: out.re * gain[n],
                        im: out.im * gain[n],
                    };
                }
                continue;
            }
            let decay = decay[k];
            let entry_phase = entry_phase[k];
            for n in 0..SLOTS {
                // Two slots of delay and a phase turn lead into the chain.
                let delayed = self.entry[k][0];
                self.entry[k][0] = self.entry[k][1];
                self.entry[k][1] = self.sub[k][n];
                let mut x = Cplx {
                    re: delayed.re * entry_phase[0] - delayed.im * entry_phase[1],
                    im: delayed.re * entry_phase[1] + delayed.im * entry_phase[0],
                };
                for m in 0..LINKS {
                    // y(n) = -a x(n) + q x(n - d) + a q y(n - d), with a the decayed gain and q
                    // the phase turn.
                    let a = LINK_GAIN[m] * decay;
                    let q = link_phase[k][m];
                    let input = &mut self.link_in[k][m];
                    let output = &mut self.link_out[k][m];
                    let d = LINK_DELAY[m];
                    let sum = Cplx {
                        re: input[0].re + a * output[0].re,
                        im: input[0].im + a * output[0].im,
                    };
                    let y = Cplx {
                        re: q[0] * sum.re - q[1] * sum.im - a * x.re,
                        im: q[0] * sum.im + q[1] * sum.re - a * x.im,
                    };
                    input.copy_within(1..d, 0);
                    output.copy_within(1..d, 0);
                    input[d - 1] = x;
                    output[d - 1] = y;
                    x = y;
                }
                self.side[k][n] = Cplx {
                    re: x.re * gain[n],
                    im: x.im * gain[n],
                };
            }
        }
    }

    /// `sub` and `side` become left and right between the slots `from` and `to`, with matrices
    /// that move in a line from `before` to `target`.
    fn mix(&mut self, l: &Layout, before: &Mix, target: &Mix, from: i32, to: i32) {
        let span = (to - from) as f32;
        for k in 0..l.sub {
            let b = l.parameter[k];
            // Bands of negative frequency turn the other way.
            let sign = if l.mirrored[k] { -1.0f32 } else { 1.0f32 };
            let (a11, a12, a21, a22) = (before.h11[b], before.h12[b], before.h21[b], before.h22[b]);
            let (b11, b12, b21, b22) = (target.h11[b], target.h12[b], target.h21[b], target.h22[b]);
            let mut n = from + 1;
            while n <= to {
                let x = (n - from) as f32 / span;
                let h11 = Cplx {
                    re: a11.re + x * (b11.re - a11.re),
                    im: sign * (a11.im + x * (b11.im - a11.im)),
                };
                let h12 = Cplx {
                    re: a12.re + x * (b12.re - a12.re),
                    im: sign * (a12.im + x * (b12.im - a12.im)),
                };
                let h21 = Cplx {
                    re: a21.re + x * (b21.re - a21.re),
                    im: sign * (a21.im + x * (b21.im - a21.im)),
                };
                let h22 = Cplx {
                    re: a22.re + x * (b22.re - a22.re),
                    im: sign * (a22.im + x * (b22.im - a22.im)),
                };
                let nu = n as usize;
                let s = self.sub[k][nu];
                let d = self.side[k][nu];
                self.sub[k][nu] = Cplx {
                    re: h11.re * s.re - h11.im * s.im + h21.re * d.re - h21.im * d.im,
                    im: h11.re * s.im + h11.im * s.re + h21.re * d.im + h21.im * d.re,
                };
                self.side[k][nu] = Cplx {
                    re: h12.re * s.re - h12.im * s.im + h22.re * d.re - h22.im * d.im,
                    im: h12.re * s.im + h12.im * s.re + h22.re * d.im + h22.im * d.re,
                };
                n += 1;
            }
        }
    }

    /// Back to QMF bands: the split bands of each are summed.
    fn join(&self, l: &Layout, left: &mut [Row<64>; SLOTS], right: &mut [Row<64>; SLOTS]) {
        for n in 0..SLOTS {
            (left[n], right[n]) = (Row::ZERO, Row::ZERO);
            for k in 0..l.sub {
                let qmf = l.qmf_of[k];
                for (to, x) in [
                    (&mut left[n], self.sub[k][n]),
                    (&mut right[n], self.side[k][n]),
                ] {
                    to.re[qmf] += x.re;
                    to.im[qmf] += x.im;
                }
            }
        }
    }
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
}

/// The bits, but for the sign of a zero, which the synthesis bank does not look at.
fn bits(rows: &[Row<64>]) -> Vec<u32> {
    rows.iter()
        .flat_map(|row| row.re.iter().chain(&row.im))
        .map(|x| (x + 0.0).to_bits())
        .collect()
}

/// The amplitude ratio of a level's index, by its steps in decibels.
fn level(fine: bool, index: i8) -> f32 {
    const COARSE: [i32; 8] = [0, 2, 4, 7, 10, 14, 18, 25];
    const FINE: [i32; 16] = [0, 2, 4, 6, 8, 10, 13, 16, 19, 22, 25, 30, 35, 40, 45, 50];
    let steps: &[i32] = if fine { &FINE } else { &COARSE };
    let step = steps[index.unsigned_abs() as usize] * index.signum() as i32;
    10.0f64.powf(step as f64 / 20.0) as f32
}

impl ParametricStereo {
    /// The mixing matrices of one envelope, computed for each band anew.
    fn plain_matrices(&mut self, f: &Frame, l: &Layout, v: &Envelope, m: &mut Mix) {
        for b in 0..l.bands {
            let c = level(f.fine_levels, v.iid[b]) as f64;
            let mut rho = COHERENCE[v.icc[b] as usize];
            let (h11, h12, h21, h22);
            if !f.mixing_b {
                let c1 = (2.0 / (1.0 + c * c)).sqrt();
                let c2 = c * c1;
                let alpha = 0.5 * rho.acos();
                let beta = alpha * (c1 - c2) / 2.0f64.sqrt();
                h11 = c2 * (beta + alpha).cos();
                h12 = c1 * (beta - alpha).cos();
                h21 = c2 * (beta + alpha).sin();
                h22 = c1 * (beta - alpha).sin();
            } else {
                rho = if rho < 0.05 { 0.05 } else { rho };
                let alpha = 0.5 * (2.0 * c * rho).atan2(c * c - 1.0);
                let spread = c + 1.0 / c;
                let inner = 1.0 + (4.0 * rho * rho - 4.0) / (spread * spread);
                let mu = (if 0.0 < inner { inner } else { 0.0 }).sqrt();
                let gamma = ((1.0 - mu) / (1.0 + mu)).sqrt().atan();
                h11 = 2.0f64.sqrt() * alpha.cos() * gamma.cos();
                h12 = 2.0f64.sqrt() * alpha.sin() * gamma.cos();
                h21 = -2.0f64.sqrt() * alpha.sin() * gamma.sin();
                h22 = 2.0f64.sqrt() * alpha.cos() * gamma.sin();
            }
            m.h11[b] = Cplx {
                re: h11 as f32,
                im: 0.0,
            };
            m.h12[b] = Cplx {
                re: h12 as f32,
                im: 0.0,
            };
            m.h21[b] = Cplx {
                re: h21 as f32,
                im: 0.0,
            };
            m.h22[b] = Cplx {
                re: h22 as f32,
                im: 0.0,
            };
            if b >= l.phase_bands {
                continue;
            }
            // The phases, smoothed over this envelope and the two before it, turn the left and
            // the right channel. A stream without phases has them at zero.
            let ipd_angle = PI / 4.0 * v.ipd[b] as f64;
            let opd_angle = PI / 4.0 * v.opd[b] as f64;
            let ipd_now = Cplx {
                re: ipd_angle.cos() as f32,
                im: ipd_angle.sin() as f32,
            };
            let opd_now = Cplx {
                re: opd_angle.cos() as f32,
                im: opd_angle.sin() as f32,
            };
            let ib = &self.ipd_before;
            let ob = &self.opd_before;
            let ipd = (0.25 * ib[0][b].im as f64 + 0.5 * ib[1][b].im as f64 + ipd_now.im as f64)
                .atan2(0.25 * ib[0][b].re as f64 + 0.5 * ib[1][b].re as f64 + ipd_now.re as f64);
            let opd = (0.25 * ob[0][b].im as f64 + 0.5 * ob[1][b].im as f64 + opd_now.im as f64)
                .atan2(0.25 * ob[0][b].re as f64 + 0.5 * ob[1][b].re as f64 + opd_now.re as f64);
            self.ipd_before[0][b] = self.ipd_before[1][b];
            self.ipd_before[1][b] = ipd_now;
            self.opd_before[0][b] = self.opd_before[1][b];
            self.opd_before[1][b] = opd_now;
            let left_re = opd.cos() as f32;
            let left_im = opd.sin() as f32;
            let right_re = (opd - ipd).cos() as f32;
            let right_im = (opd - ipd).sin() as f32;
            m.h11[b] = Cplx {
                re: m.h11[b].re * left_re,
                im: m.h11[b].re * left_im,
            };
            m.h21[b] = Cplx {
                re: m.h21[b].re * left_re,
                im: m.h21[b].re * left_im,
            };
            m.h12[b] = Cplx {
                re: m.h12[b].re * right_re,
                im: m.h12[b].re * right_im,
            };
            m.h22[b] = Cplx {
                re: m.h22[b].re * right_re,
                im: m.h22[b].re * right_im,
            };
        }
    }
}

#[test]
fn the_matrices_of_the_tables_are_those_computed() {
    let mut r = Rng(9);
    let parts = |m: &Mix| {
        let all = [m.h11, m.h12, m.h21, m.h22];
        let zero = |x: f32| (x + 0.0).to_bits();
        all.map(|h| h.map(|x| (zero(x.re), zero(x.im))))
    };
    let mut turned = 0;
    for wide in [false, true] {
        let l = &tables().layout[wide as usize];
        let (mut fast, mut slow) = (ParametricStereo::new(), ParametricStereo::new());
        for envelope in 0..2000 {
            let f = Frame {
                wide,
                fine_levels: r.below(2) == 1,
                mixing_b: r.below(2) == 1,
                ..Frame::default()
            };
            let limit = if f.fine_levels { 15 } else { 7 };
            let mut v = Envelope::default();
            for b in 0..MAX_BANDS {
                v.iid[b] = (r.below(2 * limit + 1) as i32 - limit as i32) as i8;
                v.icc[b] = r.below(8) as i8;
                // Stretches without phases, and bands without them in between.
                if envelope % 20 < 10 && r.below(3) == 0 {
                    v.ipd[b] = r.below(8) as i8;
                    v.opd[b] = r.below(8) as i8;
                }
            }
            let (mut a, mut b) = (Mix::default(), Mix::default());
            fast.matrices(&f, l, &v, &mut a);
            slow.plain_matrices(&f, l, &v, &mut b);
            assert_eq!(parts(&a), parts(&b), "wide {wide}, envelope {envelope}");
            assert_eq!(fast.ipd_before, slow.ipd_before);
            assert_eq!(fast.opd_before, slow.opd_before);
            turned += a.has_phases() as i32;
        }
    }
    assert!(turned > 100);
}

#[test]
fn bands_side_by_side_keep_the_sound_of_single_bands() {
    let mut r = Rng(12);
    for wide in [false, true] {
        let t = tables();
        let l = &t.layout[wide as usize];
        let filters: &[HybridFilter] = if wide { &t.wide } else { &t.narrow };
        let (mut fast, mut slow) = (ParametricStereo::new(), Plain::new(l));
        fast.wide = wide;
        let (mut turned, mut damped) = (0, 0);
        // Frame after frame: each goes on from the delays the last one left.
        for frame in 0..60 {
            // A burst now and then, for the transients.
            let level = if frame % 5 != 0 { 0.001 } else { 1.0 };
            let mut mono = [Row::ZERO; SLOTS];
            let mut ahead = [Row::ZERO; HYBRID_DELAY];
            for x in mono
                .iter_mut()
                .flat_map(|row| row.re.iter_mut().chain(&mut row.im))
                .chain(
                    ahead
                        .iter_mut()
                        .flat_map(|row| row.re.iter_mut().chain(&mut row.im)),
                )
            {
                *x = level * r.value(30, 16);
            }
            // Sound up to any band, for the bands that are left out.
            let end = if frame % 4 == 0 { 64 } else { r.below(65) };
            for row in &mut mono {
                row.re[end..].fill(0.0);
                row.im[end..].fill(-0.0);
            }
            // One to five envelopes that end anywhere, with and without phases.
            let mut f = Frame {
                wide,
                fine_levels: r.below(2) == 1,
                mixing_b: r.below(2) == 1,
                envelopes: 1 + r.below(MAX_ENVELOPES),
                ..Frame::default()
            };
            let mut to = 0;
            for e in 0..f.envelopes {
                f.border[e] = to + r.below(6) as i32;
                to = f.border[e] + 1;
            }
            f.border[f.envelopes - 1] = SLOTS as i32 - 1;
            let limit = if f.fine_levels { 15 } else { 7 };
            let phases = frame % 3 == 0;
            for v in &mut f.envelope {
                for b in 0..l.bands {
                    v.iid[b] = (r.below(2 * limit + 1) as i32 - limit as i32) as i8;
                    v.icc[b] = r.below(8) as i8;
                    if phases {
                        v.ipd[b] = r.below(8) as i8;
                        v.opd[b] = r.below(8) as i8;
                    }
                }
            }
            fast.frame = f;
            fast.fresh = true;

            slow.split(filters, wide, l, &mono, &ahead);
            slow.decorrelate(l);
            // The matrices are not what is tested: they come from a copy of the state.
            let mut state = ParametricStereo::new();
            state.mix = fast.mix;
            state.ipd_before = fast.ipd_before;
            state.opd_before = fast.opd_before;
            let mut from = -1;
            for e in 0..f.envelopes {
                let mut target = Mix::default();
                state.matrices(&f, l, &f.envelope[e], &mut target);
                turned += (state.mix.has_phases() || target.has_phases()) as i32;
                slow.mix(l, &state.mix, &target, from, f.border[e]);
                state.mix = target;
                from = f.border[e];
            }
            let mut want = [Row::ZERO; SLOTS];
            let mut want_right = [Row::ZERO; SLOTS];
            slow.join(l, &mut want, &mut want_right);
            damped += (0..l.bands)
                .filter(|&b| 1.5 * slow.smooth_diff[b] > slow.smooth[b])
                .count();

            let mut right = [Row {
                re: [5.0; 64],
                im: [5.0; 64],
            }; SLOTS];
            fast.process(&mut mono, &ahead, &mut right);
            assert!(
                bits(&mono) == bits(&want),
                "wide {wide}, frame {frame}: left"
            );
            assert!(
                bits(&right) == bits(&want_right),
                "wide {wide}, frame {frame}: right"
            );
        }
        assert!(turned > 10 && damped > 10, "{turned} {damped}");
    }
}

/// Where the processor has wider registers, the tests above are of the code for those.
#[test]
fn the_stereo_keeps_its_bits_with_four_lanes_too() {
    crate::wide::narrow(|| {
        bands_side_by_side_keep_the_sound_of_single_bands();
    });
}
