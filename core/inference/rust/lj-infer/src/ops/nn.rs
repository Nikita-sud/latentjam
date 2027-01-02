// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Normalisation, reductions, softmax and GELU, with the summation order of ORT 1.26 on Arm.
//!
//! Sums of squares (LayerNorm, ReduceL2) are one sequential float chain per row, as ORT's scalar
//! loops. Whether each step is `fma(x, x, acc)` or `acc + (x * x)` depends on the compiler that
//! built ORT and on the node, and is decided when the model loads (a [`Rounding`] per node; see
//! [`crate::Contraction`]):
//!
//! * ReduceL2: separate under `Clang` (the phone), fused under `Gcc`. Measured on the audio model
//!   against the phone's own analysis golden (96 lossless files): the fused chain put the norm one
//!   unit in the last place away in 31 of 288 windows of real music, and 30 of 96 track vectors
//!   off the phone's bits (by at most 2.98e-8 per component); separate, 96 of 96 equal.
//! * LayerNormalization: fused in both builds, except for a node ORT runs as
//!   SkipLayerNormalization, whose squares are separate under `Clang`.
//!
//! The final `t * scale + bias` of LayerNorm is fused in both builds.

use super::mathfn;
use super::shape::norm_axis;
use super::simd::fma;
use super::Ctx;
use crate::contraction::Rounding;
use crate::error::{rt, Result};
use crate::tensor::{Data, Tensor};

fn f32s(t: &Tensor, what: &str) -> Result<Vec<f32>> {
    match &t.data {
        Data::F32(v) => Ok(v.clone()),
        _ => rt(format!("{what} must be float")),
    }
}

/// One step of a sum of squares: `fma(x, x, acc)` when `FUSED`, else `acc + (x * x)`.
#[inline(always)]
fn add_square<const FUSED: bool>(acc: f32, x: f32) -> f32 {
    if FUSED {
        fma(x, x, acc)
    } else {
        acc + x * x
    }
}

