// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/bands.c (decoder paths), Copyright (c) 2007-2008 CSIRO,
// Copyright (c) 2007-2009 Xiph.Org Foundation, Copyright (c) 2008-2009 Gregory Maxwell,
// BSD 3-Clause (see COPYING.libopus).

//! Band decoding: theta splits, PVQ, folding, stereo, anti-collapse and denormalisation.
//!
//! The reference passes raw pointers into one normalised-spectrum buffer (`X`, `Y`, the folding
//! history `norm`/`norm2`, the scratch band). Here they all live in one `&mut [f32]` and are
//! passed as offsets, `None` standing for a null pointer.

use super::mathops::{
    bitexact_cos, bitexact_log2tan, celt_exp2, celt_lcg_rand, celt_rsqrt, celt_sqrt, celt_sudiv,
    celt_udiv, dual_inner_prod, frac_mul16, isqrt32, max32, min32,
};
use super::rate::{
    bits2pulses, cache_row, get_pulses, pulses2bits, QTHETA_OFFSET, QTHETA_OFFSET_TWOPHASE,
};
use super::tables::{EBAND5MS, E_MEANS, LOGN400, ORDERY_TABLE};
use super::vq::{alg_unquant, renormalise_vector, SPREAD_AGGRESSIVE};
use super::NB_EBANDS;
use crate::range::{RangeDecoder, BITRES};

#[inline]
fn eb(i: usize) -> i32 {
    EBAND5MS[i] as i32
}

/// `denormalise_bands` (float build).
#[allow(clippy::too_many_arguments)]
pub fn denormalise_bands(
    x: &[f32],
    freq: &mut [f32],
    band_log_e: &[f32],
    mut start: usize,
    mut end: usize,
    m: usize,
    downsample: usize,
    silence: bool,
) {
    let n = m * 120;
    let mut bound = m * EBAND5MS[end] as usize;
    if downsample != 1 {
        bound = bound.min(n / downsample);
    }
    if silence {
        bound = 0;
        start = 0;
        end = 0;
    }
    freq[..m * EBAND5MS[start] as usize].fill(0.0);
    for i in start..end {
        let band = m * EBAND5MS[i] as usize..m * EBAND5MS[i + 1] as usize;
        let lg = band_log_e[i] + E_MEANS[i];
        let g = celt_exp2(min32(32.0f32, lg));
        for (freq, &x) in freq[band.clone()].iter_mut().zip(&x[band]) {
            *freq = x * g;
        }
    }
    for v in &mut freq[bound..n] {
        *v = 0.0;
    }
}

/// `anti_collapse` (float build).
#[allow(clippy::too_many_arguments)]
pub fn anti_collapse(
    x_: &mut [f32],
    collapse_masks: &[u8],
    lm: usize,
    c: usize,
    size: usize,
    start: usize,
    end: usize,
    log_e: &[f32],
    prev1_log_e: &[f32],
    prev2_log_e: &[f32],
    pulses: &[i32],
    mut seed: u32,
) {
    for i in start..end {
        let n0 = (eb(i + 1) - eb(i)) as usize;
        let depth = (celt_udiv((1 + pulses[i]) as u32, n0 as u32) >> lm) as i32;
        let thresh = 0.5f32 * celt_exp2(-0.125f32 * depth as f32);
        let sqrt_1 = celt_rsqrt((n0 << lm) as i32 as f32);
        for ch in 0..c {
            let mut prev1 = prev1_log_e[ch * NB_EBANDS + i];
            let mut prev2 = prev2_log_e[ch * NB_EBANDS + i];
            if c == 1 {
                prev1 = max32(prev1, prev1_log_e[NB_EBANDS + i]);
                prev2 = max32(prev2, prev2_log_e[NB_EBANDS + i]);
            }
            let mut ediff = log_e[ch * NB_EBANDS + i] - min32(prev1, prev2);
            ediff = max32(0.0, ediff);
            let mut r = 2.0f32 * celt_exp2(-ediff);
            if lm == 3 {
                r *= 1.41421356f32;
            }
            r = min32(thresh, r);
            r *= sqrt_1;
            let xo = ch * size + ((EBAND5MS[i] as usize) << lm);
            let mut renormalize = false;
            for k in 0..1usize << lm {
                if collapse_masks[i * c + ch] & (1u8 << k) == 0 {
                    for j in 0..n0 {
                        seed = celt_lcg_rand(seed);
                        x_[xo + (j << lm) + k] = if seed & 0x8000 != 0 { r } else { -r };
                    }
                    renormalize = true;
                }
            }
            if renormalize {
                renormalise_vector(&mut x_[xo..], n0 << lm, 1.0);
            }
        }
    }
}

