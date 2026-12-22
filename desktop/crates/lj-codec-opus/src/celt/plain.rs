// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/kiss_fft.c, celt/_kiss_fft_guts.h, celt/mdct.c, celt/vq.c,
// celt/cwrs.c, celt/celt.c, celt/mathops.c, Copyright (c) 2003-2004 Mark Borgerding,
// Copyright (c) 2002-2009 Xiph.Org Foundation, CSIRO, Jean-Marc Valin, Timothy B. Terriberry,
// Gregory Maxwell, BSD 3-Clause (see COPYING.libopus).

//! The reference's own loops, as they were ported line by line: what the fast forms in the other
//! modules must agree with bit for bit (see `fast_tests`).

use super::cwrs::pvq_u_row as row;
use super::kiss_fft::{Cpx, FftState, FFT_STATES};
use super::mdct::MDCT_N;
use super::tables::{FFT_TWIDDLES, MDCT_TWIDDLES960};
use super::COMBFILTER_MINPERIOD;
use crate::range::ec_ilog;

pub fn exp_rotation1(x: &mut [f32], len: usize, stride: usize, c: f32, s: f32) {
    let ms = -s;
    if len > stride {
        for i in 0..len - stride {
            let x1 = x[i];
            let x2 = x[i + stride];
            x[i + stride] = c * x2 + s * x1;
            x[i] = c * x1 + ms * x2;
        }
    }
    let start = len as isize - 2 * stride as isize - 1;
    let mut i = start;
    while i >= 0 {
        let iu = i as usize;
        let x1 = x[iu];
        let x2 = x[iu + stride];
        x[iu + stride] = c * x2 + s * x1;
        x[iu] = c * x1 + ms * x2;
        i -= 1;
    }
}

pub fn cwrsi(mut n: i32, mut k: i32, mut i: u32, y: &mut [i32]) -> f32 {
    let mut yy = 0.0f32;
    let mut yi = 0usize;
    let mut p: u32;
    let mut s: i32;
    let mut k0: i32;
    let mut val: i16;
    while n > 2 {
        let q: u32;
        if k >= n {
            let nr = n as usize;
            p = row(nr, (k + 1) as usize);
            s = -((i >= p) as i32);
            i = i.wrapping_sub(p & s as u32);
            k0 = k;
            q = row(nr, nr);
            if q > i {
                k = n;
                loop {
                    k -= 1;
                    p = row(k as usize, nr);
                    if p <= i {
                        break;
                    }
                }
            } else {
                p = row(nr, k as usize);
                while p > i {
                    k -= 1;
                    p = row(nr, k as usize);
                }
            }
            i = i.wrapping_sub(p);
            val = ((k0 - k + s) ^ s) as i16;
            y[yi] = val as i32;
            yi += 1;
            yy += (val as f32) * (val as f32);
        } else {
            let nr = n as usize;
            p = row(k as usize, nr);
            q = row((k + 1) as usize, nr);
            if p <= i && i < q {
                i = i.wrapping_sub(p);
                y[yi] = 0;
                yi += 1;
            } else {
                s = -((i >= q) as i32);
                i = i.wrapping_sub(q & s as u32);
                k0 = k;
                loop {
                    k -= 1;
                    p = row(k as usize, nr);
                    if p <= i {
                        break;
                    }
                }
                i = i.wrapping_sub(p);
                val = ((k0 - k + s) ^ s) as i16;
                y[yi] = val as i32;
                yi += 1;
                yy += (val as f32) * (val as f32);
            }
        }
        n -= 1;
    }
    // n == 2
    p = (2 * k + 1) as u32;
    s = -((i >= p) as i32);
    i = i.wrapping_sub(p & s as u32);
    k0 = k;
    k = ((i.wrapping_add(1)) >> 1) as i32;
    if k != 0 {
        i = i.wrapping_sub((2 * k - 1) as u32);
    }
    val = ((k0 - k + s) ^ s) as i16;
    y[yi] = val as i32;
    yi += 1;
    yy += (val as f32) * (val as f32);
    // n == 1
    s = -(i as i32);
    val = ((k + s) ^ s) as i16;
    y[yi] = val as i32;
    yy += (val as f32) * (val as f32);
    yy
}

