// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! com.microsoft QLinearConv (uint8 activations, int8 weights, int32 bias).
//!
//! The accumulator is the exact integer `sum (x - x_zp)(w - w_zp) + bias`; ORT then requantises
//! with `clamp(round_half_even(float(acc) * ((x_scale * w_scale[c]) / y_scale)) + y_zp, 0, 255)`,
//! the same for its im2col GEMM path and its depthwise kernels.

use super::igemm::{self, PackedB};
use super::{Attrs, Ctx};
use crate::error::{rt, Error, Result};
use crate::tensor::{Data, Tensor};

#[derive(Debug, Clone)]
pub(crate) struct ConvAttrs {
    pub kernel: Option<Vec<usize>>,
    pub strides: Vec<usize>,
    pub dilations: Vec<usize>,
    pub pads: Option<Vec<usize>>,
    pub group: usize,
    pub channels_last: bool,
    pub valid: bool,
}

fn positive(v: Option<Vec<i64>>, what: &str) -> Result<Option<Vec<usize>>> {
    v.map(|v| {
        v.into_iter()
            .map(|x| {
                if x > 0 {
                    Ok(x as usize)
                } else {
                    Err(Error::Invalid(format!(
                        "QLinearConv {what} must be positive"
                    )))
                }
            })
            .collect()
    })
    .transpose()
}

