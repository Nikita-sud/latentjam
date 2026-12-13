// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Normalisation, reductions, softmax and GELU, with the summation order of ORT 1.26 on Arm.
//!
//! ORT's scalar C++ loops (LayerNorm, the ReduceL2 update) are compiled by GCC with
//! `-ffp-contract=fast`, so `acc += x * x` becomes one fused multiply-add; the code below does
//! the same with `f32::mul_add`.

use super::mathfn;
use super::shape::norm_axis;
use super::Ctx;
use crate::error::{rt, Result};
use crate::tensor::{Data, Tensor};

fn f32s(t: &Tensor, what: &str) -> Result<Vec<f32>> {
    match &t.data {
        Data::F32(v) => Ok(v.clone()),
        _ => rt(format!("{what} must be float")),
    }
}

pub(crate) fn softmax(x: &Tensor, axis: i64, ctx: &mut Ctx) -> Result<Tensor> {
    let Data::F32(v) = &x.data else {
        return rt("Softmax needs float input");
    };
    let rank = x.shape.len();
    let axis = norm_axis(axis, rank.max(1))?;
    let mut out = ctx.pool.f32(v.len());
    if rank == 0 {
        out[0] = 1.0;
        return Ok(Tensor {
            shape: x.shape.clone(),
            data: Data::F32(out),
        });
    }
    let d = x.shape[axis];
    let inner: usize = x.shape[axis + 1..].iter().product();
    let outer: usize = x.shape[..axis].iter().product();
    if inner == 1 {
        out.copy_from_slice(v);
        if d > 0 {
            for row in out.chunks_mut(d) {
                mathfn::softmax_row(row);
            }
        }
    } else {
        let mut row = vec![0.0f32; d];
        for o in 0..outer {
            for i in 0..inner {
                for j in 0..d {
                    row[j] = v[(o * d + j) * inner + i];
                }
                mathfn::softmax_row(&mut row);
                for j in 0..d {
                    out[(o * d + j) * inner + i] = row[j];
                }
            }
        }
    }
    Ok(Tensor {
        shape: x.shape.clone(),
        data: Data::F32(out),
    })
}

/// One LayerNormalization row, as ORT's `ComputeJob` (float accumulators, GCC contraction).
#[inline]
pub(crate) fn layer_norm_row(
    x: &[f32],
    out: &mut [f32],
    scale: &[f32],
    bias: Option<&[f32]>,
    eps: f32,
) {
    let mut mean = 0.0f32;
    let mut ms = 0.0f32;
    for &v in x {
        mean += v;
        ms = v.mul_add(v, ms);
    }
    layer_norm_finish(x, out, scale, bias, eps, mean, ms);
}

/// Eight rows of [`layer_norm_row`] at once: the same sequential sums per row, interleaved so the
/// eight dependency chains overlap.
#[allow(clippy::needless_range_loop)]
fn layer_norm_rows8(x: &[f32], out: &mut [f32], scale: &[f32], bias: Option<&[f32]>, eps: f32) {
    const R: usize = 8;
    let n = x.len() / R;
    let rows: [&[f32]; R] = std::array::from_fn(|r| &x[r * n..(r + 1) * n]);
    let mut mean = [0.0f32; R];
    let mut ms = [0.0f32; R];
    for i in 0..n {
        for r in 0..R {
            let v = rows[r][i];
            mean[r] += v;
            ms[r] = v.mul_add(v, ms[r]);
        }
    }
    for (r, o) in out.chunks_exact_mut(n).enumerate() {
        layer_norm_finish(rows[r], o, scale, bias, eps, mean[r], ms[r]);
    }
}

fn layer_norm_finish(
    x: &[f32],
    out: &mut [f32],
    scale: &[f32],
    bias: Option<&[f32]>,
    eps: f32,
    sum: f32,
    ms: f32,
) {
    let nf = x.len() as f32;
    let mean = sum / nf;
    let var = (-mean).mul_add(mean, ms / nf);
    let denom = (var + eps).sqrt();
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        // SAFETY: NEON was detected at run time; lengths are checked inside.
        unsafe { layer_norm_tail_neon(x, out, scale, bias, mean, denom) };
        return;
    }
    layer_norm_tail(x, out, scale, bias, mean, denom)
}