#[allow(clippy::too_many_arguments)]
pub fn comb_filter(
    buf: &mut [f32],
    y: usize,
    x: usize,
    t0: i32,
    t1: i32,
    n: usize,
    g0: f32,
    g1: f32,
    tapset0: i32,
    tapset1: i32,
    window: &[f32],
    mut overlap: usize,
) {
    const GAINS: [[f32; 3]; 3] = [
        [0.3066406250, 0.2170410156, 0.1296386719],
        [0.4638671875, 0.2680664062, 0.0],
        [0.7998046875, 0.1000976562, 0.0],
    ];
    if g0 == 0.0 && g1 == 0.0 {
        if x != y {
            buf.copy_within(x..x + n, y);
        }
        return;
    }
    let t0 = t0.max(COMBFILTER_MINPERIOD) as usize;
    let t1 = t1.max(COMBFILTER_MINPERIOD) as usize;
    let ts0 = tapset0.clamp(0, 2) as usize;
    let ts1 = tapset1.clamp(0, 2) as usize;
    let g00 = g0 * GAINS[ts0][0];
    let g01 = g0 * GAINS[ts0][1];
    let g02 = g0 * GAINS[ts0][2];
    let g10 = g1 * GAINS[ts1][0];
    let g11 = g1 * GAINS[ts1][1];
    let g12 = g1 * GAINS[ts1][2];
    let mut x1 = buf[x + 1 - t1];
    let mut x2 = buf[x - t1];
    let mut x3 = buf[x - t1 - 1];
    let mut x4 = buf[x - t1 - 2];
    if g0 == g1 && t0 == t1 && tapset0 == tapset1 {
        overlap = 0;
    }
    let mut i = 0usize;
    while i < overlap {
        let x0 = buf[x + i + 2 - t1];
        let f = window[i] * window[i];
        let one_f = 1.0f32 - f;
        let v = buf[x + i]
            + (one_f * g00) * buf[x + i - t0]
            + (one_f * g01) * (buf[x + i + 1 - t0] + buf[x + i - t0 - 1])
            + (one_f * g02) * (buf[x + i + 2 - t0] + buf[x + i - t0 - 2])
            + (f * g10) * x2
            + (f * g11) * (x1 + x3)
            + (f * g12) * (x0 + x4);
        buf[y + i] = v;
        x4 = x3;
        x3 = x2;
        x2 = x1;
        x1 = x0;
        i += 1;
    }
    if g1 == 0.0 {
        if x != y {
            buf.copy_within(x + overlap..x + n, y + overlap);
        }
        return;
    }
    // comb_filter_const_c(y+i, x+i, T1, N-i, g10, g11, g12)
    let (xc, yc) = (x + i, y + i);
    let mut x4 = buf[xc - t1 - 2];
    let mut x3 = buf[xc - t1 - 1];
    let mut x2 = buf[xc - t1];
    let mut x1 = buf[xc + 1 - t1];
    for k in 0..n - i {
        let x0 = buf[xc + k + 2 - t1];
        let v = buf[xc + k] + g10 * x2 + g11 * (x1 + x3) + g12 * (x0 + x4);
        buf[yc + k] = v;
        x4 = x3;
        x3 = x2;
        x2 = x1;
        x1 = x0;
    }
}

pub fn isqrt32(mut val: u32) -> u32 {
    let mut g: u32 = 0;
    let mut bshift: i32 = (ec_ilog(val) - 1) >> 1;
    if bshift < 0 {
        return 0;
    }
    let mut b: u32 = 1u32 << bshift;
    loop {
        let t: u32 = ((g << 1).wrapping_add(b)) << bshift;
        if t <= val {
            g += b;
            val -= t;
        }
        b >>= 1;
        bshift -= 1;
        if bshift < 0 {
            break;
        }
    }
    g
}

pub fn clt_mdct_backward(
    input: &[f32],
    out: &mut [f32],
    window: &[f32],
    overlap: usize,
    shift: usize,
    stride: usize,
) {
    let mut n = MDCT_N;
    let mut trig_off = 0usize;
    for _ in 0..shift {
        n >>= 1;
        trig_off += n;
    }
    let trig = &MDCT_TWIDDLES960[trig_off..];
    let n2 = n >> 1;
    let n4 = n >> 2;
    let ho = overlap >> 1;

    // Pre-rotate, stored straight in bit-reversed order.
    {
        let bitrev = FFT_STATES[shift].bitrev;
        let yp = &mut out[ho..];
        let mut xp1 = 0usize;
        let mut xp2 = stride * (n2 - 1);
        for i in 0..n4 {
            let rev = bitrev[i] as usize;
            let yr = input[xp2] * trig[i] + input[xp1] * trig[n4 + i];
            let yi = input[xp1] * trig[i] - input[xp2] * trig[n4 + i];
            yp[2 * rev + 1] = yr;
            yp[2 * rev] = yi;
            xp1 += 2 * stride;
            xp2 = xp2.wrapping_sub(2 * stride);
        }
    }

    opus_fft_impl(&FFT_STATES[shift], &mut out[ho..ho + n2]);

    // Post-rotate and de-shuffle from both ends at once.
    {
        let y = &mut out[ho..];
        let mut p0 = 0usize;
        let mut p1 = n2 - 2;
        for i in 0..(n4 + 1) >> 1 {
            let re = y[p0 + 1];
            let im = y[p0];
            let t0 = trig[i];
            let t1 = trig[n4 + i];
            let yr = re * t0 + im * t1;
            let yi = re * t1 - im * t0;
            let re = y[p1 + 1];
            let im = y[p1];
            y[p0] = yr;
            y[p1 + 1] = yi;
            let t0 = trig[n4 - i - 1];
            let t1 = trig[n2 - i - 1];
            let yr = re * t0 + im * t1;
            let yi = re * t1 - im * t0;
            y[p1] = yr;
            y[p0 + 1] = yi;
            p0 += 2;
            p1 = p1.wrapping_sub(2);
        }
    }

    // Mirror on both sides for TDAC.
    {
        let mut xp1 = overlap.wrapping_sub(1);
        let mut yp1 = 0usize;
        let mut wp1 = 0usize;
        let mut wp2 = overlap.wrapping_sub(1);
        for _ in 0..overlap / 2 {
            let x1 = out[xp1];
            let x2 = out[yp1];
            out[yp1] = window[wp2] * x2 - window[wp1] * x1;
            out[xp1] = window[wp1] * x2 + window[wp2] * x1;
            yp1 += 1;
            xp1 = xp1.wrapping_sub(1);
            wp1 += 1;
            wp2 = wp2.wrapping_sub(1);
        }
    }
}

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

/// `bits2pulses` for a row of the pulse cache.
pub fn bits2pulses(cache: &[u8], bits: i32) -> i32 {
    let mut lo = 0;
    let mut hi = cache[0] as i32;
    let bits = bits - 1;
    for _ in 0..6 {
        let mid = (lo + hi + 1) >> 1;
        if cache[mid as usize] as i32 >= bits {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let low = if lo == 0 {
        -1
    } else {
        cache[lo as usize] as i32
    };
    if bits - low <= cache[hi as usize] as i32 - bits {
        lo
    } else {
        hi
    }
}