fn stereo_merge(buf: &mut [f32], x: usize, y: usize, mid: f32, n: usize) {
    let (xp, side) = dual_inner_prod(&buf[y..y + n], &buf[x..x + n], &buf[y..y + n], n);
    let xp = mid * xp;
    let mid2 = mid;
    let el = mid2 * mid2 + side - 2.0 * xp;
    let er = mid2 * mid2 + side + 2.0 * xp;
    if er < 6e-4f32 || el < 6e-4f32 {
        buf.copy_within(x..x + n, y);
        return;
    }
    let lgain = celt_rsqrt(el);
    let rgain = celt_rsqrt(er);
    let (before, after) = buf.split_at_mut(y);
    for (x, y) in before[x..x + n].iter_mut().zip(&mut after[..n]) {
        let (l, r) = (mid * *x, *y);
        *x = lgain * (l - r);
        *y = rgain * (l + r);
    }
}

fn deinterleave_hadamard(buf: &mut [f32], x: usize, n0: usize, stride: usize, hadamard: bool) {
    let n = n0 * stride;
    let mut tmp = [0.0f32; 176];
    if hadamard {
        let ordery = &ORDERY_TABLE[stride - 2..];
        for i in 0..stride {
            for j in 0..n0 {
                tmp[ordery[i] as usize * n0 + j] = buf[x + j * stride + i];
            }
        }
    } else {
        for i in 0..stride {
            for j in 0..n0 {
                tmp[i * n0 + j] = buf[x + j * stride + i];
            }
        }
    }
    buf[x..x + n].copy_from_slice(&tmp[..n]);
}

fn interleave_hadamard(buf: &mut [f32], x: usize, n0: usize, stride: usize, hadamard: bool) {
    let n = n0 * stride;
    let mut tmp = [0.0f32; 176];
    if hadamard {
        let ordery = &ORDERY_TABLE[stride - 2..];
        for i in 0..stride {
            for j in 0..n0 {
                tmp[j * stride + i] = buf[x + ordery[i] as usize * n0 + j];
            }
        }
    } else {
        for i in 0..stride {
            for j in 0..n0 {
                tmp[j * stride + i] = buf[x + i * n0 + j];
            }
        }
    }
    buf[x..x + n].copy_from_slice(&tmp[..n]);
}

/// `haar1`
pub fn haar1(buf: &mut [f32], x: usize, n0: usize, stride: usize) {
    let n0 = n0 >> 1;
    for i in 0..stride {
        for j in 0..n0 {
            let a = x + stride * 2 * j + i;
            let b = x + stride * (2 * j + 1) + i;
            let tmp1 = 0.70710678f32 * buf[a];
            let tmp2 = 0.70710678f32 * buf[b];
            buf[a] = tmp1 + tmp2;
            buf[b] = tmp1 - tmp2;
        }
    }
}

fn compute_qn(n: i32, b: i32, offset: i32, pulse_cap: i32, stereo: bool) -> i32 {
    const EXP2_TABLE8: [i16; 8] = [16384, 17866, 19483, 21247, 23170, 25267, 27554, 30048];
    let mut n2 = 2 * n - 1;
    if stereo && n == 2 {
        n2 -= 1;
    }
    let mut qb = celt_sudiv(b + n2 * offset, n2);
    qb = qb.min(b - pulse_cap - (4 << BITRES));
    qb = qb.min(8 << BITRES);
    if qb < ((1 << BITRES) >> 1) {
        1
    } else {
        let qn = (EXP2_TABLE8[(qb & 0x7) as usize] as i32) >> (14 - (qb >> BITRES));
        ((qn + 1) >> 1) << 1
    }
}

