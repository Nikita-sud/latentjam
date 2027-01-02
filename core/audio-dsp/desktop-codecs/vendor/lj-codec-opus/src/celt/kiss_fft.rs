// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/kiss_fft.c, celt/kiss_fft.h, celt/_kiss_fft_guts.h,
// Copyright (c) 2003-2004 Mark Borgerding, Copyright (c) 2005-2007 Xiph.Org Foundation,
// Copyright (c) 2008 Gregory Maxwell, BSD 3-Clause (see COPYING.libopus).

//! The mixed-radix complex FFT (float build) used by the inverse MDCT. Works in place on an
//! interleaved `[re, im, re, im, ...]` slice.

use std::sync::OnceLock;

use super::tables::{FFT_BITREV120, FFT_BITREV240, FFT_BITREV480, FFT_BITREV60, FFT_TWIDDLES};

/// `kiss_twiddle_cpx` / `kiss_fft_cpx` (float).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cpx {
    pub r: f32,
    pub i: f32,
}

/// `kiss_fft_state` of the static mode.
pub struct FftState {
    pub nfft: usize,
    pub shift: i32,
    pub factors: [i16; 16],
    pub bitrev: &'static [i16],
}

pub static FFT_STATES: [FftState; 4] = [
    FftState {
        nfft: 480,
        shift: -1,
        factors: [5, 96, 3, 32, 4, 8, 2, 4, 4, 1, 0, 0, 0, 0, 0, 0],
        bitrev: &FFT_BITREV480,
    },
    FftState {
        nfft: 240,
        shift: 1,
        factors: [5, 48, 3, 16, 4, 4, 4, 1, 0, 0, 0, 0, 0, 0, 0, 0],
        bitrev: &FFT_BITREV240,
    },
    FftState {
        nfft: 120,
        shift: 2,
        factors: [5, 24, 3, 8, 2, 4, 4, 1, 0, 0, 0, 0, 0, 0, 0, 0],
        bitrev: &FFT_BITREV120,
    },
    FftState {
        nfft: 60,
        shift: 3,
        factors: [5, 12, 3, 4, 4, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        bitrev: &FFT_BITREV60,
    },
];

/// An FFT of `nfft` values with real and imaginary parts apart, forward (e^-i), not scaled.
///
/// The reference reorders its input first; then a radix-4 stage on neighbours, for 480 and 120
/// a radix-2 stage at a distance of 4, and radix-4, -3 and -5 stages at growing distances. Here
/// the first one or two stages, whose butterflies differ in where they lie but not in their
/// factors, run on the input as it comes, where the values that are to be neighbours lie a
/// quarter of the array apart: the same operations on the same values, so the same bits, in runs
/// as long as a quarter (or an eighth) of the array. The other stages run after the reordering,
/// where the butterflies of a group are neighbours.
pub struct Fft {
    nfft: usize,
    bitrev: &'static [i16],
    /// The second stage is the radix-2 one.
    pairs: bool,
    stages: Vec<Stage>,
}

/// A stage of radix 3, 4 or 5 whose groups hold `m` butterflies.
struct Stage {
    radix: usize,
    m: usize,
    /// For inputs 1 to `radix` - 1: their `m` factors, real parts then imaginary parts.
    twiddles: Vec<f32>,
    /// `epi3`, or `ya` and `yb`.
    roots: [Cpx; 2],
}

/// The FFT behind the inverse MDCT at `shift` (480, 240, 120 or 60 values).
pub fn fft(shift: usize) -> &'static Fft {
    static FFTS: OnceLock<[Fft; 4]> = OnceLock::new();
    &FFTS.get_or_init(|| std::array::from_fn(|i| Fft::new(&FFT_STATES[i])))[shift]
}

