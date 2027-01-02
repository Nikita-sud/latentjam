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
/// `taps` lists (input offset, tap index) of the taps inside the image: the per-pixel form that
/// [`dw_run`] replaced, kept as the tests' reference.
#[cfg(test)]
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

/// A run of depthwise output pixels along one output row whose taps all lie inside the image
/// horizontally (the rows of taps that fall into the vertical padding are left out of `taps`).
/// Pixel `i` of the run reads channel vectors at `base + i * step + rel` for each `(rel, tap)`.
#[derive(Clone, Copy)]
struct DwRun<'a> {
    img: &'a [u8],
    base: usize,
    step: usize,
    taps: &'a [(usize, usize)],
}

/// The portable twin of `dw_run_neon`: per pixel and channel the sum of the old per-pixel kernel
/// (bias first, then the taps in order, wrapping) and the requantisation of
/// [`super::requant::row_plain`].
fn dw_run_plain(
    dst: &mut [u8],
    run: DwRun,
    w: &[i16],
    bias: &[i32],
    xzp: i32,
    rq: &super::requant::Requant,
) {
    let m = bias.len();
    for (i, d) in dst.chunks_exact_mut(m).enumerate() {
        let px = run.base + i * run.step;
        for ch in 0..m {
            let mut a = bias[ch];
            for &(rel, t) in run.taps {
                let x = i32::from(run.img[px + rel + ch]) - xzp;
                a = a.wrapping_add(x * i32::from(w[t * m + ch]));
            }
            d[ch] = super::requant::one(
                a,
                rq.add[ch],
                rq.mul,
                rq.scale[ch],
                rq.bias[ch],
                rq.inverse,
                rq.zp,
            );
        }
    }
}