struct BandCtx<'a, 'b> {
    i: usize,
    intensity: i32,
    spread: i32,
    tf_change: i32,
    ec: &'a mut RangeDecoder<'b>,
    remaining_bits: i32,
    seed: u32,
    disable_inv: bool,
    /// Room for one codeword's pulses.
    pulses: [i32; 176],
}

struct Split {
    inv: bool,
    imid: i32,
    iside: i32,
    delta: i32,
    itheta: i32,
    qalloc: i32,
}

#[allow(clippy::too_many_arguments)]
fn compute_theta(
    ctx: &mut BandCtx,
    n: i32,
    b: &mut i32,
    bb: i32,
    b0: i32,
    lm: i32,
    stereo: bool,
    fill: &mut i32,
) -> Split {
    let i = ctx.i;
    let pulse_cap = LOGN400[i] as i32 + lm * (1 << BITRES);
    let offset = (pulse_cap >> 1)
        - if stereo && n == 2 {
            QTHETA_OFFSET_TWOPHASE
        } else {
            QTHETA_OFFSET
        };
    let mut qn = compute_qn(n, *b, offset, pulse_cap, stereo);
    if stereo && i as i32 >= ctx.intensity {
        qn = 1;
    }
    let mut itheta: i32 = 0;
    let mut inv = false;
    let tell = ctx.ec.tell_frac() as i32;
    let ec = &mut *ctx.ec;
    if qn != 1 {
        if stereo && n > 2 {
            let p0 = 3i32;
            let x0 = qn / 2;
            let ft = p0 * (x0 + 1) + x0;
            let fs = ec.decode(ft as u32) as i32;
            let x = if fs < (x0 + 1) * p0 {
                fs / p0
            } else {
                x0 + 1 + (fs - (x0 + 1) * p0)
            };
            let (fl, fh) = if x <= x0 {
                (p0 * x, p0 * (x + 1))
            } else {
                ((x - 1 - x0) + (x0 + 1) * p0, (x - x0) + (x0 + 1) * p0)
            };
            ec.update(fl as u32, fh as u32, ft as u32);
            itheta = x;
        } else if b0 > 1 || stereo {
            itheta = ec.uint((qn + 1) as u32) as i32;
        } else {
            let ft = ((qn >> 1) + 1) * ((qn >> 1) + 1);
            let fm = ec.decode(ft as u32) as i32;
            let (fs, fl);
            if fm < (((qn >> 1) * ((qn >> 1) + 1)) >> 1) {
                itheta = ((isqrt32((8 * fm as u32).wrapping_add(1)) as i32) - 1) >> 1;
                fs = itheta + 1;
                fl = (itheta * (itheta + 1)) >> 1;
            } else {
                itheta = (2 * (qn + 1)
                    - isqrt32((8u32.wrapping_mul((ft - fm - 1) as u32)).wrapping_add(1)) as i32)
                    >> 1;
                fs = qn + 1 - itheta;
                fl = ft - (((qn + 1 - itheta) * (qn + 2 - itheta)) >> 1);
            }
            ec.update(fl as u32, (fl + fs) as u32, ft as u32);
        }
        itheta = celt_udiv((itheta * 16384) as u32, qn as u32) as i32;
    } else if stereo {
        if *b > 2 << BITRES && ctx.remaining_bits > 2 << BITRES {
            inv = ec.bit_logp(2);
        } else {
            inv = false;
        }
        if ctx.disable_inv {
            inv = false;
        }
        itheta = 0;
    }
    let qalloc = ec.tell_frac() as i32 - tell;
    *b -= qalloc;
    let (imid, iside, delta);
    if itheta == 0 {
        imid = 32767;
        iside = 0;
        *fill &= (1 << bb) - 1;
        delta = -16384;
    } else if itheta == 16384 {
        imid = 0;
        iside = 32767;
        *fill &= ((1 << bb) - 1) << bb;
        delta = 16384;
    } else {
        imid = bitexact_cos(itheta as i16) as i32;
        iside = bitexact_cos((16384 - itheta) as i16) as i32;
        delta = frac_mul16((n - 1) << 7, bitexact_log2tan(iside, imid));
    }
    Split {
        inv,
        imid,
        iside,
        delta,
        itheta,
        qalloc,
    }
}