impl Fft {
    fn new(state: &FftState) -> Self {
        let shift = state.shift.max(0) as usize;
        let mut stages = Vec::new();
        let mut pairs = false;
        let mut fstride = 1usize;
        for f in state.factors.as_chunks::<2>().0 {
            let (radix, m) = (f[0] as usize, f[1] as usize);
            if m == 1 {
                break; // the first radix-4 stage
            }
            if radix == 2 {
                pairs = true;
            } else {
                let step = fstride << shift;
                let mut twiddles = Vec::with_capacity(2 * m * (radix - 1));
                for j in 1..radix {
                    twiddles.extend((0..m).map(|k| FFT_TWIDDLES[j * k * step].r));
                    twiddles.extend((0..m).map(|k| FFT_TWIDDLES[j * k * step].i));
                }
                let root = |j: usize| {
                    if radix == 4 {
                        Cpx::default()
                    } else {
                        FFT_TWIDDLES[j * step * m]
                    }
                };
                stages.push(Stage {
                    radix,
                    m,
                    twiddles,
                    roots: [root(1), root(2)],
                });
            }
            fstride *= radix;
        }
        stages.reverse();
        Fft {
            nfft: state.nfft,
            bitrev: state.bitrev,
            pairs,
            stages,
        }
    }

    /// Transforms `re`/`im`, which it uses up, into `out_re`/`out_im`; all `nfft` long.
    pub fn run(&self, re: &mut [f32], im: &mut [f32], out_re: &mut [f32], out_im: &mut [f32]) {
        let n = self.nfft;
        let (re, im) = (&mut re[..n], &mut im[..n]);
        let (out_re, out_im) = (&mut out_re[..n], &mut out_im[..n]);
        {
            let (a, rest) = re.split_at_mut(n / 4);
            let (b, rest) = rest.split_at_mut(n / 4);
            let (c, d) = rest.split_at_mut(n / 4);
            let (ai, rest) = im.split_at_mut(n / 4);
            let (bi, rest) = rest.split_at_mut(n / 4);
            let (ci, di) = rest.split_at_mut(n / 4);
            first_radix4(a, b, c, d, ai, bi, ci, di);
        }
        if self.pairs {
            for (j, (re, im)) in re
                .chunks_exact_mut(n / 4)
                .zip(im.chunks_exact_mut(n / 4))
                .enumerate()
            {
                let (a, b) = re.split_at_mut(n / 8);
                let (ai, bi) = im.split_at_mut(n / 8);
                second_radix2(j, a, b, ai, bi);
            }
        }
        for ((&to, &r), &i) in self.bitrev.iter().zip(&*re).zip(&*im) {
            out_re[to as usize] = r;
            out_im[to as usize] = i;
        }
        for s in &self.stages {
            let m = s.m;
            for (re, im) in out_re
                .chunks_exact_mut(s.radix * m)
                .zip(out_im.chunks_exact_mut(s.radix * m))
            {
                let (r0, r) = re.split_at_mut(m);
                let (r1, r) = r.split_at_mut(m);
                let (i0, i) = im.split_at_mut(m);
                let (i1, i) = i.split_at_mut(m);
                match s.radix {
                    3 => radix3(r0, r1, r, i0, i1, i, &s.twiddles, s.roots[0]),
                    4 => {
                        let (r2, r3) = r.split_at_mut(m);
                        let (i2, i3) = i.split_at_mut(m);
                        radix4(r0, r1, r2, r3, i0, i1, i2, i3, &s.twiddles);
                    }
                    _ => {
                        let (r2, r) = r.split_at_mut(m);
                        let (r3, r4) = r.split_at_mut(m);
                        let (i2, i) = i.split_at_mut(m);
                        let (i3, i4) = i.split_at_mut(m);
                        radix5(r0, r1, r2, r3, r4, i0, i1, i2, i3, i4, &s.twiddles, s.roots);
                    }
                }
            }
        }
    }
}

// The stages are functions of their own, with every slice an argument of its own, so that the
// compiler knows the slices to be apart from each other; they cut them to one length first. With
// neither overlap nor bounds to check it makes vector loops of them. In each, the operations are
// those of the reference's kf_bfly2 to kf_bfly5, in their order.