pub(crate) fn softmax(x: &Tensor, axis: i64, ctx: &mut Ctx) -> Result<Tensor> {
    let Data::F32(v) = &x.data else {
        return rt("Softmax needs float input");
    };
    let rank = x.shape.len();
    let axis = norm_axis(axis, rank.max(1))?;
    let mut out = ctx.pool.f32_dirty(v.len());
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
        if let Some(rows) = v.len().checked_div(d) {
            // row by row
            super::par_rows(ctx, &mut out, rows, d, 1, super::COST_POLY, &|r0, o| {
                o.copy_from_slice(&v[r0 * d..r0 * d + o.len()]);
                for row in o.chunks_mut(d) {
                    mathfn::softmax_row(row);
                }
            });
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

/// One LayerNormalization row, as ORT's `ComputeJob`: float accumulators, the squares summed
/// fused or not as `FUSED` says.
#[inline(always)]
fn layer_norm_row<const FUSED: bool>(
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
        ms = add_square::<FUSED>(ms, v);
    }
    layer_norm_finish(x, out, scale, bias, eps, mean, ms);
}

/// Eight rows of [`layer_norm_row`] at once: the same sequential sums per row, interleaved so the
/// eight dependency chains overlap.
#[allow(clippy::needless_range_loop)]
#[inline(always)]
fn layer_norm_rows8<const FUSED: bool>(
    x: &[f32],
    out: &mut [f32],
    scale: &[f32],
    bias: Option<&[f32]>,
    eps: f32,
) {
    const R: usize = 8;
    let n = x.len() / R;
    let rows: [&[f32]; R] = std::array::from_fn(|r| &x[r * n..(r + 1) * n]);
    let mut mean = [0.0f32; R];
    let mut ms = [0.0f32; R];
    for i in 0..n {
        for r in 0..R {
            let v = rows[r][i];
            mean[r] += v;
            ms[r] = add_square::<FUSED>(ms[r], v);
        }
    }
    for (r, o) in out.chunks_exact_mut(n).enumerate() {
        layer_norm_finish(rows[r], o, scale, bias, eps, mean[r], ms[r]);
    }
}

/// Whole rows of `n`: eight at a time, then one by one.
#[inline(always)]
fn layer_norm_rows_body<const FUSED: bool>(
    x: &[f32],
    out: &mut [f32],
    n: usize,
    scale: &[f32],
    bias: Option<&[f32]>,
    eps: f32,
) {
    let mut xc = x.chunks_exact(8 * n);
    let mut oc = out.chunks_exact_mut(8 * n);
    for (xr, or) in (&mut xc).zip(&mut oc) {
        layer_norm_rows8::<FUSED>(xr, or, scale, bias, eps);
    }
    for (xr, or) in xc
        .remainder()
        .chunks(n)
        .zip(oc.into_remainder().chunks_mut(n))
    {
        layer_norm_row::<FUSED>(xr, or, scale, bias, eps);
    }
}

super::simd::fma_compiled! {
    /// [`layer_norm_rows_body`], with fused instructions where the CPU has them.
    fn layer_norm_rows / layer_norm_rows_fma<const FUSED: bool> = layer_norm_rows_body(
        x: &[f32],
        out: &mut [f32],
        n: usize,
        scale: &[f32],
        bias: Option<&[f32]>,
        eps: f32,
    )
}

#[inline(always)]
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
    let var = fma(-mean, mean, ms / nf);
    let denom = (var + eps).sqrt();
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        // SAFETY: NEON was detected at run time; lengths are checked inside.
        unsafe { layer_norm_tail_neon(x, out, scale, bias, mean, denom) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        let f = super::simd::features();
        if f.avx512_vnni {
            // SAFETY: the AVX-512 set was detected at run time; lengths are checked inside.
            unsafe { layer_norm_tail_avx512(x, out, scale, bias, mean, denom) };
            return;
        }
        if bias.is_some() && f.avx2_fma {
            // SAFETY: AVX2 and FMA were detected at run time; lengths are checked inside.
            unsafe { layer_norm_tail_avx2_fma(x, out, scale, bias, mean, denom) };
            return;
        }
        if bias.is_none() && f.avx2 {
            // SAFETY: AVX2 was detected at run time; lengths are checked inside.
            unsafe { layer_norm_tail_avx2(x, out, scale, bias, mean, denom) };
            return;
        }
    }
    layer_norm_tail(x, out, scale, bias, mean, denom)
}