fn quant_band_n1(
    ctx: &mut BandCtx,
    buf: &mut [f32],
    x: usize,
    y: Option<usize>,
    lowband_out: Option<usize>,
) -> u32 {
    let mut cur = Some(x);
    let channels = 1 + y.is_some() as usize;
    for _ in 0..channels {
        let mut sign = 0u32;
        if ctx.remaining_bits >= 1 << BITRES {
            sign = ctx.ec.bits(1);
            ctx.remaining_bits -= 1 << BITRES;
        }
        if let Some(o) = cur {
            buf[o] = if sign != 0 { -1.0 } else { 1.0 };
        }
        cur = y;
    }
    if let Some(lo) = lowband_out {
        buf[lo] = buf[x];
    }
    1
}

#[allow(clippy::too_many_arguments)]
fn quant_partition(
    ctx: &mut BandCtx,
    buf: &mut [f32],
    x: usize,
    mut n: usize,
    mut b: i32,
    mut bb: i32,
    lowband: Option<usize>,
    mut lm: i32,
    gain: f32,
    mut fill: i32,
) -> u32 {
    let b0 = bb;
    let i = ctx.i;
    let spread = ctx.spread;
    let cache = cache_row(i, lm);
    let mut cm: u32;
    if lm != -1 && b > cache[cache[0] as usize] as i32 + 12 && n > 2 {
        n >>= 1;
        let y = x + n;
        lm -= 1;
        if bb == 1 {
            fill = (fill & 1) | (fill << 1);
        }
        bb = (bb + 1) >> 1;
        let sp = compute_theta(ctx, n as i32, &mut b, bb, b0, lm, false, &mut fill);
        let imid = sp.imid;
        let iside = sp.iside;
        let mut delta = sp.delta;
        let itheta = sp.itheta;
        let qalloc = sp.qalloc;
        let mid = (1.0f32 / 32768.0) * imid as f32;
        let side = (1.0f32 / 32768.0) * iside as f32;
        if b0 > 1 && (itheta & 0x3fff) != 0 {
            if itheta > 8192 {
                delta -= delta >> (4 - lm);
            } else {
                delta = 0.min(delta + (((n as i32) << BITRES) >> (5 - lm)));
            }
        }
        let mut mbits = 0.max(b.min((b - delta) / 2));
        let mut sbits = b - mbits;
        ctx.remaining_bits -= qalloc;
        let next_lowband2 = lowband.map(|l| l + n);
        let mut rebalance = ctx.remaining_bits;
        if mbits >= sbits {
            cm = quant_partition(ctx, buf, x, n, mbits, bb, lowband, lm, gain * mid, fill);
            rebalance = mbits - (rebalance - ctx.remaining_bits);
            if rebalance > 3 << BITRES && itheta != 0 {
                sbits += rebalance - (3 << BITRES);
            }
            cm |= quant_partition(
                ctx,
                buf,
                y,
                n,
                sbits,
                bb,
                next_lowband2,
                lm,
                gain * side,
                fill >> bb,
            ) << (b0 >> 1);
        } else {
            cm = quant_partition(
                ctx,
                buf,
                y,
                n,
                sbits,
                bb,
                next_lowband2,
                lm,
                gain * side,
                fill >> bb,
            ) << (b0 >> 1);
            rebalance = sbits - (rebalance - ctx.remaining_bits);
            if rebalance > 3 << BITRES && itheta != 16384 {
                mbits += rebalance - (3 << BITRES);
            }
            cm |= quant_partition(ctx, buf, x, n, mbits, bb, lowband, lm, gain * mid, fill);
        }
    } else {
        let mut q = bits2pulses(i, lm, b);
        let mut curr_bits = pulses2bits(i, lm, q);
        ctx.remaining_bits -= curr_bits;
        while ctx.remaining_bits < 0 && q > 0 {
            ctx.remaining_bits += curr_bits;
            q -= 1;
            curr_bits = pulses2bits(i, lm, q);
            ctx.remaining_bits -= curr_bits;
        }
        if q != 0 {
            let k = get_pulses(q);
            cm = alg_unquant(
                &mut buf[x..x + n],
                n,
                k,
                spread,
                bb as usize,
                ctx.ec,
                gain,
                &mut ctx.pulses,
            );
        } else {
            let cm_mask = ((1u64 << bb) - 1) as u32;
            fill &= cm_mask as i32;
            cm = 0;
            if fill == 0 {
                for v in &mut buf[x..x + n] {
                    *v = 0.0;
                }
            } else {
                match lowband {
                    None => {
                        for j in 0..n {
                            ctx.seed = celt_lcg_rand(ctx.seed);
                            buf[x + j] = ((ctx.seed as i32) >> 20) as f32;
                        }
                        cm = cm_mask;
                    }
                    Some(lb) => {
                        for j in 0..n {
                            ctx.seed = celt_lcg_rand(ctx.seed);
                            let mut tmp = 1.0f32 / 256.0;
                            tmp = if ctx.seed & 0x8000 != 0 { tmp } else { -tmp };
                            buf[x + j] = buf[lb + j] + tmp;
                        }
                        cm = fill as u32;
                    }
                }
                renormalise_vector(&mut buf[x..x + n], n, gain);
            }
        }
    }
    cm
}