#[inline(always)]
fn cmul(a: Cpx, b: Cpx) -> Cpx {
    Cpx {
        r: a.r * b.r - a.i * b.i,
        i: a.r * b.i + a.i * b.r,
    }
}

#[inline(always)]
fn cadd(a: Cpx, b: Cpx) -> Cpx {
    Cpx {
        r: a.r + b.r,
        i: a.i + b.i,
    }
}

#[inline(always)]
fn csub(a: Cpx, b: Cpx) -> Cpx {
    Cpx {
        r: a.r - b.r,
        i: a.i - b.i,
    }
}

lj_codecs::widest! {
    /// `kf_bfly4` for m == 1.
    #[inline(never)]
    fn first_radix4(a: &mut [f32], b: &mut [f32], c: &mut [f32], d: &mut [f32], ai: &mut [f32], bi: &mut [f32], ci: &mut [f32], di: &mut [f32]) = first_radix4_any
}

#[inline(always)]
fn first_radix4_any(
    a: &mut [f32],
    b: &mut [f32],
    c: &mut [f32],
    d: &mut [f32],
    ai: &mut [f32],
    bi: &mut [f32],
    ci: &mut [f32],
    di: &mut [f32],
) {
    let n = a.len();
    let (b, c, d) = (&mut b[..n], &mut c[..n], &mut d[..n]);
    let (ai, bi, ci, di) = (&mut ai[..n], &mut bi[..n], &mut ci[..n], &mut di[..n]);
    for k in 0..n {
        let f0 = Cpx { r: a[k], i: ai[k] };
        let f1 = Cpx { r: b[k], i: bi[k] };
        let f2 = Cpx { r: c[k], i: ci[k] };
        let f3 = Cpx { r: d[k], i: di[k] };
        let s0 = csub(f0, f2);
        let f0 = cadd(f0, f2);
        let s1 = cadd(f1, f3);
        let f2 = csub(f0, s1);
        let f0 = cadd(f0, s1);
        let s1 = csub(f1, f3);
        (a[k], ai[k]) = (f0.r, f0.i);
        (b[k], bi[k]) = (s0.r + s1.i, s0.i - s1.r);
        (c[k], ci[k]) = (f2.r, f2.i);
        (d[k], di[k]) = (s0.r - s1.i, s0.i + s1.r);
    }
}

lj_codecs::widest! {
    /// `kf_bfly2`: the butterflies of factor `j` (e^(-i pi j / 4)).
    #[inline(never)]
    fn second_radix2(j: usize, a: &mut [f32], b: &mut [f32], ai: &mut [f32], bi: &mut [f32]) = second_radix2_any
}

#[inline(always)]
fn second_radix2_any(j: usize, a: &mut [f32], b: &mut [f32], ai: &mut [f32], bi: &mut [f32]) {
    let n = a.len();
    let (b, ai, bi) = (&mut b[..n], &mut ai[..n], &mut bi[..n]);
    let tw: f32 = 0.7071067812;
    // One loop per factor: `turn` is known in each.
    macro_rules! pass {
        ($turn:expr) => {
            for k in 0..n {
                let x = Cpx { r: b[k], i: bi[k] };
                let t: Cpx = $turn(x);
                let f = Cpx { r: a[k], i: ai[k] };
                let (lo, hi) = (cadd(f, t), csub(f, t));
                (a[k], ai[k]) = (lo.r, lo.i);
                (b[k], bi[k]) = (hi.r, hi.i);
            }
        };
    }
    match j {
        0 => pass!(|x: Cpx| x),
        1 => pass!(|x: Cpx| Cpx {
            r: (x.r + x.i) * tw,
            i: (x.i - x.r) * tw,
        }),
        2 => pass!(|x: Cpx| Cpx { r: x.i, i: -x.r }),
        _ => pass!(|x: Cpx| Cpx {
            r: (x.i - x.r) * tw,
            i: (-(x.i + x.r)) * tw,
        }),
    }
}