impl ConvAttrs {
    pub(crate) fn parse(a: &Attrs) -> Result<ConvAttrs> {
        let auto_pad = a.string("auto_pad", "NOTSET")?;
        let valid = match auto_pad.as_str() {
            "NOTSET" => false,
            "VALID" => true,
            other => return a.unsupported(format!("auto_pad = {other}")),
        };
        let kernel = positive(a.ints("kernel_shape")?, "kernel_shape")?;
        let strides = positive(a.ints("strides")?, "strides")?.unwrap_or_else(|| vec![1, 1]);
        let dilations = positive(a.ints("dilations")?, "dilations")?.unwrap_or_else(|| vec![1, 1]);
        let pads = a
            .ints("pads")?
            .map(|v| {
                v.into_iter()
                    .map(|x| {
                        usize::try_from(x).map_err(|_| {
                            Error::Invalid("QLinearConv pads must not be negative".into())
                        })
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?;
        let group = a.int("group", 1)?;
        if group < 1 {
            return Err(Error::Invalid("QLinearConv group must be positive".into()));
        }
        if strides.len() != 2
            || dilations.len() != 2
            || pads.as_ref().is_some_and(|p| p.len() != 4)
            || kernel.as_ref().is_some_and(|k| k.len() != 2)
        {
            return a.unsupported("a convolution that is not 2-D".into());
        }
        Ok(ConvAttrs {
            kernel,
            strides,
            dilations,
            pads,
            group: group as usize,
            channels_last: a.int("channels_last", 0)? != 0,
            valid,
        })
    }
}

/// Weights rearranged at load time.
#[derive(Debug)]
pub(crate) struct Prepared {
    m: usize,
    cg: usize,
    kh: usize,
    kw: usize,
    /// Per output channel weight zero point.
    wzp: Vec<i32>,
    bias: Vec<i32>,
    layout: Layout,
}

#[derive(Debug)]
enum Layout {
    /// group == 1: the weights as GEMM columns in (kh, kw, c) order, and each column's sum.
    Gemm { w: PackedB, sums: Vec<i32> },
    /// group == C == M: per tap, one centred weight per channel.
    Depthwise { w: Vec<i16> },
    /// Anything else: the original [M, C/g, KH, KW] weights.
    General { w: Vec<i32> },
}

impl Prepared {
    pub(crate) fn new(
        attrs: &ConvAttrs,
        consts: &[Option<&Tensor>],
        node: &str,
    ) -> Result<Prepared> {
        let need = |i: usize, what: &str| -> Result<&Tensor> {
            consts.get(i).copied().flatten().ok_or_else(|| {
                Error::Unsupported(format!(
                    "QLinearConv node {node:?} with a non-constant {what}"
                ))
            })
        };
        let w = need(3, "weight")?;
        let Data::I8(wv) = &w.data else {
            return Err(Error::Unsupported(format!(
                "QLinearConv node {node:?} with weights other than int8"
            )));
        };
        if w.shape.len() != 4 {
            return Err(Error::Unsupported(format!(
                "QLinearConv node {node:?}: weights are not 4-D"
            )));
        }
        let (m, cg, kh, kw) = (w.shape[0], w.shape[1], w.shape[2], w.shape[3]);
        if let Some(k) = &attrs.kernel {
            if k[0] != kh || k[1] != kw {
                return Err(Error::Invalid(format!(
                    "QLinearConv node {node:?}: kernel_shape differs from the weights"
                )));
            }
        }
        if m % attrs.group != 0 {
            return Err(Error::Invalid(format!(
                "QLinearConv node {node:?}: output channels not divisible by group"
            )));
        }
        let wzp: Vec<i32> = match need(5, "weight zero point") {
            Ok(z) => match &z.data {
                Data::I8(v) if v.len() == 1 => vec![i32::from(v[0]); m],
                Data::I8(v) if v.len() == m => v.iter().map(|&x| i32::from(x)).collect(),
                _ => {
                    return Err(Error::Unsupported(format!(
                        "QLinearConv node {node:?}: weight zero point layout"
                    )))
                }
            },
            Err(_) if consts.get(5).copied().flatten().is_none() && consts.len() <= 5 => vec![0; m],
            Err(e) => return Err(e),
        };
        let bias: Vec<i32> = match consts.get(8).copied().flatten() {
            Some(b) => match &b.data {
                Data::I32(v) if v.len() == m => v.clone(),
                _ => {
                    return Err(Error::Invalid(format!(
                        "QLinearConv node {node:?}: bias must be int32 [M]"
                    )))
                }
            },
            None => vec![0; m],
        };
        let taps = kh * kw;
        let layout = if attrs.group == 1 {
            let k = taps * cg;
            let sums = (0..m)
                .map(|o| wv[o * k..(o + 1) * k].iter().map(|&v| i32::from(v)).sum())
                .collect();
            // column o, position t * cg + c holds w[o][c][t]
            let w = PackedB::new(m, k, |o, kk| wv[(o * cg + kk % cg) * taps + kk / cg]);
            Layout::Gemm { w, sums }
        } else if cg == 1 && attrs.group == m {
            let mut d = vec![0i16; taps * m];
            for o in 0..m {
                for t in 0..taps {
                    // int8 minus an int8 zero point: within [-255, 255]
                    d[t * m + o] = (i32::from(wv[o * taps + t]) - wzp[o]) as i16;
                }
            }
            Layout::Depthwise { w: d }
        } else {
            Layout::General {
                w: wv.iter().map(|&v| i32::from(v)).collect(),
            }
        };
        Ok(Prepared {
            m,
            cg,
            kh,
            kw,
            wzp,
            bias,
            layout,
        })
    }
}

fn scalar_u8(t: Option<&Tensor>, what: &str) -> Result<i32> {
    match t.map(|t| &t.data) {
        None => Ok(0),
        Some(Data::U8(v)) if v.len() == 1 => Ok(i32::from(v[0])),
        _ => rt(format!("QLinearConv {what} must be one uint8 value")),
    }
}

/// One depthwise output pixel: `acc[c] = bias[c] + sum over taps (x[off + c] - x_zp) * w[t][c]`.
/// `taps` lists (input offset, tap index) of the taps inside the image. The portable twin.
fn dw_pixel_plain(
    acc: &mut [i32],
    img: &[u8],
    taps: &[(usize, usize)],
    w: &[i16],
    bias: &[i32],
    xzp: i32,
) {
    let m = acc.len();
    acc.copy_from_slice(&bias[..m]);
    for &(off, t) in taps {
        let src = &img[off..off + m];
        let wt = &w[t * m..(t + 1) * m];
        for i in 0..m {
            acc[i] = acc[i].wrapping_add((i32::from(src[i]) - xzp) * i32::from(wt[i]));
        }
    }
}

/// NEON: 16 channels at a time in registers over all taps, widening multiply-accumulate.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn dw_pixel_neon(
    acc: &mut [i32],
    img: &[u8],
    taps: &[(usize, usize)],
    w: &[i16],
    bias: &[i32],
    xzp: i32,
) {
    use std::arch::aarch64::*;
    let m = acc.len();
    assert!(bias.len() >= m);
    for &(off, t) in taps {
        assert!(off + m <= img.len() && (t + 1) * m <= w.len());
    }
    let vz8 = vdup_n_u8(xzp as u8);
    let vz16 = vdupq_n_u8(xzp as u8);
    let mut c0 = 0;
    while c0 + 16 <= m {
        let mut a0 = vld1q_s32(bias.as_ptr().add(c0));
        let mut a1 = vld1q_s32(bias.as_ptr().add(c0 + 4));
        let mut a2 = vld1q_s32(bias.as_ptr().add(c0 + 8));
        let mut a3 = vld1q_s32(bias.as_ptr().add(c0 + 12));
        for &(off, t) in taps {
            let xv = vld1q_u8(img.as_ptr().add(off + c0));
            // u8 - u8 as 16-bit two's complement: exact for differences in [-255, 255]
            let lo = vreinterpretq_s16_u16(vsubl_u8(vget_low_u8(xv), vz8));
            let hi = vreinterpretq_s16_u16(vsubl_high_u8(xv, vz16));
            let w0 = vld1q_s16(w.as_ptr().add(t * m + c0));
            let w1 = vld1q_s16(w.as_ptr().add(t * m + c0 + 8));
            a0 = vmlal_s16(a0, vget_low_s16(lo), vget_low_s16(w0));
            a1 = vmlal_high_s16(a1, lo, w0);
            a2 = vmlal_s16(a2, vget_low_s16(hi), vget_low_s16(w1));
            a3 = vmlal_high_s16(a3, hi, w1);
        }
        vst1q_s32(acc.as_mut_ptr().add(c0), a0);
        vst1q_s32(acc.as_mut_ptr().add(c0 + 4), a1);
        vst1q_s32(acc.as_mut_ptr().add(c0 + 8), a2);
        vst1q_s32(acc.as_mut_ptr().add(c0 + 12), a3);
        c0 += 16;
    }
    for i in c0..m {
        let mut a = bias[i];
        for &(off, t) in taps {
            a = a.wrapping_add((i32::from(img[off + i]) - xzp) * i32::from(w[t * m + i]));
        }
        acc[i] = a;
    }
}

fn dw_pixel(
    acc: &mut [i32],
    img: &[u8],
    taps: &[(usize, usize)],
    w: &[i16],
    bias: &[i32],
    xzp: i32,
) {
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        // SAFETY: NEON was detected at run time; every read range is asserted inside.
        unsafe { dw_pixel_neon(acc, img, taps, w, bias, xzp) };
        return;
    }
    dw_pixel_plain(acc, img, taps, w, bias, xzp)
}

#[inline(always)]
fn requant(acc: i32, scale: f32, yzp: i32) -> u8 {
    // `as` saturates (NaN to 0) like the NEON conversion ORT uses
    let v = (acc as f32 * scale).round_ties_even() as i32;
    v.saturating_add(yzp).clamp(0, 255) as u8
}

pub(crate) fn qlinear_conv(
    attrs: &ConvAttrs,
    p: Option<&Prepared>,
    inputs: &[Option<&Tensor>],
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let p = p.ok_or_else(|| Error::Runtime("QLinearConv weights not prepared".into()))?;
    let get = |i: usize| {
        inputs
            .get(i)
            .copied()
            .flatten()
            .ok_or_else(|| Error::Runtime(format!("QLinearConv input {i} missing")))
    };
    let x = get(0)?;
    let Data::U8(xv) = &x.data else {
        return Err(Error::Unsupported(
            "QLinearConv with activations other than uint8".into(),
        ));
    };
    if x.shape.len() != 4 {
        return rt("QLinearConv input must be 4-D");
    }
    let xs = get(1)?.scalar_f32()?;
    let xzp = scalar_u8(Some(get(2)?), "x zero point")?;
    let ws: Vec<f32> = match &get(4)?.data {
        Data::F32(v) if v.len() == 1 => vec![v[0]; p.m],
        Data::F32(v) if v.len() == p.m => v.clone(),
        _ => return rt("QLinearConv weight scale must be float [1] or [M]"),
    };
    let ys = get(6)?.scalar_f32()?;
    let yzp = scalar_u8(inputs.get(7).copied().flatten(), "y zero point")?;
    let scales: Vec<f32> = ws.iter().map(|&w| (xs * w) / ys).collect();

    // Bring the input to NHWC.
    let (n, h, w, c) = if attrs.channels_last {
        (x.shape[0], x.shape[1], x.shape[2], x.shape[3])
    } else {
        (x.shape[0], x.shape[2], x.shape[3], x.shape[1])
    };
    let nhwc_tmp;
    let xv: &[u8] = if attrs.channels_last {
        xv
    } else {
        let mut t = vec![0u8; xv.len()];
        for b in 0..n {
            for ch in 0..c {
                for i in 0..h * w {
                    t[(b * h * w + i) * c + ch] = xv[(b * c + ch) * h * w + i];
                }
            }
        }
        nhwc_tmp = t;
        &nhwc_tmp
    };
    if c != p.cg * attrs.group {
        return rt(format!(
            "QLinearConv: input has {c} channels, weights expect {}",
            p.cg * attrs.group
        ));
    }
    let (pt, pl, pb, pr) = match (&attrs.pads, attrs.valid) {
        (_, true) | (None, false) => (0, 0, 0, 0),
        (Some(v), false) => (v[0], v[1], v[2], v[3]),
    };
    let (sh, sw) = (attrs.strides[0], attrs.strides[1]);
    let (dh, dw) = (attrs.dilations[0], attrs.dilations[1]);
    let ekh = (p.kh - 1) * dh + 1;
    let ekw = (p.kw - 1) * dw + 1;
    if h + pt + pb < ekh || w + pl + pr < ekw {
        return rt("QLinearConv kernel larger than the padded input");
    }
    let oh = (h + pt + pb - ekh) / sh + 1;
    let ow = (w + pl + pr - ekw) / sw + 1;
    let m = p.m;
    let mut out = ctx.pool.u8_dirty(n * oh * ow * m);
    let taps = p.kh * p.kw;
    // Input position of a tap, or None in the padding.
    let at = |oy: usize, ox: usize, ky: usize, kx: usize| -> Option<(usize, usize)> {
        let iy = (oy * sh + ky * dh) as isize - pt as isize;
        let ix = (ox * sw + kx * dw) as isize - pl as isize;
        if iy < 0 || ix < 0 || iy as usize >= h || ix as usize >= w {
            None
        } else {
            Some((iy as usize, ix as usize))
        }
    };
    match &p.layout {
        Layout::Gemm { w: wr, sums } => {
            let kp = wr.kp;
            let lay = wr.layout;
            let k = taps * c;
            let pix = oh * ow;
            const CHUNK: usize = 64;
            // 1x1, stride 1, no padding: the image rows are the matrix rows
            let direct = p.kh == 1
                && p.kw == 1
                && oh == h
                && ow == w
                && pix > 0
                && at(0, 0, 0, 0) == Some((0, 0))
                && at(oh - 1, ow - 1, 0, 0) == Some((h - 1, w - 1));
            let off = 128 - xzp;
            let need_rowsum = p.wzp.iter().any(|&z| z != 0);
            // exact per-column constant: (128 - x_zp) * sum(w) + bias
            let add: Vec<i32> = sums
                .iter()
                .zip(&p.bias)
                .map(|(&s, &b)| off.wrapping_mul(s).wrapping_add(b))
                .collect();
            let zero_bias = vec![0.0f32; m];
            let rq = super::requant::Requant {
                add: &add,
                mul: 1,
                scale: &scales,
                bias: &zero_bias,
                inverse: 1.0,
                zp: yzp,
            };
            // Output rows [g0, g0 + outs.len() / m) over all images, in pieces of at most CHUNK
            // pixels inside one image. Every row is computed on its own, so how the rows are cut
            // between threads never changes a value.
            let work = |g0: usize, outs: &mut [u8]| {
                let mut rows = vec![0i8; igemm::a_len(CHUNK, kp)];
                let mut acc = vec![0i32; CHUNK * m];
                let mut col = vec![0u8; if direct { 0 } else { CHUNK * k }];
                let mut adj = vec![0i32; m];
                let g1 = g0 + outs.len() / m;
                let mut gi = g0;
                while gi < g1 {
                    let (b, p0) = (gi / pix, gi % pix);
                    let cnt = CHUNK.min(pix - p0).min(g1 - gi);
                    let img = &xv[b * h * w * c..(b + 1) * h * w * c];
                    let mut rowsum = [0i32; CHUNK];
                    let (src, lda): (&[u8], usize) = if direct {
                        (&img[p0 * c..], c)
                    } else {
                        // im2col: each row is the taps' channel vectors, padding as x_zp
                        for r in 0..cnt {
                            let (oy, ox) = ((p0 + r) / ow, (p0 + r) % ow);
                            let row = &mut col[r * k..(r + 1) * k];
                            let ixs = (ox * sw) as isize - pl as isize;
                            let row_inside = dw == 1 && ixs >= 0 && ixs as usize + p.kw <= w;
                            let len = p.kw * c;
                            for ky in 0..p.kh {
                                let kr = ky * len;
                                let iy = (oy * sh + ky * dh) as isize - pt as isize;
                                if iy < 0 || iy as usize >= h {
                                    row[kr..kr + len].fill(xzp as u8);
                                    continue;
                                }
                                if row_inside {
                                    // the whole kernel row inside the image and contiguous
                                    let s0 = (iy as usize * w + ixs as usize) * c;
                                    let (d, sr) = (&mut row[kr..kr + len], &img[s0..s0 + len]);
                                    d.copy_from_slice(sr);
                                    continue;
                                }
                                for kx in 0..p.kw {
                                    let kk0 = kr + kx * c;
                                    let dst = &mut row[kk0..kk0 + c];
                                    match at(oy, ox, ky, kx) {
                                        Some((iy, ix)) => dst.copy_from_slice(
                                            &img[(iy * w + ix) * c..(iy * w + ix + 1) * c],
                                        ),
                                        None => dst.fill(xzp as u8),
                                    }
                                }
                            }
                        }
                        (&col[..], k)
                    };
                    if need_rowsum {
                        for (r, row_sum) in rowsum.iter_mut().enumerate().take(cnt) {
                            let s: i32 = src[r * lda..r * lda + k]
                                .iter()
                                .map(|&x| i32::from(x))
                                .sum();
                            *row_sum = s - xzp * k as i32;
                        }
                    }
                    igemm::pack_u8(src, lda, cnt, k, lay, kp, &mut rows);
                    // rows past `cnt` in the last panel hold stale values; their results are not read
                    igemm::gemm(&rows, cnt, wr, &mut acc, m);
                    for r in 0..cnt {
                        let o = (gi - g0 + r) * m;
                        let dst = &mut outs[o..o + m];
                        let ar = &acc[r * m..(r + 1) * m];
                        if need_rowsum {
                            // (acc - wzp * rowsum) + add: wrapping sums, same value in any order
                            for j in 0..m {
                                adj[j] = ar[j].wrapping_sub(p.wzp[j].wrapping_mul(rowsum[r]));
                            }
                            super::requant::row(&adj, &rq, dst);
                        } else {
                            super::requant::row(ar, &rq, dst);
                        }
                    }
                    gi += cnt;
                }
            };
            let total = n * pix;
            let t = super::threads_for(
                ctx.threads,
                total.div_ceil(CHUNK),
                total * m * k,
                super::INT_WORK_PER_THREAD,
            );
            if t <= 1 || m == 0 {
                work(0, &mut out);
            } else {
                let per = total.div_ceil(t).div_ceil(CHUNK) * CHUNK;
                ctx.workers
                    .for_chunks(&mut out, per * m, &|ci, ch| work(ci * per, ch));
            }
        }
        Layout::Depthwise { w: wd } => {
            let zeros = vec![0i32; m];
            let zero_bias = vec![0.0f32; m];
            let rq = super::requant::Requant {
                add: &zeros,
                mul: 1,
                scale: &scales,
                bias: &zero_bias,
                inverse: 1.0,
                zp: yzp,
            };
            let pix = oh * ow;
            // Output pixels [g0, ...) over all images; each pixel on its own.
            let work = |g0: usize, outs: &mut [u8]| {
                let mut accv = vec![0i32; m];
                let mut tl: Vec<(usize, usize)> = Vec::with_capacity(taps);
                for (r, dst) in outs.chunks_mut(m).enumerate() {
                    let g = g0 + r;
                    let (b, oy, ox) = (g / pix, g % pix / ow, g % ow);
                    let img = &xv[b * h * w * c..(b + 1) * h * w * c];
                    tl.clear();
                    for ky in 0..p.kh {
                        for kx in 0..p.kw {
                            if let Some((iy, ix)) = at(oy, ox, ky, kx) {
                                tl.push(((iy * w + ix) * c, ky * p.kw + kx));
                            }
                        }
                    }
                    dw_pixel(&mut accv, img, &tl, wd, &p.bias, xzp);
                    super::requant::row(&accv, &rq, dst);
                }
            };
            let total = n * pix;
            const DW_CHUNK: usize = 16;
            let t = super::threads_for(
                ctx.threads,
                total.div_ceil(DW_CHUNK),
                total * m * taps,
                super::FLOAT_WORK_PER_THREAD,
            );
            if t <= 1 || m == 0 {
                work(0, &mut out);
            } else {
                let per = total.div_ceil(t);
                ctx.workers
                    .for_chunks(&mut out, per * m, &|ci, ch| work(ci * per, ch));
            }
        }
        Layout::General { w: wg } => {
            let g = attrs.group;
            let mg = m / g;
            for b in 0..n {
                let img = &xv[b * h * w * c..(b + 1) * h * w * c];
                for oy in 0..oh {
                    for ox in 0..ow {
                        let o = ((b * oh + oy) * ow + ox) * m;
                        for j in 0..m {
                            let gi = j / mg;
                            let mut a = p.bias[j];
                            for ky in 0..p.kh {
                                for kx in 0..p.kw {
                                    if let Some((iy, ix)) = at(oy, ox, ky, kx) {
                                        for ci in 0..p.cg {
                                            let xvv =
                                                i32::from(img[(iy * w + ix) * c + gi * p.cg + ci])
                                                    - xzp;
                                            let wvv = wg[((j * p.cg + ci) * p.kh + ky) * p.kw + kx]
                                                - p.wzp[j];
                                            a += xvv * wvv;
                                        }
                                    }
                                }
                            }
                            out[o + j] = requant(a, scales[j], yzp);
                        }
                    }
                }
            }
        }
    }
    let _ = taps;
    if attrs.channels_last {
        Ok(Tensor {
            shape: vec![n, oh, ow, m],
            data: Data::U8(out),
        })
    } else {
        let mut t = ctx.pool.u8_dirty(out.len());
        for b in 0..n {
            for i in 0..oh * ow {
                for j in 0..m {
                    t[(b * m + j) * oh * ow + i] = out[(b * oh * ow + i) * m + j];
                }
            }
        }
        ctx.pool.recycle(Data::U8(out));
        Ok(Tensor {
            shape: vec![n, m, oh, ow],
            data: Data::U8(t),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depthwise_simd_twin_matches_plain() {
        let mut s = 7u32;
        let mut rnd = || {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (s >> 16) as u16
        };
        for m in [16usize, 48, 37, 5] {
            let img: Vec<u8> = (0..m * 30).map(|_| rnd() as u8).collect();
            let w: Vec<i16> = (0..m * 9).map(|_| (rnd() % 511) as i16 - 255).collect();
            let bias: Vec<i32> = (0..m).map(|_| rnd() as i32 * 37 - 1_000_000).collect();
            let taps: Vec<(usize, usize)> = (0..9)
                .filter(|t| t % 4 != 3)
                .map(|t| (t * 3 * m % (m * 29), t))
                .collect();
            for xzp in [0, 128, 255] {
                let mut a = vec![0i32; m];
                let mut b = vec![0i32; m];
                dw_pixel_plain(&mut a, &img, &taps, &w, &bias, xzp);
                dw_pixel(&mut b, &img, &taps, &w, &bias, xzp);
                assert_eq!(a, b, "m {m} xzp {xzp}");
            }
        }
    }
}