#[allow(clippy::too_many_arguments)]
fn quant_band(
    ctx: &mut BandCtx,
    buf: &mut [f32],
    x: usize,
    n: usize,
    b: i32,
    mut bb: i32,
    mut lowband: Option<usize>,
    lm: i32,
    lowband_out: Option<usize>,
    gain: f32,
    lowband_scratch: Option<usize>,
    mut fill: i32,
) -> u32 {
    let n0 = n;
    let mut n_b = n as i32;
    let mut b0 = bb;
    let mut time_divide = 0;
    let mut recombine = 0;
    let long_blocks = b0 == 1;
    let mut tf_change = ctx.tf_change;
    n_b = celt_udiv(n_b as u32, bb as u32) as i32;
    if n == 1 {
        return quant_band_n1(ctx, buf, x, None, lowband_out);
    }
    if tf_change > 0 {
        recombine = tf_change;
    }
    if let (Some(scr), Some(lb)) = (lowband_scratch, lowband) {
        if recombine != 0 || ((n_b & 1) == 0 && tf_change < 0) || b0 > 1 {
            buf.copy_within(lb..lb + n, scr);
            lowband = Some(scr);
        }
    }
    const BIT_INTERLEAVE_TABLE: [u8; 16] = [0, 1, 1, 1, 2, 3, 3, 3, 2, 3, 3, 3, 2, 3, 3, 3];
    for k in 0..recombine {
        if let Some(lb) = lowband {
            haar1(buf, lb, n >> k, 1 << k);
        }
        fill = BIT_INTERLEAVE_TABLE[(fill & 0xF) as usize] as i32
            | (BIT_INTERLEAVE_TABLE[((fill >> 4) & 0xF) as usize] as i32) << 2;
    }
    bb >>= recombine;
    n_b <<= recombine;
    while (n_b & 1) == 0 && tf_change < 0 {
        if let Some(lb) = lowband {
            haar1(buf, lb, n_b as usize, bb as usize);
        }
        fill |= fill << bb;
        bb <<= 1;
        n_b >>= 1;
        time_divide += 1;
        tf_change += 1;
    }
    b0 = bb;
    let n_b0 = n_b;
    if b0 > 1 {
        if let Some(lb) = lowband {
            deinterleave_hadamard(
                buf,
                lb,
                (n_b >> recombine) as usize,
                (b0 << recombine) as usize,
                long_blocks,
            );
        }
    }
    let mut cm = quant_partition(ctx, buf, x, n, b, bb, lowband, lm, gain, fill);
    // Resynthesis (always on in the decoder).
    if b0 > 1 {
        interleave_hadamard(
            buf,
            x,
            (n_b >> recombine) as usize,
            (b0 << recombine) as usize,
            long_blocks,
        );
    }
    n_b = n_b0;
    bb = b0;
    for _ in 0..time_divide {
        bb >>= 1;
        n_b <<= 1;
        cm |= cm >> bb;
        haar1(buf, x, n_b as usize, bb as usize);
    }
    const BIT_DEINTERLEAVE_TABLE: [u8; 16] = [
        0x00, 0x03, 0x0C, 0x0F, 0x30, 0x33, 0x3C, 0x3F, 0xC0, 0xC3, 0xCC, 0xCF, 0xF0, 0xF3, 0xFC,
        0xFF,
    ];
    for k in 0..recombine {
        cm = BIT_DEINTERLEAVE_TABLE[(cm & 0xF) as usize] as u32;
        haar1(buf, x, n0 >> k, 1 << k);
    }
    bb <<= recombine;
    if let Some(lo) = lowband_out {
        let nn = celt_sqrt(n0 as i32 as f32);
        for j in 0..n0 {
            buf[lo + j] = nn * buf[x + j];
        }
    }
    cm &= ((1u64 << bb) - 1) as u32;
    cm
}