lj_codecs::widest! {
    /// `kf_bfly3`
    #[inline(never)]
    fn radix3(r0: &mut [f32], r1: &mut [f32], r2: &mut [f32], i0: &mut [f32], i1: &mut [f32], i2: &mut [f32], tw: &[f32], epi3: Cpx) = radix3_any
}

#[inline(always)]
fn radix3_any(
    r0: &mut [f32],
    r1: &mut [f32],
    r2: &mut [f32],
    i0: &mut [f32],
    i1: &mut [f32],
    i2: &mut [f32],
    tw: &[f32],
    epi3: Cpx,
) {
    let m = r0.len();
    let (r1, r2) = (&mut r1[..m], &mut r2[..m]);
    let (i0, i1, i2) = (&mut i0[..m], &mut i1[..m], &mut i2[..m]);
    let (t1, t2) = tw[..4 * m].split_at(2 * m);
    let (t1r, t1i) = t1.split_at(m);
    let (t2r, t2i) = t2.split_at(m);
    for k in 0..m {
        let tw1 = Cpx {
            r: t1r[k],
            i: t1i[k],
        };
        let tw2 = Cpx {
            r: t2r[k],
            i: t2i[k],
        };
        let s1 = cmul(Cpx { r: r1[k], i: i1[k] }, tw1);
        let s2 = cmul(Cpx { r: r2[k], i: i2[k] }, tw2);
        let s3 = cadd(s1, s2);
        let mut s0 = csub(s1, s2);
        let f0 = Cpx { r: r0[k], i: i0[k] };
        let fm = Cpx {
            r: f0.r - s3.r * 0.5,
            i: f0.i - s3.i * 0.5,
        };
        s0.r *= epi3.i;
        s0.i *= epi3.i;
        (r0[k], i0[k]) = (f0.r + s3.r, f0.i + s3.i);
        (r2[k], i2[k]) = (fm.r + s0.i, fm.i - s0.r);
        (r1[k], i1[k]) = (fm.r - s0.i, fm.i + s0.r);
    }
}

lj_codecs::widest! {
    /// `kf_bfly4` for m > 1.
    #[inline(never)]
    fn radix4(r0: &mut [f32], r1: &mut [f32], r2: &mut [f32], r3: &mut [f32], i0: &mut [f32], i1: &mut [f32], i2: &mut [f32], i3: &mut [f32], tw: &[f32]) = radix4_any
}

#[inline(always)]
fn radix4_any(
    r0: &mut [f32],
    r1: &mut [f32],
    r2: &mut [f32],
    r3: &mut [f32],
    i0: &mut [f32],
    i1: &mut [f32],
    i2: &mut [f32],
    i3: &mut [f32],
    tw: &[f32],
) {
    let m = r0.len();
    let (r1, r2, r3) = (&mut r1[..m], &mut r2[..m], &mut r3[..m]);
    let (i0, i1, i2, i3) = (&mut i0[..m], &mut i1[..m], &mut i2[..m], &mut i3[..m]);
    let tw = &tw[..6 * m];
    let (t1r, t1i) = (&tw[..m], &tw[m..2 * m]);
    let (t2r, t2i) = (&tw[2 * m..3 * m], &tw[3 * m..4 * m]);
    let (t3r, t3i) = (&tw[4 * m..5 * m], &tw[5 * m..6 * m]);
    for k in 0..m {
        let tw1 = Cpx {
            r: t1r[k],
            i: t1i[k],
        };
        let tw2 = Cpx {
            r: t2r[k],
            i: t2i[k],
        };
        let tw3 = Cpx {
            r: t3r[k],
            i: t3i[k],
        };
        let s0 = cmul(Cpx { r: r1[k], i: i1[k] }, tw1);
        let s1 = cmul(Cpx { r: r2[k], i: i2[k] }, tw2);
        let s2 = cmul(Cpx { r: r3[k], i: i3[k] }, tw3);
        let f0 = Cpx { r: r0[k], i: i0[k] };
        let s5 = csub(f0, s1);
        let f0 = cadd(f0, s1);
        let s3 = cadd(s0, s2);
        let s4 = csub(s0, s2);
        (r2[k], i2[k]) = (f0.r - s3.r, f0.i - s3.i);
        (r0[k], i0[k]) = (f0.r + s3.r, f0.i + s3.i);
        (r1[k], i1[k]) = (s5.r + s4.i, s5.i - s4.r);
        (r3[k], i3[k]) = (s5.r - s4.i, s5.i + s4.r);
    }
}

