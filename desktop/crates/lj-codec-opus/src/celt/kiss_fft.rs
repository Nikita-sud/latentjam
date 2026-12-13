// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/kiss_fft.c, celt/kiss_fft.h, celt/_kiss_fft_guts.h,
// Copyright (c) 2003-2004 Mark Borgerding, Copyright (c) 2005-2007 Xiph.Org Foundation,
// Copyright (c) 2008 Gregory Maxwell, BSD 3-Clause (see COPYING.libopus).

//! The mixed-radix complex FFT (float build) used by the inverse MDCT. Works in place on an
//! interleaved `[re, im, re, im, ...]` slice.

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

#[inline(always)]
fn ld(f: &[f32], k: usize) -> Cpx {
    Cpx {
        r: f[2 * k],
        i: f[2 * k + 1],
    }
}

#[inline(always)]
fn st(f: &mut [f32], k: usize, c: Cpx) {
    f[2 * k] = c.r;
    f[2 * k + 1] = c.i;
}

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

fn kf_bfly2(f: &mut [f32], n: usize) {
    let tw: f32 = 0.7071067812;
    let mut base = 0usize;
    for _ in 0..n {
        let f2 = base + 4;
        let t = ld(f, f2);
        let a = ld(f, base);
        st(f, f2, csub(a, t));
        st(f, base, cadd(a, t));

        let x = ld(f, f2 + 1);
        let t = Cpx {
            r: (x.r + x.i) * tw,
            i: (x.i - x.r) * tw,
        };
        let a = ld(f, base + 1);
        st(f, f2 + 1, csub(a, t));
        st(f, base + 1, cadd(a, t));

        let x = ld(f, f2 + 2);
        let t = Cpx { r: x.i, i: -x.r };
        let a = ld(f, base + 2);
        st(f, f2 + 2, csub(a, t));
        st(f, base + 2, cadd(a, t));

        let x = ld(f, f2 + 3);
        let t = Cpx {
            r: (x.i - x.r) * tw,
            i: (-(x.i + x.r)) * tw,
        };
        let a = ld(f, base + 3);
        st(f, f2 + 3, csub(a, t));
        st(f, base + 3, cadd(a, t));
        base += 8;
    }
}

fn kf_bfly4(f: &mut [f32], fstride: usize, m: usize, n: usize, mm: usize) {
    let tw = &FFT_TWIDDLES;
    if m == 1 {
        let mut b = 0usize;
        for _ in 0..n {
            let f0 = ld(f, b);
            let f1 = ld(f, b + 1);
            let f2 = ld(f, b + 2);
            let f3 = ld(f, b + 3);
            let scratch0 = csub(f0, f2);
            let f0 = cadd(f0, f2);
            let mut scratch1 = cadd(f1, f3);
            st(f, b + 2, csub(f0, scratch1));
            st(f, b, cadd(f0, scratch1));
            scratch1 = csub(f1, f3);
            st(
                f,
                b + 1,
                Cpx {
                    r: scratch0.r + scratch1.i,
                    i: scratch0.i - scratch1.r,
                },
            );
            st(
                f,
                b + 3,
                Cpx {
                    r: scratch0.r - scratch1.i,
                    i: scratch0.i + scratch1.r,
                },
            );
            b += 4;
        }
    } else {
        let m2 = 2 * m;
        let m3 = 3 * m;
        for i in 0..n {
            let mut b = i * mm;
            let (mut t1, mut t2, mut t3) = (0usize, 0usize, 0usize);
            for _ in 0..m {
                let s0 = cmul(ld(f, b + m), tw[t1]);
                let s1 = cmul(ld(f, b + m2), tw[t2]);
                let s2 = cmul(ld(f, b + m3), tw[t3]);
                let mut fo = ld(f, b);
                let s5 = csub(fo, s1);
                fo = cadd(fo, s1);
                let s3 = cadd(s0, s2);
                let s4 = csub(s0, s2);
                st(f, b + m2, csub(fo, s3));
                t1 += fstride;
                t2 += fstride * 2;
                t3 += fstride * 3;
                st(f, b, cadd(fo, s3));
                st(
                    f,
                    b + m,
                    Cpx {
                        r: s5.r + s4.i,
                        i: s5.i - s4.r,
                    },
                );
                st(
                    f,
                    b + m3,
                    Cpx {
                        r: s5.r - s4.i,
                        i: s5.i + s4.r,
                    },
                );
                b += 1;
            }
        }
    }
}