#[allow(clippy::too_many_arguments)]
fn quant_band_stereo(
    ctx: &mut BandCtx,
    buf: &mut [f32],
    x: usize,
    y: usize,
    n: usize,
    mut b: i32,
    bb: i32,
    lowband: Option<usize>,
    lm: i32,
    lowband_out: Option<usize>,
    lowband_scratch: Option<usize>,
    mut fill: i32,
) -> u32 {
    if n == 1 {
        return quant_band_n1(ctx, buf, x, Some(y), lowband_out);
    }
    let orig_fill = fill;
    let sp = compute_theta(ctx, n as i32, &mut b, bb, bb, lm, true, &mut fill);
    let inv = sp.inv;
    let delta = sp.delta;
    let itheta = sp.itheta;
    let qalloc = sp.qalloc;
    let mid = (1.0f32 / 32768.0) * sp.imid as f32;
    let side = (1.0f32 / 32768.0) * sp.iside as f32;
    let mut cm: u32;
    if n == 2 {
        let mut mbits = b;
        let mut sbits = 0;
        if itheta != 0 && itheta != 16384 {
            sbits = 1 << BITRES;
        }
        mbits -= sbits;
        let c = itheta > 8192;
        ctx.remaining_bits -= qalloc + sbits;
        let (x2, y2) = if c { (y, x) } else { (x, y) };
        let mut sign = 0i32;
        if sbits != 0 {
            sign = ctx.ec.bits(1) as i32;
        }
        sign = 1 - 2 * sign;
        cm = quant_band(
            ctx,
            buf,
            x2,
            n,
            mbits,
            bb,
            lowband,
            lm,
            lowband_out,
            1.0,
            lowband_scratch,
            orig_fill,
        );
        buf[y2] = (-sign) as f32 * buf[x2 + 1];
        buf[y2 + 1] = sign as f32 * buf[x2];
        buf[x] *= mid;
        buf[x + 1] *= mid;
        buf[y] *= side;
        buf[y + 1] *= side;
        let tmp = buf[x];
        buf[x] = tmp - buf[y];
        buf[y] += tmp;
        let tmp = buf[x + 1];
        buf[x + 1] = tmp - buf[y + 1];
        buf[y + 1] += tmp;
    } else {
        let mut mbits = 0.max(b.min((b - delta) / 2));
        let mut sbits = b - mbits;
        ctx.remaining_bits -= qalloc;
        let mut rebalance = ctx.remaining_bits;
        if mbits >= sbits {
            cm = quant_band(
                ctx,
                buf,
                x,
                n,
                mbits,
                bb,
                lowband,
                lm,
                lowband_out,
                1.0,
                lowband_scratch,
                fill,
            );
            rebalance = mbits - (rebalance - ctx.remaining_bits);
            if rebalance > 3 << BITRES && itheta != 0 {
                sbits += rebalance - (3 << BITRES);
            }
            cm |= quant_band(
                ctx,
                buf,
                y,
                n,
                sbits,
                bb,
                None,
                lm,
                None,
                side,
                None,
                fill >> bb,
            );
        } else {
            cm = quant_band(
                ctx,
                buf,
                y,
                n,
                sbits,
                bb,
                None,
                lm,
                None,
                side,
                None,
                fill >> bb,
            );
            rebalance = sbits - (rebalance - ctx.remaining_bits);
            if rebalance > 3 << BITRES && itheta != 16384 {
                mbits += rebalance - (3 << BITRES);
            }
            cm |= quant_band(
                ctx,
                buf,
                x,
                n,
                mbits,
                bb,
                lowband,
                lm,
                lowband_out,
                1.0,
                lowband_scratch,
                fill,
            );
        }
    }
    if n != 2 {
        stereo_merge(buf, x, y, mid, n);
    }
    if inv {
        for v in &mut buf[y..y + n] {
            *v = -*v;
        }
    }
    cm
}