/// `out = ((x - mean) / denom) * scale (+ bias, fused)`. The portable twin.
fn layer_norm_tail(
    x: &[f32],
    out: &mut [f32],
    scale: &[f32],
    bias: Option<&[f32]>,
    mean: f32,
    denom: f32,
) {
    let n = x.len();
    match bias {
        Some(b) => {
            for i in 0..n {
                out[i] = ((x[i] - mean) / denom).mul_add(scale[i], b[i]);
            }
        }
        None => {
            for i in 0..n {
                out[i] = (x[i] - mean) / denom * scale[i];
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn layer_norm_tail_neon(
    x: &[f32],
    out: &mut [f32],
    scale: &[f32],
    bias: Option<&[f32]>,
    mean: f32,
    denom: f32,
) {
    use std::arch::aarch64::*;
    let n = x.len();
    assert!(out.len() >= n && scale.len() >= n && bias.is_none_or(|b| b.len() >= n));
    let (vm, vd) = (vdupq_n_f32(mean), vdupq_n_f32(denom));
    let mut i = 0;
    while i + 4 <= n {
        let t = vdivq_f32(vsubq_f32(vld1q_f32(x.as_ptr().add(i)), vm), vd);
        let s = vld1q_f32(scale.as_ptr().add(i));
        let r = match bias {
            Some(b) => vfmaq_f32(vld1q_f32(b.as_ptr().add(i)), t, s),
            None => vmulq_f32(t, s),
        };
        vst1q_f32(out.as_mut_ptr().add(i), r);
        i += 4;
    }
    layer_norm_tail(
        &x[i..n],
        &mut out[i..n],
        &scale[i..n],
        bias.map(|b| &b[i..n]),
        mean,
        denom,
    );
}

pub(crate) fn layer_norm(
    x: &Tensor,
    scale: &Tensor,
    bias: Option<&Tensor>,
    axis: i64,
    eps: f32,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let Data::F32(v) = &x.data else {
        return rt("LayerNormalization needs float input");
    };
    let rank = x.shape.len();
    let axis = norm_axis(axis, rank)?;
    let n: usize = x.shape[axis..].iter().product();
    let sv = f32s(scale, "LayerNormalization scale")?;
    let bv = bias
        .map(|b| f32s(b, "LayerNormalization bias"))
        .transpose()?;
    if sv.len() != n || bv.as_ref().is_some_and(|b| b.len() != n) {
        return rt("LayerNormalization scale/bias broadcasting other than over the normalised axes is not supported");
    }
    let mut out = ctx.pool.f32_dirty(v.len());
    if n > 0 {
        let mut xc = v.chunks_exact(8 * n);
        let mut oc = out.chunks_exact_mut(8 * n);
        for (xr, or) in (&mut xc).zip(&mut oc) {
            layer_norm_rows8(xr, or, &sv, bv.as_deref(), eps);
        }
        for (xr, or) in xc
            .remainder()
            .chunks(n)
            .zip(oc.into_remainder().chunks_mut(n))
        {
            layer_norm_row(xr, or, &sv, bv.as_deref(), eps);
        }
    }
    Ok(Tensor {
        shape: x.shape.clone(),
        data: Data::F32(out),
    })
}

#[allow(clippy::needless_range_loop)]
pub(crate) fn reduce_l2(
    x: &Tensor,
    axes_attr: Option<&[i64]>,
    axes_in: Option<&Tensor>,
    keepdims: bool,
    noop_with_empty_axes: bool,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let Data::F32(v) = &x.data else {
        return rt("ReduceL2 needs float input");
    };
    let rank = x.shape.len();
    let axes: Vec<i64> = match (axes_attr, axes_in) {
        (Some(a), _) => a.to_vec(),
        (None, Some(t)) => t.to_i64_vec()?,
        (None, None) => Vec::new(),
    };
    if axes.is_empty() && noop_with_empty_axes {
        let mut out = ctx.pool.f32(v.len());
        out.copy_from_slice(v);
        return Ok(Tensor {
            shape: x.shape.clone(),
            data: Data::F32(out),
        });
    }
    let mut red = vec![axes.is_empty(); rank];
    for &a in &axes {
        red[norm_axis(a, rank)?] = true;
    }
    // Only trailing contiguous reductions are needed here; others go through a gather.
    let mut shape = Vec::new();
    for d in 0..rank {
        if !red[d] {
            shape.push(x.shape[d]);
        } else if keepdims {
            shape.push(1);
        }
    }
    let trailing = (0..rank).all(|d| !red[d] || (d..rank).all(|e| red[e]));
    let kept: usize = (0..rank).filter(|&d| !red[d]).map(|d| x.shape[d]).product();
    let mut out = ctx.pool.f32(kept);
    if trailing {
        let n: usize = (0..rank).filter(|&d| red[d]).map(|d| x.shape[d]).product();
        // one sequential fma chain per row; eight rows side by side so the chains overlap
        const R: usize = 8;
        let mut o0 = 0;
        while o0 + R <= kept {
            let rows: [&[f32]; R] = std::array::from_fn(|r| &v[(o0 + r) * n..(o0 + r + 1) * n]);
            let mut acc = [0.0f32; R];
            for i in 0..n {
                for r in 0..R {
                    let e = rows[r][i];
                    acc[r] = e.mul_add(e, acc[r]);
                }
            }
            for r in 0..R {
                out[o0 + r] = acc[r].sqrt();
            }
            o0 += R;
        }
        for (o, r) in out.iter_mut().enumerate().skip(o0) {
            let mut acc = 0.0f32;
            for &e in &v[o * n..(o + 1) * n] {
                acc = e.mul_add(e, acc);
            }
            *r = acc.sqrt();
        }
    } else {
        // General case: sum over the reduced index set in row-major order.
        let mut acc = vec![0.0f32; kept];
        let mut idx = vec![0usize; rank];
        for &e in v.iter() {
            let mut o = 0usize;
            for d in 0..rank {
                if !red[d] {
                    o = o * x.shape[d] + idx[d];
                }
            }
            acc[o] = e.mul_add(e, acc[o]);
            for d in (0..rank).rev() {
                idx[d] += 1;
                if idx[d] < x.shape[d] {
                    break;
                }
                idx[d] = 0;
            }
        }
        for (o, a) in out.iter_mut().zip(acc) {
            *o = a.sqrt();
        }
    }
    Ok(Tensor {
        shape,
        data: Data::F32(out),
    })
}

pub(crate) fn global_average_pool(x: &Tensor, ctx: &mut Ctx) -> Result<Tensor> {
    let Data::F32(v) = &x.data else {
        return rt("GlobalAveragePool needs float input");
    };
    if x.shape.len() < 3 {
        return rt("GlobalAveragePool needs N x C x spatial input");
    }
    let nc = x.shape[0] * x.shape[1];
    let size: usize = x.shape[2..].iter().product();
    let mut out = ctx.pool.f32(nc);
    let sf = size as f32;
    for (c, o) in out.iter_mut().enumerate() {
        let src = &v[c * size..(c + 1) * size];
        let mut lanes = [0.0f32; 4];
        let mut i = 0;
        while size - i >= 4 {
            for l in 0..4 {
                lanes[l] += src[i + l];
            }
            i += 4;
        }
        let mut r = (lanes[0] + lanes[1]) + (lanes[2] + lanes[3]);
        while i < size {
            r += src[i];
            i += 1;
        }
        *o = r / sf;
    }
    let mut shape = x.shape[..2].to_vec();
    shape.extend(std::iter::repeat_n(1, x.shape.len() - 2));
    Ok(Tensor {
        shape,
        data: Data::F32(out),
    })
}

/// com.microsoft Gelu (erf form) as `MlasGeluErfKernel`.
pub(crate) fn gelu(x: &Tensor, ctx: &mut Ctx) -> Result<Tensor> {
    let Data::F32(v) = &x.data else {
        return rt("Gelu needs float input");
    };
    let mut out = ctx.pool.f32(v.len());
    gelu_slice(v, &mut out);
    Ok(Tensor {
        shape: x.shape.clone(),
        data: Data::F32(out),
    })
}

#[inline(always)]
fn gelu_one(a: f32) -> f32 {
    let e = mathfn::erf(a * std::f32::consts::FRAC_1_SQRT_2);
    0.5f32 * a * (e + 1.0f32)
}

/// The portable twin.
fn gelu_plain(v: &[f32], out: &mut [f32]) {
    for (o, &a) in out.iter_mut().zip(v) {
        *o = gelu_one(a);
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn gelu_neon(v: &[f32], out: &mut [f32]) {
    use std::arch::aarch64::*;
    let n = v.len().min(out.len());
    let mut i = 0;
    let one = |a: float32x4_t| {
        let e = mathfn::erf_neon(vmulq_f32(a, vdupq_n_f32(std::f32::consts::FRAC_1_SQRT_2)));
        vmulq_f32(
            vmulq_f32(vdupq_n_f32(0.5), a),
            vaddq_f32(e, vdupq_n_f32(1.0)),
        )
    };
    // four independent vectors per step: the long polynomial chains overlap
    while i + 16 <= n {
        let p = v.as_ptr().add(i);
        let r0 = one(vld1q_f32(p));
        let r1 = one(vld1q_f32(p.add(4)));
        let r2 = one(vld1q_f32(p.add(8)));
        let r3 = one(vld1q_f32(p.add(12)));
        let o = out.as_mut_ptr().add(i);
        vst1q_f32(o, r0);
        vst1q_f32(o.add(4), r1);
        vst1q_f32(o.add(8), r2);
        vst1q_f32(o.add(12), r3);
        i += 16;
    }
    while i + 4 <= n {
        let a = vld1q_f32(v.as_ptr().add(i));
        let e = mathfn::erf_neon(vmulq_f32(a, vdupq_n_f32(std::f32::consts::FRAC_1_SQRT_2)));
        let r = vmulq_f32(
            vmulq_f32(vdupq_n_f32(0.5), a),
            vaddq_f32(e, vdupq_n_f32(1.0)),
        );
        vst1q_f32(out.as_mut_ptr().add(i), r);
        i += 4;
    }
    gelu_plain(&v[i..n], &mut out[i..n]);
}

fn gelu_slice(v: &[f32], out: &mut [f32]) {
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        // SAFETY: NEON was detected at run time; the loop stays inside both slices.
        unsafe { gelu_neon(v, out) };
        return;
    }
    gelu_plain(v, out)
}

#[cfg(test)]
mod gelu_tests {
    use super::*;

    #[test]
    fn layer_norm_simd_twin_matches_plain() {
        let x: Vec<f32> = (0..259)
            .map(|i| ((i * 7919) % 401) as f32 * 0.021 - 4.0)
            .collect();
        let sc: Vec<f32> = (0..259).map(|i| 0.5 + i as f32 * 0.003).collect();
        let b: Vec<f32> = (0..259).map(|i| i as f32 * -0.01).collect();
        for bias in [Some(&b[..]), None] {
            let mut q = vec![0.0f32; 259];
            layer_norm_row(&x, &mut q, &sc, bias, 1e-12);
            let mut r = vec![0.0f32; 259];
            let (mean, denom) = {
                let mut mean = 0.0f32;
                let mut ms = 0.0f32;
                for &v in &x {
                    mean += v;
                    ms = v.mul_add(v, ms);
                }
                mean /= 259.0;
                (mean, ((-mean).mul_add(mean, ms / 259.0) + 1e-12).sqrt())
            };
            layer_norm_tail(&x, &mut r, &sc, bias, mean, denom);
            assert_eq!(
                q.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                r.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn gelu_simd_twin_matches_plain() {
        let mut v: Vec<f32> = (0..20001).map(|i| (i as f32 - 10000.0) * 7e-4).collect();
        v.extend([
            f32::NAN,
            f32::INFINITY,
            -f32::INFINITY,
            0.0,
            -0.0,
            1e-30,
            -1e-30,
            3.925 * std::f32::consts::SQRT_2,
            0.921875 * std::f32::consts::SQRT_2,
            1e30,
        ]);
        v.extend((0..4000).map(|i| f32::from_bits(0x3f00_0000 + i * 977)));
        let mut a = vec![0.0f32; v.len()];
        let mut b = vec![0.0f32; v.len()];
        gelu_plain(&v, &mut a);
        gelu_slice(&v, &mut b);
        for i in 0..v.len() {
            assert_eq!(a[i].to_bits(), b[i].to_bits(), "x = {}", v[i]);
        }
    }
}