/// NEON: `P` pixels by 16 channels in registers over all taps (each weight load serves `P`
/// pixels), then the requantisation of `requant::row_neon` in registers, instruction for
/// instruction, before the store. Integer accumulation is exact (and wraps like the plain twin)
/// in any order: `SMLAL` multiplies 16-bit lanes into 32 bits and adds without saturation.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn dw_run_neon_p<const P: usize>(
    dst: *mut u8,
    px0: usize,
    run: &DwRun,
    w: &[i16],
    bias: &[i32],
    xzp: i32,
    rq: &super::requant::Requant,
) {
    use std::arch::aarch64::*;
    let m = bias.len();
    let m16 = m / 16 * 16;
    let img = run.img.as_ptr();
    let vz8 = vdup_n_u8(xzp as u8);
    let vz16 = vdupq_n_u8(xzp as u8);
    let vm = vdupq_n_s32(rq.mul);
    let vi = vdupq_n_f32(rq.inverse);
    let vzp = vdupq_n_s32(rq.zp);
    let mut c0 = 0;
    while c0 < m16 {
        let b = [
            vld1q_s32(bias.as_ptr().add(c0)),
            vld1q_s32(bias.as_ptr().add(c0 + 4)),
            vld1q_s32(bias.as_ptr().add(c0 + 8)),
            vld1q_s32(bias.as_ptr().add(c0 + 12)),
        ];
        let mut acc = [b; P];
        for &(rel, t) in run.taps {
            let w0 = vld1q_s16(w.as_ptr().add(t * m + c0));
            let w1 = vld1q_s16(w.as_ptr().add(t * m + c0 + 8));
            for (p, a) in acc.iter_mut().enumerate() {
                let xv = vld1q_u8(img.add(px0 + p * run.step + rel + c0));
                // u8 - u8 as 16-bit two's complement: exact for differences in [-255, 255]
                let lo = vreinterpretq_s16_u16(vsubl_u8(vget_low_u8(xv), vz8));
                let hi = vreinterpretq_s16_u16(vsubl_high_u8(xv, vz16));
                a[0] = vmlal_s16(a[0], vget_low_s16(lo), vget_low_s16(w0));
                a[1] = vmlal_high_s16(a[1], lo, w0);
                a[2] = vmlal_s16(a[2], vget_low_s16(hi), vget_low_s16(w1));
                a[3] = vmlal_high_s16(a[3], hi, w1);
            }
        }
        let mut va = [vdupq_n_s32(0); 4];
        let mut vs = [vdupq_n_f32(0.0); 4];
        let mut vb = [vdupq_n_f32(0.0); 4];
        for k in 0..4 {
            va[k] = vld1q_s32(rq.add.as_ptr().add(c0 + 4 * k));
            vs[k] = vld1q_f32(rq.scale.as_ptr().add(c0 + 4 * k));
            vb[k] = vld1q_f32(rq.bias.as_ptr().add(c0 + 4 * k));
        }
        for (p, a) in acc.iter().enumerate() {
            let mut q = [vdupq_n_s32(0); 4];
            for k in 0..4 {
                // requant::row_neon's steps
                let t = vmulq_s32(vaddq_s32(a[k], va[k]), vm);
                let f = vaddq_f32(vmulq_f32(vcvtq_f32_s32(t), vs[k]), vb[k]);
                q[k] = vqaddq_s32(vcvtnq_s32_f32(vmulq_f32(f, vi)), vzp);
            }
            let h0 = vcombine_u16(vqmovun_s32(q[0]), vqmovun_s32(q[1]));
            let h1 = vcombine_u16(vqmovun_s32(q[2]), vqmovun_s32(q[3]));
            vst1q_u8(
                dst.add(p * m + c0),
                vcombine_u8(vqmovn_u16(h0), vqmovn_u16(h1)),
            );
        }
        c0 += 16;
    }
    // channels past the last 16: the plain arithmetic
    for p in 0..P {
        let px = px0 + p * run.step;
        for ch in m16..m {
            let mut a = bias[ch];
            for &(rel, t) in run.taps {
                let x = i32::from(*img.add(px + rel + ch)) - xzp;
                a = a.wrapping_add(x * i32::from(w[t * m + ch]));
            }
            *dst.add(p * m + ch) = super::requant::one(
                a,
                rq.add[ch],
                rq.mul,
                rq.scale[ch],
                rq.bias[ch],
                rq.inverse,
                rq.zp,
            );
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn dw_run_neon(
    dst: &mut [u8],
    run: DwRun,
    w: &[i16],
    bias: &[i32],
    xzp: i32,
    rq: &super::requant::Requant,
) {
    let m = bias.len();
    if m == 0 {
        return;
    }
    let cnt = dst.len() / m;
    assert_eq!(dst.len(), cnt * m);
    assert!(rq.add.len() >= m && rq.scale.len() >= m && rq.bias.len() >= m);
    if cnt == 0 {
        return;
    }
    let last = run.base + (cnt - 1) * run.step;
    for &(rel, t) in run.taps {
        assert!(last + rel + m <= run.img.len() && (t + 1) * m <= w.len());
    }
    let d = dst.as_mut_ptr();
    let mut i = 0;
    while i + 4 <= cnt {
        dw_run_neon_p::<4>(
            d.add(i * m),
            run.base + i * run.step,
            &run,
            w,
            bias,
            xzp,
            rq,
        );
        i += 4;
    }
    while i < cnt {
        dw_run_neon_p::<1>(
            d.add(i * m),
            run.base + i * run.step,
            &run,
            w,
            bias,
            xzp,
            rq,
        );
        i += 1;
    }
}

/// x86: `P` pixels by 16 channels over all taps, generic over `super::x86`, then the
/// requantisation of `requant::x86_eight` before the store. Taps go in pairs `(t1, t2)` (an odd
/// last tap is paired with a zero input and a zero weight, which adds 0):
/// * input `x - xzp` as 16-bit lanes: `cvt_u8_i16` (zero extension) minus `xzp` (`sub_i16`); both
///   are in [0, 255], so the difference in [-255, 255] is exact;
/// * `unpacklo_i16(d1, d2)` holds, per 128-bit half `h`, channels `8h + 0..3` of the two taps
///   interleaved, `unpackhi_i16` channels `8h + 4..7`; the weights are interleaved the same way;
/// * `madd_i16` of the two gives, per 32-bit lane, `d1 * w1 + d2 * w2` for one channel: products
///   at most 255 * 32768 in size, their sum below 2^24, exact (no saturation in `vpmaddwd`);
/// * `add_i32` accumulates modulo 2^32: the plain loop's wrapping sum (integer sums do not
///   depend on the order).
///
/// The "lo" accumulator thus holds channels `[0..3 | 8..11]`, the "hi" one `[4..7 | 12..15]`; the
/// bias is loaded in that arrangement and the sums are put back in channel order with
/// `permute2x128` (`0x20`: both low halves, `0x31`: both high halves).
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn dw_run_x86_p<V: super::x86::Simd, const P: usize>(
    dst: *mut u8,
    px0: usize,
    run: &DwRun,
    w: &[i16],
    bias: &[i32],
    xzp: i32,
    rq: &super::requant::Requant,
    rc: &super::requant::X86Consts<V>,
) {
    let m = bias.len();
    let m16 = m / 16 * 16;
    let img = run.img.as_ptr();
    let vxz = V::set1_i16(xzp as i16);
    let zero = V::zero_i();
    let wp = w.as_ptr().cast::<u8>();
    let mut c0 = 0;
    while c0 < m16 {
        let b0 = V::loadu_i(bias.as_ptr().add(c0).cast());
        let b1 = V::loadu_i(bias.as_ptr().add(c0 + 8).cast());
        let mut lo = [V::permute2x128::<0x20>(b0, b1); P];
        let mut hi = [V::permute2x128::<0x31>(b0, b1); P];
        // (macros, not closures: a closure would not inherit the CPU features)
        macro_rules! d {
            ($px:expr, $rel:expr) => {
                V::sub_i16(V::cvt_u8_i16(V::loadu_h(img.add($px + $rel + c0))), vxz)
            };
        }
        let (pairs, odd) = run.taps.as_chunks::<2>();
        for &[(r1, t1), (r2, t2)] in pairs {
            let w1 = V::loadu_i(wp.add(2 * (t1 * m + c0)));
            let w2 = V::loadu_i(wp.add(2 * (t2 * m + c0)));
            let (wl, wh) = (V::unpacklo_i16(w1, w2), V::unpackhi_i16(w1, w2));
            for p in 0..P {
                let px = px0 + p * run.step;
                let (d1, d2) = (d!(px, r1), d!(px, r2));
                lo[p] = V::add_i32(lo[p], V::madd_i16(V::unpacklo_i16(d1, d2), wl));
                hi[p] = V::add_i32(hi[p], V::madd_i16(V::unpackhi_i16(d1, d2), wh));
            }
        }
        if let [(r1, t1)] = *odd {
            let w1 = V::loadu_i(wp.add(2 * (t1 * m + c0)));
            let (wl, wh) = (V::unpacklo_i16(w1, zero), V::unpackhi_i16(w1, zero));
            for p in 0..P {
                let d1 = d!(px0 + p * run.step, r1);
                lo[p] = V::add_i32(lo[p], V::madd_i16(V::unpacklo_i16(d1, zero), wl));
                hi[p] = V::add_i32(hi[p], V::madd_i16(V::unpackhi_i16(d1, zero), wh));
            }
        }
        for p in 0..P {
            let a0 = V::permute2x128::<0x20>(lo[p], hi[p]);
            let a1 = V::permute2x128::<0x31>(lo[p], hi[p]);
            macro_rules! e {
                ($a:expr, $o:expr) => {
                    super::requant::x86_eight::<V>(
                        $a,
                        rq.add.as_ptr().add($o),
                        rq.scale.as_ptr().add($o),
                        rq.bias.as_ptr().add($o),
                        rc,
                    )
                };
            }
            super::requant::x86_bytes16::<V>(dst.add(p * m + c0), e!(a0, c0), e!(a1, c0 + 8));
        }
        c0 += 16;
    }
    // channels past the last 16: the plain arithmetic
    for p in 0..P {
        let px = px0 + p * run.step;
        for ch in m16..m {
            let mut a = bias[ch];
            for &(rel, t) in run.taps {
                let x = i32::from(*img.add(px + rel + ch)) - xzp;
                a = a.wrapping_add(x * i32::from(w[t * m + ch]));
            }
            *dst.add(p * m + ch) = super::requant::one(
                a,
                rq.add[ch],
                rq.mul,
                rq.scale[ch],
                rq.bias[ch],
                rq.inverse,
                rq.zp,
            );
        }
    }
}

/// [`dw_run_plain`] on x86 (bounds as in `dw_run_neon`); parameters the x86 requantisation does
/// not take ([`super::requant::x86_ok`]) and input zero points outside [0, 255] go to the plain
/// code.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn dw_run_x86<V: super::x86::Simd>(
    dst: &mut [u8],
    run: DwRun,
    w: &[i16],
    bias: &[i32],
    xzp: i32,
    rq: &super::requant::Requant,
) {
    let m = bias.len();
    if m == 0 {
        return;
    }
    if !super::requant::x86_ok(rq) || !(0..=255).contains(&xzp) {
        return dw_run_plain(dst, run, w, bias, xzp, rq);
    }
    let cnt = dst.len() / m;
    assert_eq!(dst.len(), cnt * m);
    assert!(rq.add.len() >= m && rq.scale.len() >= m && rq.bias.len() >= m);
    if cnt == 0 {
        return;
    }
    let last = run.base + (cnt - 1) * run.step;
    for &(rel, t) in run.taps {
        assert!(last + rel + m <= run.img.len() && (t + 1) * m <= w.len());
    }
    let rc = super::requant::x86_consts::<V>(rq);
    let d = dst.as_mut_ptr();
    let mut i = 0;
    while i + 4 <= cnt {
        let px = run.base + i * run.step;
        dw_run_x86_p::<V, 4>(d.add(i * m), px, &run, w, bias, xzp, rq, &rc);
        i += 4;
    }
    while i < cnt {
        let px = run.base + i * run.step;
        dw_run_x86_p::<V, 1>(d.add(i * m), px, &run, w, bias, xzp, rq, &rc);
        i += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn dw_run_avx2(
    dst: &mut [u8],
    run: DwRun,
    w: &[i16],
    bias: &[i32],
    xzp: i32,
    rq: &super::requant::Requant,
) {
    dw_run_x86::<super::x86::Avx2>(dst, run, w, bias, xzp, rq)
}

/// Whether [`dw_run`] may take its vector kernel on this CPU.
fn dw_simd() -> bool {
    let f = super::simd::features();
    (cfg!(target_arch = "aarch64") && f.neon)
        || (cfg!(target_arch = "x86_64") && f.avx2)
        || (cfg!(target_arch = "arm") && f.neon)
}

/// [`dw_run_plain`] on 32-bit Arm with NEON: the accumulators of some pixels at a time, then
/// [`super::requant::row`] per pixel. `false` when the kernel does not take the run.
#[cfg(target_arch = "arm")]
fn dw_run_neon32(
    dst: &mut [u8],
    run: DwRun,
    w: &[i16],
    bias: &[i32],
    xzp: i32,
    rq: &super::requant::Requant,
) -> bool {
    const PIXELS: usize = 8;
    let m = bias.len();
    if m == 0 || dst.is_empty() {
        return false;
    }
    let mut acc = vec![0i32; PIXELS.min(dst.len() / m) * m];
    for (i, d) in dst.chunks_mut(PIXELS * m).enumerate() {
        let base = run.base + i * PIXELS * run.step;
        let acc = &mut acc[..d.len()];
        // SAFETY: the caller passes `simd` only when NEON was detected; ranges are asserted inside.
        let done =
            unsafe { super::neon32::dw_run(acc, run.img, base, run.step, run.taps, w, bias, xzp) };
        if !done {
            // decided by the taps and the zero point: the first piece already says so
            return false;
        }
        for (a, d) in acc.chunks_exact(m).zip(d.chunks_exact_mut(m)) {
            super::requant::row(a, rq, d);
        }
    }
    true
}

/// Depthwise pixels of one interior run, requantised into `dst` (`m` bytes per pixel).
fn dw_run(
    simd: bool,
    dst: &mut [u8],
    run: DwRun,
    w: &[i16],
    bias: &[i32],
    xzp: i32,
    rq: &super::requant::Requant,
) {
    #[cfg(target_arch = "aarch64")]
    if simd {
        // SAFETY: the caller passes `simd` only when NEON was detected; every read range is
        // asserted inside.
        unsafe { dw_run_neon(dst, run, w, bias, xzp, rq) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if simd {
        // SAFETY: the caller passes `simd` only when AVX2 was detected; every read range is
        // asserted inside.
        unsafe { dw_run_avx2(dst, run, w, bias, xzp, rq) };
        return;
    }
    #[cfg(target_arch = "arm")]
    if simd && dw_run_neon32(dst, run, w, bias, xzp, rq) {
        return;
    }
    let _ = simd;
    dw_run_plain(dst, run, w, bias, xzp, rq)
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
                let per = super::units_per_task(total.div_ceil(CHUNK), t) * CHUNK;
                ctx.workers
                    .for_chunks(t, &mut out, per * m, &|ci, ch| work(ci * per, ch));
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
            let simd = dw_simd();
            // Output columns whose taps are all inside the image horizontally: `ox * sw - pl`
            // at or past column 0 and `ox * sw - pl + (kw - 1) * dw` before column w.
            let ox_lo = pl.div_ceil(sw).min(ow);
            let ox_hi = (w + pl)
                .checked_sub(1 + (p.kw - 1) * dw)
                .map_or(0, |r| (r / sw + 1).min(ow))
                .max(ox_lo);
            // Output pixels [g0, ...) over all images; each pixel on its own: inside a row the
            // interior columns go through `dw_run` with tap offsets computed once per row, the
            // columns at the edges one by one with their own tap lists.
            let work = |g0: usize, outs: &mut [u8]| {
                let mut tl: Vec<(usize, usize)> = Vec::with_capacity(taps);
                let mut rel: Vec<(usize, usize)> = Vec::with_capacity(taps);
                let npx = outs.len() / m;
                let mut r = 0;
                while r < npx {
                    let g = g0 + r;
                    let (b, oy, ox0) = (g / pix, g % pix / ow, g % ow);
                    let img = &xv[b * h * w * c..(b + 1) * h * w * c];
                    let end = ow.min(ox0 + npx - r);
                    let (lo, hi) = (ox_lo.clamp(ox0, end), ox_hi.clamp(ox0, end));
                    let mut edge = |ox: usize, dst: &mut [u8]| {
                        tl.clear();
                        for ky in 0..p.kh {
                            for kx in 0..p.kw {
                                if let Some((iy, ix)) = at(oy, ox, ky, kx) {
                                    tl.push(((iy * w + ix) * c, ky * p.kw + kx));
                                }
                            }
                        }
                        // one pixel, its taps as absolute offsets
                        let run = DwRun {
                            img,
                            base: 0,
                            step: 0,
                            taps: &tl,
                        };
                        dw_run(simd, dst, run, wd, &p.bias, xzp, &rq);
                    };
                    for ox in (ox0..lo).chain(hi.max(lo)..end) {
                        let o = (r + ox - ox0) * m;
                        edge(ox, &mut outs[o..o + m]);
                    }
                    if lo < hi {
                        rel.clear();
                        for ky in 0..p.kh {
                            let iy = (oy * sh + ky * dh) as isize - pt as isize;
                            if iy < 0 || iy as usize >= h {
                                continue;
                            }
                            for kx in 0..p.kw {
                                rel.push(((iy as usize * w + kx * dw) * c, ky * p.kw + kx));
                            }
                        }
                        let run = DwRun {
                            img,
                            base: (lo * sw - pl) * c,
                            step: sw * c,
                            taps: &rel,
                        };
                        let o = (r + lo - ox0) * m;
                        dw_run(
                            simd,
                            &mut outs[o..(r + hi - ox0) * m],
                            run,
                            wd,
                            &p.bias,
                            xzp,
                            &rq,
                        );
                    }
                    r += end - ox0;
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
                let per = super::units_per_task(total.div_ceil(DW_CHUNK), t) * DW_CHUNK;
                ctx.workers
                    .for_chunks(t, &mut out, per * m, &|ci, ch| work(ci * per, ch));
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
    use crate::ops::pool::Pool;
    use crate::workers::Workers;

    struct Rng(u32);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12345);
            self.0 >> 8
        }
    }

    #[test]
    fn depthwise_run_simd_twin_matches_plain() {
        let mut g = Rng(11);
        for m in [16usize, 48, 37, 5, 80, 33] {
            let img: Vec<u8> = (0..m * 400)
                .map(|i| match i % 13 {
                    0 => 0,
                    1 => 255,
                    _ => g.next() as u8,
                })
                .collect();
            let mut w: Vec<i16> = (0..m * 25).map(|_| (g.next() % 511) as i16 - 255).collect();
            w[0] = -255;
            w[1] = 255;
            let wx: Vec<i16> = (0..m * 25)
                .map(|i| [i16::MIN, i16::MAX, -1, 0, 255][i % 5])
                .collect();
            let bias: Vec<i32> = (0..m).map(|_| g.next() as i32 * 37 - 300_000_000).collect();
            let zeros = vec![0i32; m];
            let add: Vec<i32> = (0..m).map(|_| (g.next() as i32) >> 10).collect();
            let mut scale: Vec<f32> = (0..m).map(|_| (g.next() % 1000) as f32 * 1e-5).collect();
            scale[0] = f32::NAN;
            scale[1] = f32::INFINITY;
            scale[2] = -f32::INFINITY;
            scale[3] = 1e30;
            scale[4] = -0.0;
            let fbias: Vec<f32> = (0..m).map(|i| (i as f32 - 7.0) * 0.37).collect();
            let zb = vec![0.0f32; m];
            for (ntaps, step, cnt) in [
                (9usize, m, 9usize),
                (25, 2 * m, 7),
                (6, m, 4),
                (1, 3 * m, 5),
                (3, m, 0),
                (9, m, 1),
            ] {
                let taps: Vec<(usize, usize)> = (0..ntaps).map(|t| ((t * 7 % 11) * m, t)).collect();
                let run = DwRun {
                    img: &img,
                    base: m,
                    step,
                    taps: &taps,
                };
                for xzp in [0, 128, 255] {
                    for (add, mul, sc, bi, inverse, zp) in [
                        (&zeros, 1, &scale, &zb, 1.0f32, 0),
                        (&zeros, 1, &scale, &zb, 1.0, 255),
                        (&add, 16, &scale, &fbias, 0.37, 120),
                        (&zeros, 1, &scale, &fbias, 3.0, 7),
                    ] {
                        let rq = super::super::requant::Requant {
                            add,
                            mul,
                            scale: sc,
                            bias: bi,
                            inverse,
                            zp,
                        };
                        let mut a = vec![0u8; cnt * m];
                        let mut b = vec![1u8; cnt * m];
                        dw_run_plain(&mut a, run, &w, &bias, xzp, &rq);
                        dw_run(dw_simd(), &mut b, run, &w, &bias, xzp, &rq);
                        assert_eq!(a, b, "m {m} taps {ntaps} cnt {cnt} xzp {xzp} zp {zp}");
                        // the x86 kernel on the lane model, with these weights and with weights
                        // at the ends of i16 (beyond what a uint8 or int8 model can give)
                        for wt in [&w, &wx] {
                            let mut a = vec![0u8; cnt * m];
                            dw_run_plain(&mut a, run, wt, &bias, xzp, &rq);
                            let mut e = vec![3u8; cnt * m];
                            // SAFETY: the lane model touches only the slices, as asserted inside.
                            unsafe {
                                dw_run_x86::<crate::ops::x86::Emu>(&mut e, run, wt, &bias, xzp, &rq)
                            };
                            assert_eq!(a, e, "model m {m} taps {ntaps} cnt {cnt} xzp {xzp}");
                            #[cfg(target_arch = "x86_64")]
                            if super::super::simd::features().avx2 {
                                let mut h = vec![4u8; cnt * m];
                                // SAFETY: AVX2 was detected; read ranges are asserted inside.
                                unsafe { dw_run_avx2(&mut h, run, wt, &bias, xzp, &rq) };
                                assert_eq!(a, h, "avx2 m {m} taps {ntaps} cnt {cnt} xzp {xzp}");
                            }
                        }
                        // and the per-pixel path it replaces
                        let mut acc = vec![0i32; m];
                        let mut c = vec![2u8; cnt * m];
                        for (i, d) in c.chunks_exact_mut(m).enumerate() {
                            let tl: Vec<(usize, usize)> = taps
                                .iter()
                                .map(|&(r, t)| (run.base + i * step + r, t))
                                .collect();
                            dw_pixel_plain(&mut acc, &img, &tl, &w, &bias, xzp);
                            super::super::requant::row_plain(&acc, &rq, d);
                        }
                        assert_eq!(a, c, "m {m} taps {ntaps} cnt {cnt}");
                    }
                }
            }
        }
    }

    /// The whole depthwise operator against the formula, pixel by pixel, over kernel sizes,
    /// strides, dilations, asymmetric pads, channel counts, both layouts and thread counts.
    #[test]
    fn depthwise_conv_matches_reference() {
        let mut g = Rng(5);
        let mut cases = Vec::new();
        for (kh, kw) in [(3usize, 3usize), (5, 5), (1, 1), (3, 1), (1, 5)] {
            for (sh, sw) in [(1usize, 1usize), (2, 2), (1, 2)] {
                for (dh, dw) in [(1usize, 1usize), (2, 1)] {
                    for pads in [
                        [1usize, 1, 1, 1],
                        [2, 2, 2, 2],
                        [0, 0, 0, 0],
                        [0, 2, 1, 0],
                        [3, 0, 0, 3],
                    ] {
                        for m in [16usize, 21, 48] {
                            cases.push((kh, kw, sh, sw, dh, dw, pads, m, 7usize, 11usize, 1usize));
                        }
                    }
                }
            }
        }
        // large enough to be split over threads, cuts falling inside rows
        cases.push((5, 5, 1, 1, 1, 1, [2, 2, 2, 2], 48, 33, 67, 2));
        cases.push((3, 3, 2, 2, 1, 1, [1, 1, 1, 1], 96, 31, 129, 1));
        for (ci, &(kh, kw, sh, sw, dh, dw, pads, m, h, wd, n)) in cases.iter().enumerate() {
            if h + pads[0] + pads[2] < (kh - 1) * dh + 1
                || wd + pads[1] + pads[3] < (kw - 1) * dw + 1
            {
                continue;
            }
            let channels_last = ci % 2 == 0;
            let attrs = ConvAttrs {
                kernel: Some(vec![kh, kw]),
                strides: vec![sh, sw],
                dilations: vec![dh, dw],
                pads: Some(pads.to_vec()),
                group: m,
                channels_last,
                valid: false,
            };
            let wv: Vec<i8> = (0..m * kh * kw).map(|_| g.next() as i8).collect();
            let wzp: Vec<i8> = (0..m).map(|i| [0i8, -128, 127, 3][i % 4]).collect();
            let bias: Vec<i32> = (0..m).map(|_| g.next() as i32 % 100_000).collect();
            let wt = Tensor {
                shape: vec![m, 1, kh, kw],
                data: Data::I8(wv.clone()),
            };
            let wzpt = Tensor {
                shape: vec![m],
                data: Data::I8(wzp.clone()),
            };
            let bt = Tensor {
                shape: vec![m],
                data: Data::I32(bias.clone()),
            };
            let mut consts: Vec<Option<&Tensor>> = vec![None; 9];
            consts[3] = Some(&wt);
            consts[5] = Some(&wzpt);
            consts[8] = Some(&bt);
            let prep = Prepared::new(&attrs, &consts, "t").unwrap();
            let xs: Vec<u8> = (0..n * h * wd * m)
                .map(|i| {
                    if ci % 5 == 0 && i % 3 == 0 {
                        255
                    } else {
                        g.next() as u8
                    }
                })
                .collect();
            let xzp = [0u8, 128, 255, 17][ci % 4];
            let yzp = [0u8, 255, 128, 3][(ci / 4) % 4];
            let x_scale = 0.02f32;
            let w_scale: Vec<f32> = (0..m).map(|i| 0.003 + i as f32 * 1e-4).collect();
            let y_scale = 0.05f32;
            let xshape = if channels_last {
                vec![n, h, wd, m]
            } else {
                vec![n, m, h, wd]
            };
            let xdata = if channels_last {
                xs.clone()
            } else {
                let mut t = vec![0u8; xs.len()];
                for b in 0..n {
                    for i in 0..h * wd {
                        for ch in 0..m {
                            t[(b * m + ch) * h * wd + i] = xs[(b * h * wd + i) * m + ch];
                        }
                    }
                }
                t
            };
            let xt = Tensor {
                shape: xshape,
                data: Data::U8(xdata),
            };
            let f = |v: f32| Tensor {
                shape: vec![],
                data: Data::F32(vec![v]),
            };
            let u = |v: u8| Tensor {
                shape: vec![],
                data: Data::U8(vec![v]),
            };
            let (xst, xzt, yst, yzt) = (f(x_scale), u(xzp), f(y_scale), u(yzp));
            let wst = Tensor {
                shape: vec![m],
                data: Data::F32(w_scale.clone()),
            };
            let inputs: Vec<Option<&Tensor>> = vec![
                Some(&xt),
                Some(&xst),
                Some(&xzt),
                Some(&wt),
                Some(&wst),
                Some(&wzpt),
                Some(&yst),
                Some(&yzt),
                Some(&bt),
            ];
            let oh = (h + pads[0] + pads[2] - ((kh - 1) * dh + 1)) / sh + 1;
            let ow = (wd + pads[1] + pads[3] - ((kw - 1) * dw + 1)) / sw + 1;
            // the reference, NHWC
            let mut want = vec![0u8; n * oh * ow * m];
            for b in 0..n {
                for oy in 0..oh {
                    for ox in 0..ow {
                        for ch in 0..m {
                            let mut a = bias[ch];
                            for ky in 0..kh {
                                for kx in 0..kw {
                                    let iy = (oy * sh + ky * dh) as isize - pads[0] as isize;
                                    let ix = (ox * sw + kx * dw) as isize - pads[1] as isize;
                                    if iy < 0 || ix < 0 || iy as usize >= h || ix as usize >= wd {
                                        continue;
                                    }
                                    let xv = i32::from(
                                        xs[((b * h + iy as usize) * wd + ix as usize) * m + ch],
                                    ) - i32::from(xzp);
                                    let wv = i32::from(wv[ch * kh * kw + ky * kw + kx])
                                        - i32::from(wzp[ch]);
                                    a = a.wrapping_add(xv * wv);
                                }
                            }
                            let s = (x_scale * w_scale[ch]) / y_scale;
                            want[((b * oh + oy) * ow + ox) * m + ch] =
                                super::super::requant::one(a, 0, 1, s, 0.0, 1.0, i32::from(yzp));
                        }
                    }
                }
            }
            for threads in [1usize, 3] {
                let mut pool = Pool::default();
                let mut workers = Workers::new(threads);
                let mut ctx = Ctx {
                    pool: &mut pool,
                    threads,
                    workers: &mut workers,
                };
                let got = qlinear_conv(&attrs, Some(&prep), &inputs, &mut ctx).unwrap();
                let Data::U8(gv) = &got.data else { panic!() };
                let gv: Vec<u8> = if channels_last {
                    gv.clone()
                } else {
                    let mut t = vec![0u8; gv.len()];
                    for b in 0..n {
                        for i in 0..oh * ow {
                            for ch in 0..m {
                                t[(b * oh * ow + i) * m + ch] = gv[(b * m + ch) * oh * ow + i];
                            }
                        }
                    }
                    t
                };
                assert_eq!(gv, want, "case {ci} {:?} threads {threads}", cases[ci]);
            }
        }
    }
}