/// x86 twin of [`layer_norm_tail`], one vector at a time: `t = div_f(sub_f(x, mean), denom)`
/// (two IEEE operations in the plain order), then `fmadd_f(t, scale, bias)` (one rounding, the
/// plain `mul_add`; needs FMA) or `mul_f(t, scale)`.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn layer_norm_tail_x86<V: super::wide::Wide>(
    x: &[f32],
    out: &mut [f32],
    scale: &[f32],
    bias: Option<&[f32]>,
    mean: f32,
    denom: f32,
) {
    let n = x.len();
    assert!(out.len() >= n && scale.len() >= n && bias.is_none_or(|b| b.len() >= n));
    let (vm, vd) = (V::set1_f(mean), V::set1_f(denom));
    let mut i = 0;
    while i + V::W <= n {
        let t = V::div_f(V::sub_f(V::loadu_f(x.as_ptr().add(i)), vm), vd);
        let sc = V::loadu_f(scale.as_ptr().add(i));
        let r = match bias {
            Some(b) => V::fmadd_f(t, sc, V::loadu_f(b.as_ptr().add(i))),
            None => V::mul_f(t, sc),
        };
        V::storeu_f(out.as_mut_ptr().add(i), r);
        i += V::W;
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

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma,avx512f,avx512bw,avx512dq,avx512vl,avx512vnni")]
unsafe fn layer_norm_tail_avx512(
    x: &[f32],
    out: &mut [f32],
    scale: &[f32],
    bias: Option<&[f32]>,
    mean: f32,
    denom: f32,
) {
    layer_norm_tail_x86::<super::wide::Avx512>(x, out, scale, bias, mean, denom)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn layer_norm_tail_avx2_fma(
    x: &[f32],
    out: &mut [f32],
    scale: &[f32],
    bias: Option<&[f32]>,
    mean: f32,
    denom: f32,
) {
    layer_norm_tail_x86::<super::x86::Avx2>(x, out, scale, bias, mean, denom)
}

/// The same without a bias: no fused step, so AVX2 alone.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn layer_norm_tail_avx2(
    x: &[f32],
    out: &mut [f32],
    scale: &[f32],
    bias: Option<&[f32]>,
    mean: f32,
    denom: f32,
) {
    debug_assert!(bias.is_none());
    layer_norm_tail_x86::<super::x86::Avx2>(x, out, scale, None, mean, denom)
}

/// `out = ((x - mean) / denom) * scale (+ bias, fused)`. The portable twin.
#[inline(always)]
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
                out[i] = fma((x[i] - mean) / denom, scale[i], b[i]);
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

/// `LayerNormalization` over rows of `scale.len()` elements.
pub(crate) struct RowNorm<'a> {
    pub scale: &'a [f32],
    pub bias: Option<&'a [f32]>,
    pub eps: f32,
    pub squares: Rounding,
}

impl RowNorm<'_> {
    /// Whole rows, eight at a time and the rest one by one (each row's sums are its own).
    pub(crate) fn rows(&self, x: &[f32], out: &mut [f32]) {
        let n = self.scale.len();
        if self.squares == Rounding::Fused {
            layer_norm_rows::<true>(x, out, n, self.scale, self.bias, self.eps);
        } else {
            layer_norm_rows::<false>(x, out, n, self.scale, self.bias, self.eps);
        }
    }
}