fn kf_bfly3(f: &mut [f32], fstride: usize, m: usize, n: usize, mm: usize) {
    let tw = &FFT_TWIDDLES;
    let m2 = 2 * m;
    let epi3 = tw[fstride * m];
    for i in 0..n {
        let mut b = i * mm;
        let (mut t1, mut t2) = (0usize, 0usize);
        for _ in 0..m {
            let s1 = cmul(ld(f, b + m), tw[t1]);
            let s2 = cmul(ld(f, b + m2), tw[t2]);
            let s3 = cadd(s1, s2);
            let mut s0 = csub(s1, s2);
            t1 += fstride;
            t2 += fstride * 2;
            let fo = ld(f, b);
            let fm = Cpx {
                r: fo.r - s3.r * 0.5,
                i: fo.i - s3.i * 0.5,
            };
            s0.r *= epi3.i;
            s0.i *= epi3.i;
            st(f, b, cadd(fo, s3));
            st(
                f,
                b + m2,
                Cpx {
                    r: fm.r + s0.i,
                    i: fm.i - s0.r,
                },
            );
            st(
                f,
                b + m,
                Cpx {
                    r: fm.r - s0.i,
                    i: fm.i + s0.r,
                },
            );
            b += 1;
        }
    }
}

fn kf_bfly5(f: &mut [f32], fstride: usize, m: usize, n: usize, mm: usize) {
    let tw = &FFT_TWIDDLES;
    let ya = tw[fstride * m];
    let yb = tw[fstride * 2 * m];
    for i in 0..n {
        let b = i * mm;
        for u in 0..m {
            let i0 = b + u;
            let (i1, i2, i3, i4) = (i0 + m, i0 + 2 * m, i0 + 3 * m, i0 + 4 * m);
            let s0 = ld(f, i0);
            let s1 = cmul(ld(f, i1), tw[u * fstride]);
            let s2 = cmul(ld(f, i2), tw[2 * u * fstride]);
            let s3 = cmul(ld(f, i3), tw[3 * u * fstride]);
            let s4 = cmul(ld(f, i4), tw[4 * u * fstride]);
            let s7 = cadd(s1, s4);
            let s10 = csub(s1, s4);
            let s8 = cadd(s2, s3);
            let s9 = csub(s2, s3);
            st(
                f,
                i0,
                Cpx {
                    r: s0.r + (s7.r + s8.r),
                    i: s0.i + (s7.i + s8.i),
                },
            );
            let s5 = Cpx {
                r: s0.r + (s7.r * ya.r + s8.r * yb.r),
                i: s0.i + (s7.i * ya.r + s8.i * yb.r),
            };
            let s6 = Cpx {
                r: s10.i * ya.i + s9.i * yb.i,
                i: -(s10.r * ya.i + s9.r * yb.i),
            };
            st(f, i1, csub(s5, s6));
            st(f, i4, cadd(s5, s6));
            let s11 = Cpx {
                r: s0.r + (s7.r * yb.r + s8.r * ya.r),
                i: s0.i + (s7.i * yb.r + s8.i * ya.r),
            };
            let s12 = Cpx {
                r: s9.i * ya.i - s10.i * yb.i,
                i: s10.r * yb.i - s9.r * ya.i,
            };
            st(f, i2, cadd(s11, s12));
            st(f, i3, csub(s11, s12));
        }
    }
}

/// `opus_fft_impl`: in-place FFT of `st.nfft` complex values in `fout` (already bit-reversed).
pub fn opus_fft_impl(st: &FftState, fout: &mut [f32]) {
    let shift = if st.shift > 0 { st.shift as usize } else { 0 };
    let mut fstride = [0usize; 9];
    fstride[0] = 1;
    let mut l = 0usize;
    loop {
        let p = st.factors[2 * l] as usize;
        let m = st.factors[2 * l + 1] as usize;
        fstride[l + 1] = fstride[l] * p;
        l += 1;
        if m == 1 {
            break;
        }
    }
    let mut m = st.factors[2 * l - 1] as usize;
    for i in (0..l).rev() {
        let m2 = if i != 0 {
            st.factors[2 * i - 1] as usize
        } else {
            1
        };
        match st.factors[2 * i] {
            2 => kf_bfly2(fout, fstride[i]),
            4 => kf_bfly4(fout, fstride[i] << shift, m, fstride[i], m2),
            3 => kf_bfly3(fout, fstride[i] << shift, m, fstride[i], m2),
            5 => kf_bfly5(fout, fstride[i] << shift, m, fstride[i], m2),
            _ => {}
        }
        m = m2;
    }
}
