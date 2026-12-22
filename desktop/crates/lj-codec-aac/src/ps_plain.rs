// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The decorrelator slot by slot, as it was ported from the phone decoder: the form that takes
//! link after link over the whole frame must give the same bits.

use super::*;

impl ParametricStereo {
    /// The decorrelated copy of `sub` into `side`, 8.6.4.5: all-pass chains, attenuated where a
    /// transient is.
    fn plain_decorrelate(&mut self, l: &Layout, w: usize) {
        const LINK_GAIN: [f32; LINKS] = [0.65143905753106, 0.56471812200776, 0.48954165955695];
        const LINK_DELAY: [usize; LINKS] = [3, 4, 5];
        let t = tables();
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
            let decay = t.decay[w][k];
            let entry_phase = t.entry_phase[w][k];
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
                    let q = t.link_phase[w][k][m];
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

#[test]
fn link_after_link_keeps_the_bits_of_slot_after_slot() {
    let mut r = Rng(12);
    for w in 0..2 {
        let l = &tables().layout[w];
        let (mut fast, mut slow) = (ParametricStereo::new(), ParametricStereo::new());
        // Frame after frame: each goes on from the delays the last one left.
        for frame in 0..40 {
            for (a, b) in fast.sub.iter_mut().zip(slow.sub.iter_mut()) {
                for (a, b) in a.iter_mut().zip(b) {
                    // A burst now and then, for the transients.
                    let quiet = frame % 5 != 0;
                    *a = r.cplx();
                    if quiet {
                        a.re *= 0.001;
                        a.im *= 0.001;
                    }
                    *b = *a;
                }
            }
            fast.decorrelate(l, w);
            slow.plain_decorrelate(l, w);
            let bits = |rows: &[Cplx]| -> Vec<(u32, u32)> {
                rows.iter()
                    .map(|x| (x.re.to_bits(), x.im.to_bits()))
                    .collect()
            };
            for (k, (a, b)) in fast.side.iter().zip(slow.side.iter()).enumerate() {
                assert_eq!(bits(a), bits(b), "layout {w}, frame {frame}, band {k}");
            }
            assert_eq!(
                bits(fast.link_out.as_flattened().as_flattened()),
                bits(slow.link_out.as_flattened().as_flattened())
            );
            assert_eq!(
                bits(fast.delay.as_flattened()),
                bits(slow.delay.as_flattened())
            );
        }
    }
}