pub(crate) fn layer_norm(
    x: &Tensor,
    scale: &Tensor,
    bias: Option<&Tensor>,
    axis: i64,
    eps: f32,
    squares: Rounding,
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
    if let Some(nrows) = v.len().checked_div(n) {
        let norm = RowNorm {
            scale: &sv,
            bias: bv.as_deref(),
            eps,
            squares,
        };
        // whole rows, eight at a time; pieces of a multiple of eight rows, so the rows go through
        // the same kernels whatever the thread count (each row's sums are its own either way)
        let rows = |r0: usize, o: &mut [f32]| norm.rows(&v[r0 * n..r0 * n + o.len()], o);
        super::par_rows(ctx, &mut out, nrows, n, 8, super::COST_DIV, &rows);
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
    squares: Rounding,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let Data::F32(v) = &x.data else {
        return rt("ReduceL2 needs float input");
    };
    if squares == Rounding::Fused {
        reduce_l2_with::<true>(
            v,
            &x.shape,
            axes_attr,
            axes_in,
            keepdims,
            noop_with_empty_axes,
            ctx,
        )
    } else {
        reduce_l2_with::<false>(
            v,
            &x.shape,
            axes_attr,
            axes_in,
            keepdims,
            noop_with_empty_axes,
            ctx,
        )
    }
}

super::simd::fma_compiled! {
    /// [`reduce_l2_body`], with fused instructions where the CPU has them.
    fn reduce_l2_with / reduce_l2_fma<const FUSED: bool> = reduce_l2_body(
        v: &[f32],
        xshape: &[usize],
        axes_attr: Option<&[i64]>,
        axes_in: Option<&Tensor>,
        keepdims: bool,
        noop_with_empty_axes: bool,
        ctx: &mut Ctx,
    ) -> Result<Tensor>
}

#[allow(clippy::needless_range_loop)]
#[inline(always)]
fn reduce_l2_body<const FUSED: bool>(
    v: &[f32],
    xshape: &[usize],
    axes_attr: Option<&[i64]>,
    axes_in: Option<&Tensor>,
    keepdims: bool,
    noop_with_empty_axes: bool,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let rank = xshape.len();
    let axes: Vec<i64> = match (axes_attr, axes_in) {
        (Some(a), _) => a.to_vec(),
        (None, Some(t)) => t.to_i64_vec()?,
        (None, None) => Vec::new(),
    };
    if axes.is_empty() && noop_with_empty_axes {
        let mut out = ctx.pool.f32(v.len());
        out.copy_from_slice(v);
        return Ok(Tensor {
            shape: xshape.to_vec(),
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
            shape.push(xshape[d]);
        } else if keepdims {
            shape.push(1);
        }
    }
    let trailing = (0..rank).all(|d| !red[d] || (d..rank).all(|e| red[e]));
    let kept: usize = (0..rank).filter(|&d| !red[d]).map(|d| xshape[d]).product();
    let mut out = ctx.pool.f32(kept);
    if trailing {
        let n: usize = (0..rank).filter(|&d| red[d]).map(|d| xshape[d]).product();
        // one sequential chain per row (see the module's notes); eight rows side by side so the
        // chains overlap
        const R: usize = 8;
        let mut o0 = 0;
        while o0 + R <= kept {
            let rows: [&[f32]; R] = std::array::from_fn(|r| &v[(o0 + r) * n..(o0 + r + 1) * n]);
            let mut acc = [0.0f32; R];
            for i in 0..n {
                for r in 0..R {
                    let e = rows[r][i];
                    acc[r] = add_square::<FUSED>(acc[r], e);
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
                acc = add_square::<FUSED>(acc, e);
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
                    o = o * xshape[d] + idx[d];
                }
            }
            acc[o] = add_square::<FUSED>(acc[o], e);
            for d in (0..rank).rev() {
                idx[d] += 1;
                if idx[d] < xshape[d] {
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
    let mut out = ctx.pool.f32_dirty(v.len());
    // element by element: pieces of 64 so the vector loop keeps its full steps
    super::par_rows(ctx, &mut out, v.len(), 1, 64, super::COST_POLY, &|i0, o| {
        gelu_slice(&v[i0..i0 + o.len()], o)
    });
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
#[inline(always)]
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

/// x86 twin of [`gelu_plain`] (FMA needed): per lane [`gelu_one`]'s steps, `mul_f(a, 1/sqrt 2)`,
/// [`mathfn::erf_x86`], then `(0.5 * a) * (e + 1)` as two products and a sum in the scalar order
/// (`0.5 * a * (e + 1)` groups to the left). Four vectors per step so the chains overlap.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn gelu_x86<V: super::wide::Wide>(v: &[f32], out: &mut [f32]) {
    let n = v.len().min(out.len());
    // (a macro, not a closure: a closure would not inherit the CPU features)
    macro_rules! one {
        ($a:expr) => {{
            let a = $a;
            let e = mathfn::erf_x86::<V>(V::mul_f(a, V::set1_f(std::f32::consts::FRAC_1_SQRT_2)));
            V::mul_f(V::mul_f(V::set1_f(0.5), a), V::add_f(e, V::set1_f(1.0)))
        }};
    }
    let mut i = 0;
    while i + 4 * V::W <= n {
        let p = v.as_ptr().add(i);
        let r = [
            one!(V::loadu_f(p)),
            one!(V::loadu_f(p.add(V::W))),
            one!(V::loadu_f(p.add(2 * V::W))),
            one!(V::loadu_f(p.add(3 * V::W))),
        ];
        for (q, rq) in r.into_iter().enumerate() {
            V::storeu_f(out.as_mut_ptr().add(i + V::W * q), rq);
        }
        i += 4 * V::W;
    }
    while i + V::W <= n {
        V::storeu_f(out.as_mut_ptr().add(i), one!(V::loadu_f(v.as_ptr().add(i))));
        i += V::W;
    }
    gelu_plain(&v[i..n], &mut out[i..n]);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma,avx512f,avx512bw,avx512dq,avx512vl,avx512vnni")]
unsafe fn gelu_avx512(v: &[f32], out: &mut [f32]) {
    gelu_x86::<super::wide::Avx512>(v, out)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn gelu_avx2(v: &[f32], out: &mut [f32]) {
    gelu_x86::<super::x86::Avx2>(v, out)
}

pub(crate) fn gelu_slice(v: &[f32], out: &mut [f32]) {
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        // SAFETY: NEON was detected at run time; the loop stays inside both slices.
        unsafe { gelu_neon(v, out) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx512_vnni {
        // SAFETY: the AVX-512 set was detected at run time; the loop stays inside both slices.
        unsafe { gelu_avx512(v, out) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx2_fma {
        // SAFETY: AVX2 and FMA were detected at run time; the loop stays inside both slices.
        unsafe { gelu_avx2(v, out) };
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
        for fused in [true, false] {
            for bias in [Some(&b[..]), None] {
                let mut q = vec![0.0f32; 259];
                if fused {
                    layer_norm_row::<true>(&x, &mut q, &sc, bias, 1e-12);
                } else {
                    layer_norm_row::<false>(&x, &mut q, &sc, bias, 1e-12);
                }
                let mut r = vec![0.0f32; 259];
                let (mean, denom) = {
                    let mut mean = 0.0f32;
                    let mut ms = 0.0f32;
                    for &v in &x {
                        mean += v;
                        ms = if fused {
                            crate::ops::simd::exact_fma(v, v, ms)
                        } else {
                            ms + v * v
                        };
                    }
                    mean /= 259.0;
                    (
                        mean,
                        (crate::ops::simd::exact_fma(-mean, mean, ms / 259.0) + 1e-12).sqrt(),
                    )
                };
                layer_norm_tail(&x, &mut r, &sc, bias, mean, denom);
                assert_eq!(
                    q.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    r.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
                );
            }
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
        // the x86 twin on the lane model, and (with the dispatcher above) on the hardware
        let mut e = vec![0.0f32; v.len()];
        // SAFETY: the lane model touches only the slices.
        unsafe { gelu_x86::<crate::ops::x86::Emu>(&v, &mut e) };
        let mut e16 = vec![0.0f32; v.len()];
        // SAFETY: as above.
        unsafe { gelu_x86::<crate::ops::wide::Emu16>(&v, &mut e16) };
        #[cfg(target_arch = "x86_64")]
        {
            // both widths on the hardware, whichever the dispatcher picks
            let mut h = vec![0.0f32; v.len()];
            let hw_same = |h: &[f32]| {
                a.iter()
                    .zip(h)
                    .all(|(p, q)| p.to_bits() == q.to_bits() || (p.is_nan() && q.is_nan()))
            };
            if super::super::simd::features().avx2_fma {
                // SAFETY: AVX2 and FMA were detected; the loop stays inside the slices.
                unsafe { gelu_avx2(&v, &mut h) };
                assert!(hw_same(&h), "avx2");
            }
            if super::super::simd::test_avx512("Gelu") {
                h.fill(9.0);
                // SAFETY: the AVX-512 set was detected; the loop stays inside the slices.
                unsafe { gelu_avx512(&v, &mut h) };
                assert!(hw_same(&h), "avx512");
            }
        }
        // On x86 the vector fma and the scalar `fmaf` may return different NaNs: there NaN is
        // compared as NaN; on Arm bit for bit.
        let same = |p: f32, q: f32| {
            p.to_bits() == q.to_bits() || (cfg!(target_arch = "x86_64") && p.is_nan() && q.is_nan())
        };
        for i in 0..v.len() {
            assert!(same(a[i], b[i]), "x = {}", v[i]);
            assert!(
                a[i].to_bits() == e[i].to_bits() || (a[i].is_nan() && e[i].is_nan()),
                "model x = {}",
                v[i]
            );
            assert!(
                a[i].to_bits() == e16[i].to_bits() || (a[i].is_nan() && e16[i].is_nan()),
                "model16 x = {}",
                v[i]
            );
        }
    }

    /// The x86 LayerNorm tail on the lane model (every machine) and on the hardware against the
    /// plain one, with edge values in x, scale and bias and lengths around the 8-lane step.
    #[test]
    fn x86_layer_norm_tail_matches_plain() {
        #[cfg(target_arch = "x86_64")]
        let avx512 = super::super::simd::test_avx512("LayerNorm tail");
        let edge = [
            f32::NAN,
            f32::INFINITY,
            -f32::INFINITY,
            0.0,
            -0.0,
            1e-42,
            3e38,
            -3e38,
        ];
        let x: Vec<f32> = (0..67)
            .map(|i| {
                if i % 9 == 4 {
                    edge[i % 8]
                } else {
                    ((i * 7919) % 401) as f32 * 0.021 - 4.0
                }
            })
            .collect();
        let sc: Vec<f32> = (0..67)
            .map(|i| {
                if i % 11 == 3 {
                    edge[i % 8]
                } else {
                    0.5 + i as f32 * 0.003
                }
            })
            .collect();
        let b: Vec<f32> = (0..67)
            .map(|i| {
                if i % 13 == 5 {
                    edge[i % 8]
                } else {
                    i as f32 * -0.01
                }
            })
            .collect();
        let same = |p: &[f32], q: &[f32]| {
            p.iter()
                .zip(q)
                .all(|(x, y)| x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()))
        };
        for len in [0usize, 7, 8, 9, 16, 67] {
            for (mean, denom) in [(0.37f32, 1.9f32), (-0.0, 1e-20), (1e30, 3e-38)] {
                for bias in [Some(&b[..len]), None] {
                    let mut want = vec![1.0f32; len];
                    layer_norm_tail(&x[..len], &mut want, &sc[..len], bias, mean, denom);
                    let mut got = vec![2.0f32; len];
                    // SAFETY: the lane model touches only the slices, as asserted inside.
                    unsafe {
                        layer_norm_tail_x86::<crate::ops::x86::Emu>(
                            &x[..len],
                            &mut got,
                            &sc[..len],
                            bias,
                            mean,
                            denom,
                        )
                    };
                    assert!(same(&want, &got), "model {len} {mean} {}", bias.is_some());
                    let mut got = vec![2.0f32; len];
                    // SAFETY: as above.
                    unsafe {
                        layer_norm_tail_x86::<crate::ops::wide::Emu16>(
                            &x[..len],
                            &mut got,
                            &sc[..len],
                            bias,
                            mean,
                            denom,
                        )
                    };
                    assert!(same(&want, &got), "model16 {len} {mean}");
                    #[cfg(target_arch = "x86_64")]
                    {
                        let f = super::super::simd::features();
                        let mut h = vec![3.0f32; len];
                        let ran = if bias.is_some() && f.avx2_fma {
                            // SAFETY: AVX2 and FMA were detected; asserted inside.
                            unsafe {
                                layer_norm_tail_avx2_fma(
                                    &x[..len],
                                    &mut h,
                                    &sc[..len],
                                    bias,
                                    mean,
                                    denom,
                                )
                            };
                            true
                        } else if bias.is_none() && f.avx2 {
                            // SAFETY: AVX2 was detected; asserted inside.
                            unsafe {
                                layer_norm_tail_avx2(
                                    &x[..len],
                                    &mut h,
                                    &sc[..len],
                                    None,
                                    mean,
                                    denom,
                                )
                            };
                            true
                        } else {
                            false
                        };
                        if ran {
                            assert!(same(&want, &h), "avx2 {len} {mean} {}", bias.is_some());
                        }
                        if avx512 {
                            h.fill(4.0);
                            // SAFETY: the AVX-512 set was detected; asserted inside.
                            unsafe {
                                layer_norm_tail_avx512(
                                    &x[..len],
                                    &mut h,
                                    &sc[..len],
                                    bias,
                                    mean,
                                    denom,
                                )
                            };
                            assert!(same(&want, &h), "avx512 {len} {mean} {}", bias.is_some());
                        }
                    }
                }
            }
        }
    }
}

/// One small case per rounding where a fused and a separate sum of squares differ.
///
/// `x = 1 + 3 * 2^-12`, so `x * x = 1 + 6 * 2^-12 + 9 * 2^-24` exactly. Rounded to float (unit
/// 2^-23 near 1) the tail `9 * 2^-24` is 4.5 units and goes to 4 (ties to even). After `3 * 3`:
///
/// * fused: `9 + x * x = 10 + 3 * 2^-11 + 9 * 2^-24`; near 10 the unit is 2^-20 = 16 * 2^-24, so
///   the tail is 9/16 of a unit and rounds up: `10 + 3 * 2^-11 + 2^-20`;
/// * separate: `9 + (1 + 6 * 2^-12 + 8 * 2^-24)`; the tail is exactly half a unit and goes to the
///   even neighbour: `10 + 3 * 2^-11`.
#[cfg(test)]
mod rounding_tests {
    use super::*;
    use crate::ops::pool::Pool;

    const X: f32 = 1.0 + 3.0 / 4096.0;
    const FUSED_SUM: f32 = 10.0 + 3.0 / 2048.0 + 1.0 / 1_048_576.0;
    const SEPARATE_SUM: f32 = 10.0 + 3.0 / 2048.0;

    fn l2(v: &[f32], rows: usize, squares: Rounding) -> Vec<f32> {
        let mut pool = Pool::default();
        let mut ctx = Ctx {
            pool: &mut pool,
            threads: 1,
            workers: &mut crate::workers::Workers::new(1),
        };
        let x = Tensor::from_f32(vec![rows, v.len() / rows], v.to_vec()).unwrap();
        let out = reduce_l2(&x, Some(&[1]), None, false, false, squares, &mut ctx).unwrap();
        out.as_f32().unwrap().to_vec()
    }

    #[test]
    fn reduce_l2_rounds_as_told() {
        assert_ne!(FUSED_SUM, SEPARATE_SUM);
        // one row (the scalar tail) and nine rows (the eight-row kernel plus the tail)
        for rows in [1, 9] {
            let v: Vec<f32> = (0..rows).flat_map(|_| [3.0, X]).collect();
            for (squares, sum) in [
                (Rounding::Fused, FUSED_SUM),
                (Rounding::Separate, SEPARATE_SUM),
            ] {
                let got = l2(&v, rows, squares);
                assert!(
                    got.iter().all(|g| g.to_bits() == sum.sqrt().to_bits()),
                    "{squares:?} rows {rows}: {got:?}"
                );
            }
        }
        // the general (non-trailing) path: reduce axis 0 of a 2 x 1 column
        let mut pool = Pool::default();
        let mut ctx = Ctx {
            pool: &mut pool,
            threads: 1,
            workers: &mut crate::workers::Workers::new(1),
        };
        let col = Tensor::from_f32(vec![2, 1], vec![3.0, X]).unwrap();
        for (squares, sum) in [
            (Rounding::Fused, FUSED_SUM),
            (Rounding::Separate, SEPARATE_SUM),
        ] {
            let out = reduce_l2(&col, Some(&[0]), None, false, false, squares, &mut ctx).unwrap();
            assert_eq!(out.as_f32().unwrap()[0].to_bits(), sum.sqrt().to_bits());
        }
    }

    /// The row `[3, x]` normalised (scale 1, bias 0): the variance `ms / 2 - mean^2` is about
    /// 0.99854 either way, but the two sums of squares put the outputs on either side of +-1:
    /// fused `+-(1 - 2^-23)`, separate `+-(1 + 2^-23)`.
    #[test]
    fn layer_norm_rounds_as_told() {
        let row = [3.0f32, X];
        let (sc, b) = ([1.0f32; 2], [0.0f32; 2]);
        let below = 1.0 - 1.0 / 8_388_608.0;
        let above = 1.0 + 1.0 / 8_388_608.0;
        let mut fused = [0.0f32; 2];
        let mut separate = [0.0f32; 2];
        layer_norm_row::<true>(&row, &mut fused, &sc, Some(&b), 1e-12);
        layer_norm_row::<false>(&row, &mut separate, &sc, Some(&b), 1e-12);
        assert_eq!(fused, [below, -below]);
        assert_eq!(separate, [above, -above]);
        // the eight-row kernel gives the same per row
        let rows8: Vec<f32> = (0..8).flat_map(|_| row).collect();
        let mut out = vec![0.0f32; 16];
        layer_norm_rows8::<true>(&rows8, &mut out, &sc, Some(&b), 1e-12);
        assert!(out.chunks(2).all(|r| r == fused));
        layer_norm_rows8::<false>(&rows8, &mut out, &sc, Some(&b), 1e-12);
        assert!(out.chunks(2).all(|r| r == separate));
    }

    /// LayerNorm rows and ReduceL2 as the operators call them (on x86-64 compiled with FMA)
    /// against the same scalar source compiled without it, where every fused step is a call of
    /// `fmaf`: both roundings, row counts around the eight-row kernel, row lengths around the
    /// vector steps, and a few extreme values (a NaN result is compared as NaN).
    #[test]
    fn fma_compiled_rows_match_the_same_source() {
        let mut s = 31u32;
        let mut rnd = || {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 9.0
        };
        let canon = |v: &[f32]| {
            v.iter()
                .map(|x| if x.is_nan() { u32::MAX } else { x.to_bits() })
                .collect::<Vec<_>>()
        };
        for rows in [1usize, 7, 8, 9, 17] {
            for n in [1usize, 2, 7, 8, 9, 48, 131] {
                let mut x: Vec<f32> = (0..rows * n).map(|_| rnd()).collect();
                if rows == 17 {
                    x[0] = f32::INFINITY;
                    x[3 * n] = 3e38;
                    x[5 * n] = 1e-42;
                    x[16 * n] = f32::NAN;
                }
                let sc: Vec<f32> = (0..n).map(|_| rnd()).collect();
                let b: Vec<f32> = (0..n).map(|_| rnd()).collect();
                for bias in [Some(&b[..]), None] {
                    let (mut p, mut q) = (vec![1.0f32; rows * n], vec![2.0f32; rows * n]);
                    layer_norm_rows_body::<true>(&x, &mut p, n, &sc, bias, 1e-12);
                    layer_norm_rows::<true>(&x, &mut q, n, &sc, bias, 1e-12);
                    assert_eq!(canon(&p), canon(&q), "fused {rows} x {n}");
                    layer_norm_rows_body::<false>(&x, &mut p, n, &sc, bias, 1e-12);
                    layer_norm_rows::<false>(&x, &mut q, n, &sc, bias, 1e-12);
                    assert_eq!(canon(&p), canon(&q), "separate {rows} x {n}");
                }
                let mut pool = Pool::default();
                let mut ctx = Ctx {
                    pool: &mut pool,
                    threads: 1,
                    workers: &mut crate::workers::Workers::new(1),
                };
                let shape = [rows, n];
                // over the rows' elements (the eight-row kernel) and over the rows (the general one)
                for axis in [1i64, 0] {
                    let ax = Some(&[axis][..]);
                    let p = reduce_l2_body::<true>(&x, &shape, ax, None, false, false, &mut ctx);
                    let q = reduce_l2_with::<true>(&x, &shape, ax, None, false, false, &mut ctx);
                    let (p, q) = (p.unwrap(), q.unwrap());
                    assert_eq!(p.shape, q.shape);
                    assert_eq!(
                        canon(p.as_f32().unwrap()),
                        canon(q.as_f32().unwrap()),
                        "l2 {rows} x {n} axis {axis}"
                    );
                }
            }
        }
    }
}