fn special_hybrid_folding(
    buf: &mut [f32],
    norm: usize,
    norm2: usize,
    start: usize,
    m: usize,
    dual_stereo: bool,
) {
    let n1 = m * (EBAND5MS[start + 1] - EBAND5MS[start]) as usize;
    let n2 = m * (EBAND5MS[start + 2] - EBAND5MS[start + 1]) as usize;
    if n2 > n1 {
        let src = norm + 2 * n1 - n2;
        buf.copy_within(src..src + (n2 - n1), norm + n1);
        if dual_stereo {
            let src = norm2 + 2 * n1 - n2;
            buf.copy_within(src..src + (n2 - n1), norm2 + n1);
        }
    }
}

/// Where `quant_all_bands` finds its vectors in the shared buffer.
pub struct BandsLayout {
    /// Offset of `X` (channel 0, `N` values).
    pub x: usize,
    /// Offset of `Y` (channel 1) when the stream is stereo.
    pub y: Option<usize>,
    /// Offset of the folding history (`norm`, then `norm2`).
    pub norm: usize,
}

/// `quant_all_bands` with `encode` = 0 (resynthesis on).
#[allow(clippy::too_many_arguments)]
pub fn quant_all_bands(
    start: usize,
    end: usize,
    buf: &mut [f32],
    layout: &BandsLayout,
    collapse_masks: &mut [u8],
    pulses: &[i32],
    short_blocks: bool,
    spread: i32,
    mut dual_stereo: bool,
    intensity: i32,
    tf_res: &[i32],
    total_bits: i32,
    mut balance: i32,
    ec: &mut RangeDecoder,
    lm: i32,
    coded_bands: usize,
    seed: &mut u32,
    disable_inv: bool,
) {
    let m = 1usize << lm;
    let bb: i32 = if short_blocks { m as i32 } else { 1 };
    let c = if layout.y.is_some() { 2 } else { 1 };
    let norm_offset = m * EBAND5MS[start] as usize;
    let norm = layout.norm;
    let norm2 = norm + m * EBAND5MS[NB_EBANDS - 1] as usize - norm_offset;
    let mut lowband_scratch = Some(layout.x + m * EBAND5MS[NB_EBANDS - 1] as usize);
    let mut lowband_offset = 0usize;
    let mut update_lowband = true;
    let mut ctx = BandCtx {
        i: start,
        intensity,
        spread,
        tf_change: 0,
        ec,
        remaining_bits: 0,
        seed: *seed,
        disable_inv,
        pulses: [0; 176],
    };
    for i in start..end {
        ctx.i = i;
        let last = i == end - 1;
        let x = layout.x + m * EBAND5MS[i] as usize;
        let y = layout.y.map(|yo| yo + m * EBAND5MS[i] as usize);
        let n = m * EBAND5MS[i + 1] as usize - m * EBAND5MS[i] as usize;
        let tell = ctx.ec.tell_frac() as i32;
        if i != start {
            balance -= tell;
        }
        let remaining_bits = total_bits - tell - 1;
        ctx.remaining_bits = remaining_bits;
        let b: i32 = if i < coded_bands {
            let curr_balance = celt_sudiv(balance, 3.min(coded_bands as i32 - i as i32));
            0.max(16383.min((remaining_bits + 1).min(pulses[i] + curr_balance)))
        } else {
            0
        };
        if (m * EBAND5MS[i] as usize >= n + m * EBAND5MS[start] as usize || i == start + 1)
            && (update_lowband || lowband_offset == 0)
        {
            lowband_offset = i;
        }
        if i == start + 1 {
            special_hybrid_folding(buf, norm, norm2, start, m, dual_stereo);
        }
        let tf_change = tf_res[i];
        ctx.tf_change = tf_change;
        if last {
            lowband_scratch = None;
        }
        let mut effective_lowband: i32 = -1;
        let mut x_cm: u32;
        let mut y_cm: u32;
        if lowband_offset != 0 && (spread != SPREAD_AGGRESSIVE || bb > 1 || tf_change < 0) {
            effective_lowband = 0.max(
                (m * EBAND5MS[lowband_offset] as usize) as i32 - norm_offset as i32 - n as i32,
            );
            let mut fold_start = lowband_offset;
            loop {
                fold_start -= 1;
                if (m * EBAND5MS[fold_start] as usize) as i32
                    <= effective_lowband + norm_offset as i32
                {
                    break;
                }
            }
            let mut fold_end = lowband_offset - 1;
            loop {
                fold_end += 1;
                if !(fold_end < i
                    && ((m * EBAND5MS[fold_end] as usize) as i32)
                        < effective_lowband + norm_offset as i32 + n as i32)
                {
                    break;
                }
            }
            x_cm = 0;
            y_cm = 0;
            let mut fold_i = fold_start;
            loop {
                x_cm |= collapse_masks[fold_i * c] as u32;
                y_cm |= collapse_masks[fold_i * c + c - 1] as u32;
                fold_i += 1;
                if fold_i >= fold_end {
                    break;
                }
            }
        } else {
            x_cm = ((1u64 << bb) - 1) as u32;
            y_cm = x_cm;
        }
        if dual_stereo && i as i32 == intensity {
            dual_stereo = false;
            for j in 0..m * EBAND5MS[i] as usize - norm_offset {
                buf[norm + j] = 0.5f32 * (buf[norm + j] + buf[norm2 + j]);
            }
        }
        let lb = |base: usize| -> Option<usize> {
            if effective_lowband != -1 {
                Some(base + effective_lowband as usize)
            } else {
                None
            }
        };
        let out_at = |base: usize| -> Option<usize> {
            if last {
                None
            } else {
                Some(base + m * EBAND5MS[i] as usize - norm_offset)
            }
        };
        if dual_stereo {
            let yo = y.unwrap_or(x);
            x_cm = quant_band(
                &mut ctx,
                buf,
                x,
                n,
                b / 2,
                bb,
                lb(norm),
                lm,
                out_at(norm),
                1.0,
                lowband_scratch,
                x_cm as i32,
            );
            y_cm = quant_band(
                &mut ctx,
                buf,
                yo,
                n,
                b / 2,
                bb,
                lb(norm2),
                lm,
                out_at(norm2),
                1.0,
                lowband_scratch,
                y_cm as i32,
            );
        } else {
            if let Some(yo) = y {
                x_cm = quant_band_stereo(
                    &mut ctx,
                    buf,
                    x,
                    yo,
                    n,
                    b,
                    bb,
                    lb(norm),
                    lm,
                    out_at(norm),
                    lowband_scratch,
                    (x_cm | y_cm) as i32,
                );
            } else {
                x_cm = quant_band(
                    &mut ctx,
                    buf,
                    x,
                    n,
                    b,
                    bb,
                    lb(norm),
                    lm,
                    out_at(norm),
                    1.0,
                    lowband_scratch,
                    (x_cm | y_cm) as i32,
                );
            }
            y_cm = x_cm;
        }
        collapse_masks[i * c] = x_cm as u8;
        collapse_masks[i * c + c - 1] = y_cm as u8;
        balance += pulses[i] + tell;
        update_lowband = b > ((n as i32) << BITRES);
    }
    *seed = ctx.seed;
}