lj_codecs::widest! {
    /// `kf_bfly5`
    #[inline(never)]
    fn radix5(r0: &mut [f32], r1: &mut [f32], r2: &mut [f32], r3: &mut [f32], r4: &mut [f32], i0: &mut [f32], i1: &mut [f32], i2: &mut [f32], i3: &mut [f32], i4: &mut [f32], tw: &[f32], f: [Cpx; 2]) = radix5_any
}

#[inline(always)]
fn radix5_any(
    r0: &mut [f32],
    r1: &mut [f32],
    r2: &mut [f32],
    r3: &mut [f32],
    r4: &mut [f32],
    i0: &mut [f32],
    i1: &mut [f32],
    i2: &mut [f32],
    i3: &mut [f32],
    i4: &mut [f32],
    tw: &[f32],
    f: [Cpx; 2],
) {
    let [ya, yb] = f;
    let m = r0.len();
    let (r1, r2, r3, r4) = (&mut r1[..m], &mut r2[..m], &mut r3[..m], &mut r4[..m]);
    let (i0, i1, i2) = (&mut i0[..m], &mut i1[..m], &mut i2[..m]);
    let (i3, i4) = (&mut i3[..m], &mut i4[..m]);
    let tw = &tw[..8 * m];
    let (t1r, t1i) = (&tw[..m], &tw[m..2 * m]);
    let (t2r, t2i) = (&tw[2 * m..3 * m], &tw[3 * m..4 * m]);
    let (t3r, t3i) = (&tw[4 * m..5 * m], &tw[5 * m..6 * m]);
    let (t4r, t4i) = (&tw[6 * m..7 * m], &tw[7 * m..8 * m]);
    for k in 0..m {
        let t = |r: &[f32], i: &[f32]| Cpx { r: r[k], i: i[k] };
        let s0 = Cpx { r: r0[k], i: i0[k] };
        let s1 = cmul(Cpx { r: r1[k], i: i1[k] }, t(t1r, t1i));
        let s2 = cmul(Cpx { r: r2[k], i: i2[k] }, t(t2r, t2i));
        let s3 = cmul(Cpx { r: r3[k], i: i3[k] }, t(t3r, t3i));
        let s4 = cmul(Cpx { r: r4[k], i: i4[k] }, t(t4r, t4i));
        let s7 = cadd(s1, s4);
        let s10 = csub(s1, s4);
        let s8 = cadd(s2, s3);
        let s9 = csub(s2, s3);
        (r0[k], i0[k]) = (s0.r + (s7.r + s8.r), s0.i + (s7.i + s8.i));
        let s5 = Cpx {
            r: s0.r + (s7.r * ya.r + s8.r * yb.r),
            i: s0.i + (s7.i * ya.r + s8.i * yb.r),
        };
        let s6 = Cpx {
            r: s10.i * ya.i + s9.i * yb.i,
            i: -(s10.r * ya.i + s9.r * yb.i),
        };
        (r1[k], i1[k]) = (s5.r - s6.r, s5.i - s6.i);
        (r4[k], i4[k]) = (s5.r + s6.r, s5.i + s6.i);
        let s11 = Cpx {
            r: s0.r + (s7.r * yb.r + s8.r * ya.r),
            i: s0.i + (s7.i * yb.r + s8.i * ya.r),
        };
        let s12 = Cpx {
            r: s9.i * ya.i - s10.i * yb.i,
            i: s10.r * yb.i - s9.r * ya.i,
        };
        (r2[k], i2[k]) = (s11.r + s12.r, s11.i + s12.i);
        (r3[k], i3[k]) = (s11.r - s12.r, s11.i - s12.i);
    }
}
