// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Quantisation operators with ORT 1.26's integer arithmetic.

use super::broadcast::{binary_into, broadcast_shapes};
use super::shape::norm_axis;
use super::Ctx;
use crate::error::{rt, Error, Result};
use crate::tensor::{numel, Data, Tensor};

/// `MlasQuantizeLinear` for one value: true division, clamp with maxnm/minnm (NaN goes to the
/// low end), round half to even, add the zero point.
#[inline(always)]
pub(crate) fn quantize_one(x: f32, scale: f32, zp: i32, lo: i32, hi: i32) -> i32 {
    let v = x / scale;
    let v = v.max((lo - zp) as f32).min((hi - zp) as f32);
    v.round_ties_even() as i32 + zp
}

/// Per-axis parameters as (count along axis, inner size); per-tensor gives (1, total).
fn axis_layout(x: &Tensor, n_params: usize, axis: i64) -> Result<(usize, usize, usize)> {
    if n_params == 1 {
        return Ok((1, 1, x.len()));
    }
    let axis = norm_axis(axis, x.shape.len())?;
    if x.shape[axis] != n_params {
        return rt(format!(
            "per-axis quantisation: {} parameters for a dimension of {}",
            n_params, x.shape[axis]
        ));
    }
    let outer: usize = x.shape[..axis].iter().product();
    let inner: usize = x.shape[axis + 1..].iter().product();
    Ok((outer, n_params, inner))
}

pub(crate) fn quantize_linear(
    x: &Tensor,
    scale: &Tensor,
    zp: Option<&Tensor>,
    axis: i64,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let Data::F32(xv) = &x.data else {
        return rt("QuantizeLinear needs float input");
    };
    let Data::F32(sv) = &scale.data else {
        return rt("QuantizeLinear scale must be float");
    };
    let (signed, zps): (bool, Vec<i32>) = match zp.map(|z| &z.data) {
        None => (false, vec![0; sv.len()]),
        Some(Data::U8(v)) => (false, v.iter().map(|&q| i32::from(q)).collect()),
        Some(Data::I8(v)) => (true, v.iter().map(|&q| i32::from(q)).collect()),
        Some(_) => {
            return Err(Error::Unsupported(
                "QuantizeLinear output type other than uint8 / int8".into(),
            ))
        }
    };
    if zps.len() != sv.len() {
        return rt("QuantizeLinear scale and zero point differ in size");
    }
    let (outer, np, inner) = axis_layout(x, sv.len(), axis)?;
    let (lo, hi) = if signed { (-128, 127) } else { (0, 255) };
    if signed {
        let mut out = ctx.pool.i8_dirty(xv.len());
        for o in 0..outer {
            for p in 0..np {
                let base = (o * np + p) * inner;
                for i in 0..inner {
                    out[base + i] = quantize_one(xv[base + i], sv[p], zps[p], lo, hi) as i8;
                }
            }
        }
        Ok(Tensor {
            shape: x.shape.clone(),
            data: Data::I8(out),
        })
    } else {
        let mut out = ctx.pool.u8_dirty(xv.len());
        for o in 0..outer {
            for p in 0..np {
                let base = (o * np + p) * inner;
                for i in 0..inner {
                    out[base + i] = quantize_one(xv[base + i], sv[p], zps[p], lo, hi) as u8;
                }
            }
        }
        Ok(Tensor {
            shape: x.shape.clone(),
            data: Data::U8(out),
        })
    }
}

pub(crate) fn dequantize_linear(
    x: &Tensor,
    scale: &Tensor,
    zp: Option<&Tensor>,
    axis: i64,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let Data::F32(sv) = &scale.data else {
        return rt("DequantizeLinear scale must be float");
    };
    let zps: Vec<i32> = match zp {
        None => vec![0; sv.len()],
        Some(z) => z.to_i64_vec()?.into_iter().map(|v| v as i32).collect(),
    };
    if zps.len() != sv.len() {
        return rt("DequantizeLinear scale and zero point differ in size");
    }
    let (outer, np, inner) = axis_layout(x, sv.len(), axis)?;
    let mut out = ctx.pool.f32(x.len());
    macro_rules! go {
        ($v:expr) => {
            for o in 0..outer {
                for p in 0..np {
                    let base = (o * np + p) * inner;
                    let (s, z) = (sv[p], zps[p]);
                    for i in 0..inner {
                        out[base + i] = (i32::from($v[base + i]).wrapping_sub(z)) as f32 * s;
                    }
                }
            }
        };
    }
    match &x.data {
        Data::U8(v) => go!(v),
        Data::I8(v) => go!(v),
        Data::I32(v) => go!(v),
        _ => {
            return rt(format!(
                "DequantizeLinear is not implemented for {:?}",
                x.dtype()
            ))
        }
    }
    Ok(Tensor {
        shape: x.shape.clone(),
        data: Data::F32(out),
    })
}

/// Per-tensor uint8 quantisation of a slice. The portable twin.
fn quantize_u8_plain(v: &[f32], scale: f32, zp: u8, out: &mut [u8]) {
    for (o, &a) in out.iter_mut().zip(v) {
        *o = quantize_one(a, scale, i32::from(zp), 0, 255) as u8;
    }
}

/// NEON twin: IEEE division, `maxnm`/`minnm` clamps (NaN to the low end, like `f32::max/min`),
/// round half to even; equal bits for every input.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn quantize_u8_neon(v: &[f32], scale: f32, zp: u8, out: &mut [u8]) {
    use std::arch::aarch64::*;
    let n = v.len().min(out.len());
    let z = i32::from(zp);
    let vs = vdupq_n_f32(scale);
    let lo = vdupq_n_f32(-z as f32);
    let hi = vdupq_n_f32((255 - z) as f32);
    let vz = vdupq_n_s32(z);
    let mut i = 0;
    while i + 8 <= n {
        let mut q = [vdupq_n_s32(0); 2];
        for (h, qh) in q.iter_mut().enumerate() {
            let x = vdivq_f32(vld1q_f32(v.as_ptr().add(i + 4 * h)), vs);
            let x = vminnmq_f32(vmaxnmq_f32(x, lo), hi);
            *qh = vaddq_s32(vcvtnq_s32_f32(x), vz);
        }
        let h16 = vcombine_u16(vqmovun_s32(q[0]), vqmovun_s32(q[1]));
        vst1_u8(out.as_mut_ptr().add(i), vqmovn_u16(h16));
        i += 8;
    }
    quantize_u8_plain(&v[i..n], scale, zp, &mut out[i..n]);
}

/// x86 twin of [`quantize_u8_plain`], 16 values at a time. Per lane, [`quantize_one`]'s steps:
/// * `div_f`: IEEE `x / scale`;
/// * `max_f(v, lo)` with `lo = -zp`: `if v > lo { v } else { lo }`, so NaN gives `lo`, as
///   `f32::max` returns the other operand for NaN (the only other difference, `v = -0` against
///   `lo = +0`, leaves the same integer);
/// * `min_f(v, hi)` with `hi = 255 - zp`: `if v < hi { v } else { hi }` (`v` is no longer NaN);
/// * `cvt_f_i32`: round half to even (MXCSR default); `v` is in [-zp, 255 - zp], so the
///   conversion never overflows and equals `round_ties_even() as i32`;
/// * `add_i32` the zero point: the result is in [0, 255].
///
/// The two saturating packs (`packus_i32`, per 128-bit half, then `permute4x64::<0b11_01_10_00>`
/// to restore the order, and `packus_i16_h`) never saturate on [0, 255]: they only narrow.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn quantize_u8_x86<V: super::x86::Simd>(v: &[f32], scale: f32, zp: u8, out: &mut [u8]) {
    let n = v.len().min(out.len());
    let z = i32::from(zp);
    let vs = V::set1_f(scale);
    let lo = V::set1_f(-z as f32);
    let hi = V::set1_f((255 - z) as f32);
    let vz = V::set1_i32(z);
    // (a macro, not a closure: a closure would not inherit the CPU features)
    macro_rules! q {
        ($p:expr) => {{
            let x = V::div_f(V::loadu_f($p), vs);
            let x = V::min_f(V::max_f(x, lo), hi);
            V::add_i32(V::cvt_f_i32(x), vz)
        }};
    }
    let mut i = 0;
    while i + 16 <= n {
        let (a, b) = (q!(v.as_ptr().add(i)), q!(v.as_ptr().add(i + 8)));
        let w = V::permute4x64::<0b11_01_10_00>(V::packus_i32(a, b));
        V::storeu_h(
            out.as_mut_ptr().add(i),
            V::packus_i16_h(V::lo_i(w), V::hi_i(w)),
        );
        i += 16;
    }
    quantize_u8_plain(&v[i..n], scale, zp, &mut out[i..n]);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn quantize_u8_avx2(v: &[f32], scale: f32, zp: u8, out: &mut [u8]) {
    quantize_u8_x86::<super::x86::Avx2>(v, scale, zp, out)
}

/// [`quantize_u8_x86`] with 16 lanes: the same steps per lane; the result is in [0, 255], so its
/// low byte is the value.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn quantize_u8_wide<Z: super::wide::Zmm>(v: &[f32], scale: f32, zp: u8, out: &mut [u8]) {
    let n = v.len().min(out.len());
    let z = i32::from(zp);
    let vs = Z::set1_f(scale);
    let lo = Z::set1_f(-z as f32);
    let hi = Z::set1_f((255 - z) as f32);
    let vz = Z::set1_i32(z);
    let mut i = 0;
    while i + Z::W <= n {
        let x = Z::div_f(Z::loadu_f(v.as_ptr().add(i)), vs);
        let x = Z::min_f(Z::max_f(x, lo), hi);
        Z::store_low_bytes(out.as_mut_ptr().add(i), Z::add_i32(Z::cvt_f_i32(x), vz));
        i += Z::W;
    }
    quantize_u8_plain(&v[i..n], scale, zp, &mut out[i..n]);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma,avx512f,avx512bw,avx512dq,avx512vl,avx512vnni")]
unsafe fn quantize_u8_avx512(v: &[f32], scale: f32, zp: u8, out: &mut [u8]) {
    quantize_u8_wide::<super::wide::Avx512>(v, scale, zp, out)
}

pub(crate) fn quantize_u8(v: &[f32], scale: f32, zp: u8, out: &mut [u8]) {
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        // SAFETY: NEON was detected at run time; the loop stays inside both slices.
        unsafe { quantize_u8_neon(v, scale, zp, out) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx512_vnni {
        // SAFETY: the AVX-512 set was detected at run time; the loop stays inside both slices.
        unsafe { quantize_u8_avx512(v, scale, zp, out) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx2 {
        // SAFETY: AVX2 was detected at run time; the loop stays inside both slices.
        unsafe { quantize_u8_avx2(v, scale, zp, out) };
        return;
    }
    quantize_u8_plain(v, scale, zp, out)
}

/// Smallest and largest value, skipping NaN. The portable twin.
fn min_max_plain(v: &[f32]) -> (f32, f32) {
    let mut mn = f32::MAX;
    let mut mx = f32::MIN;
    for &x in v {
        mn = if x < mn { x } else { mn };
        mx = if x > mx { x } else { mx };
    }
    (mn, mx)
}

/// NEON twin: `minnm`/`maxnm` skip NaN like the comparisons above; the order of a min/max
/// reduction does not change its value (only the sign of a zero can differ, which
/// [`dynamic_params`] cannot see).
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn min_max_neon(v: &[f32]) -> (f32, f32) {
    use std::arch::aarch64::*;
    let n = v.len();
    let mut mn = vdupq_n_f32(f32::MAX);
    let mut mx = vdupq_n_f32(f32::MIN);
    let mut i = 0;
    while i + 4 <= n {
        let x = vld1q_f32(v.as_ptr().add(i));
        mn = vminnmq_f32(mn, x);
        mx = vmaxnmq_f32(mx, x);
        i += 4;
    }
    let (tn, tx) = min_max_plain(&v[i..]);
    (vminnmvq_f32(mn).min(tn), vmaxnmvq_f32(mx).max(tx))
}

/// x86 twin of [`min_max_plain`]: four vectors of running minima and maxima (so that the steps do
/// not wait for each other), each lane following the plain loop's own step, `min_f(x, mn)` =
/// `if x < mn { x } else { mn }` and `max_f(x, mx)` = `if x > mx { x } else { mx }` (both keep the
/// accumulator for a NaN `x`). Each lane thus holds the minimum (maximum) of its non-NaN values,
/// or the starting value; the vectors, the lanes and the tail are then combined with the same
/// comparisons. The minimum of a set does not depend on how it is cut; only the sign of a zero
/// result can differ, which [`params_from`] cannot see (as for NEON).
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn min_max_x86<V: super::wide::Wide>(v: &[f32]) -> (f32, f32) {
    let n = v.len();
    let mut mn = [V::set1_f(f32::MAX); 4];
    let mut mx = [V::set1_f(f32::MIN); 4];
    let mut i = 0;
    while i + 4 * V::W <= n {
        for q in 0..4 {
            let x = V::loadu_f(v.as_ptr().add(i + q * V::W));
            mn[q] = V::min_f(x, mn[q]);
            mx[q] = V::max_f(x, mx[q]);
        }
        i += 4 * V::W;
    }
    while i + V::W <= n {
        let x = V::loadu_f(v.as_ptr().add(i));
        mn[0] = V::min_f(x, mn[0]);
        mx[0] = V::max_f(x, mx[0]);
        i += V::W;
    }
    for q in 1..4 {
        mn[0] = V::min_f(mn[q], mn[0]);
        mx[0] = V::max_f(mx[q], mx[0]);
    }
    // the lanes a narrower vector leaves keep the starting values
    let (mut a, mut b) = ([f32::MAX; 16], [f32::MIN; 16]);
    V::storeu_f(a.as_mut_ptr(), mn[0]);
    V::storeu_f(b.as_mut_ptr(), mx[0]);
    let mut parts = [min_max_plain(&v[i..]); 17];
    for (p, (&x, &y)) in parts.iter_mut().zip(a.iter().zip(&b)) {
        *p = (x, y);
    }
    combine_min_max(&parts)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn min_max_avx2(v: &[f32]) -> (f32, f32) {
    min_max_x86::<super::x86::Avx2>(v)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma,avx512f,avx512bw,avx512dq,avx512vl,avx512vnni")]
unsafe fn min_max_avx512(v: &[f32]) -> (f32, f32) {
    min_max_x86::<super::wide::Avx512>(v)
}

pub(crate) fn min_max(v: &[f32]) -> (f32, f32) {
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        // SAFETY: NEON was detected at run time; the loop stays inside the slice.
        return unsafe { min_max_neon(v) };
    }
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx512_vnni {
        // SAFETY: the AVX-512 set was detected at run time; the loop stays inside the slice.
        return unsafe { min_max_avx512(v) };
    }
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx2 {
        // SAFETY: AVX2 was detected at run time; the loop stays inside the slice.
        return unsafe { min_max_avx2(v) };
    }
    min_max_plain(v)
}

/// [`min_max`] of the whole slice, in contiguous pieces on the session's threads when the slice
/// is large. The pieces' results are combined in order with the comparisons of [`min_max_plain`]:
/// the smallest (largest) value of a set does not depend on how it is cut, NaN is skipped in every
/// piece, an all-NaN or empty piece gives the starting values `f32::MAX`/`f32::MIN` that the
/// sequential loop starts from, and among equal values (only `+0`/`-0` can differ in bits) the
/// strict comparisons keep the first piece's, as the sequential loop keeps the first element's.
fn par_min_max(v: &[f32], ctx: &mut Ctx) -> (f32, f32) {
    const PIECE: usize = 4096;
    let pieces = v.len().div_ceil(PIECE);
    let t = super::threads_for(
        ctx.threads,
        pieces,
        super::split_work(v.len().saturating_mul(super::COST_MOVE)),
        super::FLOAT_WORK_PER_THREAD,
    );
    if t <= 1 {
        return min_max(v);
    }
    #[cfg(test)]
    super::SPLITS.with(|s| s.set(s.get() + 1));
    let per = super::units_per_task(pieces, t) * PIECE;
    let mut parts = vec![NO_RANGE; v.len().div_ceil(per)];
    ctx.workers.for_chunks(t, &mut parts, 1, &|i, p| {
        p[0] = min_max(&v[i * per..v.len().min((i + 1) * per)])
    });
    combine_min_max(&parts)
}

/// The range of nothing: what every range starts from.
pub(crate) const NO_RANGE: (f32, f32) = (f32::MAX, f32::MIN);

/// The partial results of [`par_min_max`], in order.
pub(crate) fn combine_min_max(parts: &[(f32, f32)]) -> (f32, f32) {
    let (mut mn, mut mx) = NO_RANGE;
    for &(a, b) in parts {
        mn = if a < mn { a } else { mn };
        mx = if b > mx { b } else { mx };
    }
    (mn, mx)
}

/// The scale and zero point ORT's `GetQuantizationParameter` picks for uint8.
#[cfg(test)]
pub(crate) fn dynamic_params(v: &[f32]) -> (f32, u8) {
    params_from(min_max(v))
}

/// [`dynamic_params`] from the slice's smallest and largest value.
fn params_from((mn, mx): (f32, f32)) -> (f32, u8) {
    // MlasFindMinMaxElement uses vminq/vmaxq; NaN-free inputs are assumed.
    let mn = mn.min(0.0);
    let mx = mx.max(0.0);
    let scale = if mx == mn { 1.0 } else { (mx - mn) / 255.0 };
    let initial = 0.0 - mn / scale;
    // min then max, not clamp: a NaN `initial` must become 255 the way ORT's std::min/max do
    #[allow(clippy::manual_clamp)]
    let zp = initial.min(255.0).max(0.0);
    let zp = if zp.is_finite() {
        zp.round_ties_even()
    } else {
        zp
    };
    (scale, zp as u8)
}

pub(crate) fn dynamic_quantize_linear(x: &Tensor, ctx: &mut Ctx) -> Result<Vec<Tensor>> {
    dynamic_quantize(x, None, false, ctx)
}

/// `DynamicQuantizeLinear`; `range` is the input's smallest and largest value if they are known
/// already. With `defer` the first output is left empty (length 0): its reader quantises the input
/// itself, or calls [`quantize_with`].
pub(crate) fn dynamic_quantize(
    x: &Tensor,
    range: Option<(f32, f32)>,
    defer: bool,
    ctx: &mut Ctx,
) -> Result<Vec<Tensor>> {
    let Data::F32(v) = &x.data else {
        return rt("DynamicQuantizeLinear needs float input");
    };
    let (scale, zp) = params_from(match range {
        Some(r) => r,
        None => par_min_max(v, ctx),
    });
    let quantized = if defer {
        Tensor {
            shape: vec![0],
            data: Data::U8(Vec::new()),
        }
    } else {
        quantize_with(x, scale, zp, ctx)?
    };
    Ok(vec![
        quantized,
        Tensor {
            shape: vec![],
            data: Data::F32(vec![scale]),
        },
        Tensor {
            shape: vec![],
            data: Data::U8(vec![zp]),
        },
    ])
}

/// The first output of [`dynamic_quantize`].
pub(crate) fn quantize_with(x: &Tensor, scale: f32, zp: u8, ctx: &mut Ctx) -> Result<Tensor> {
    let Data::F32(v) = &x.data else {
        return rt("DynamicQuantizeLinear needs float input");
    };
    let mut out = ctx.pool.u8_dirty(v.len());
    super::par_rows(ctx, &mut out, v.len(), 1, 64, super::COST_DIV, &|i0, o| {
        quantize_u8(&v[i0..i0 + o.len()], scale, zp, o)
    });
    Ok(Tensor {
        shape: x.shape.clone(),
        data: Data::U8(out),
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn gather_block_quantized(
    data: &Tensor,
    indices: &Tensor,
    scales: &Tensor,
    zps: Option<&Tensor>,
    bits: i64,
    block: i64,
    gather_axis: i64,
    quantize_axis: i64,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let Data::U8(dv) = &data.data else {
        return Err(Error::Unsupported(
            "GatherBlockQuantized data other than uint8".into(),
        ));
    };
    let rank = data.shape.len();
    if rank < 2 || norm_axis(gather_axis, rank)? != 0 || norm_axis(quantize_axis, rank)? != rank - 1
    {
        return rt(
            "GatherBlockQuantized with uint8 data needs gather_axis 0 and quantize_axis last",
        );
    }
    let Data::F32(sv) = &scales.data else {
        return rt("GatherBlockQuantized scales must be float");
    };
    let comp = (8 / bits) as usize;
    let rows = data.shape[0];
    let row_bytes: usize = data.shape[1..].iter().product();
    let inner = row_bytes * comp;
    let qdim = data.shape[rank - 1] * comp;
    let block = block as usize;
    let nblk = qdim.div_ceil(block);
    let srow = inner / qdim * nblk;
    if sv.len() != rows * srow {
        return rt("GatherBlockQuantized scales have the wrong size");
    }
    let zpv: Option<&[u8]> = match zps.map(|z| &z.data) {
        None => None,
        Some(Data::U8(z)) => Some(z),
        Some(_) => return rt("GatherBlockQuantized zero points must be uint8"),
    };
    if let Some(z) = zpv {
        let need = if bits == 4 {
            (rows * srow).div_ceil(2)
        } else {
            rows * srow
        };
        if z.len() < need {
            return rt("GatherBlockQuantized zero points have the wrong size");
        }
    }
    let ids = indices.to_i64_vec()?;
    let mut shape = indices.shape.clone();
    shape.extend_from_slice(&data.shape[1..]);
    *shape.last_mut().unwrap_or(&mut 0) *= comp;
    let mut out = ctx.pool.f32_dirty(numel(&shape)?);
    let mut rix = Vec::with_capacity(ids.len());
    for &id in &ids {
        let r = if id < 0 { id + rows as i64 } else { id };
        if r < 0 || r >= rows as i64 {
            return rt(format!("GatherBlockQuantized index {id} out of range"));
        }
        rix.push(r as usize);
    }
    // Row `r`, block by block: a block shares one scale and zero point, so a 4-bit block has only
    // sixteen possible values, `(q - z) as f32 * scale` for q in 0..16.
    let gather_row = |out: &mut [f32], r: usize| {
        for (e, o) in out.chunks_mut(qdim).enumerate() {
            let x = r * (inner / qdim) + e;
            for (y, o) in o.chunks_mut(block).enumerate() {
                let di = x * qdim + y * block;
                let si = x * nblk + y;
                let s = sv[si];
                if bits != 4 {
                    let z = zpv.map_or(128, |z| i32::from(z[si]));
                    for (v, &q) in o.iter_mut().zip(&dv[di..]) {
                        *v = (i32::from(q) - z) as f32 * s;
                    }
                    continue;
                }
                let z = zpv.map_or(8, |z| i32::from((z[si >> 1] >> (4 * (si & 1))) & 0x0f));
                let table: [f32; 16] = std::array::from_fn(|q| (q as i32 - z) as f32 * s);
                // low nibble first; a block that starts on a high nibble takes that one alone
                let (head, rest) = o.split_at_mut((di & 1).min(o.len()));
                if let [v] = head {
                    *v = table[usize::from(dv[di >> 1] >> 4)];
                }
                for (pair, &b) in rest.chunks_mut(2).zip(&dv[di.div_ceil(2)..]) {
                    pair[0] = table[usize::from(b & 0x0f)];
                    if let Some(v) = pair.get_mut(1) {
                        *v = table[usize::from(b >> 4)];
                    }
                }
            }
        }
    };
    let gather = |g0: usize, outs: &mut [f32]| {
        for (gi, o) in outs.chunks_mut(inner).enumerate() {
            gather_row(o, rix[g0 + gi]);
        }
    };
    if inner > 0 {
        super::par_rows(ctx, &mut out, rix.len(), inner, 1, super::COST_DIV, &gather);
    }
    Ok(Tensor {
        shape,
        data: Data::F32(out),
    })
}

/// QLinearAdd's fixed-point parameters (`MlasCalcQLinearAddParameters`), if usable.
fn qladd_params(rac: f32, rbc: f32) -> Option<(i32, i32, i32)> {
    const MIN_RATIO: f32 = 6.103_515_6e-5;
    if !(MIN_RATIO..256.0).contains(&rac) || !(MIN_RATIO..256.0).contains(&rbc) {
        return None;
    }
    let greater = rac.max(rbc);
    let gexp = (greater.to_bits() >> 23) as i32 - 127;
    let shift = 21 - gexp;
    if !(13..=31).contains(&shift) {
        return None;
    }
    let mult = f32::from_bits(((21 - gexp + 127) as u32) << 23);
    let ma = (rac * mult).round_ties_even() as i32;
    let mb = (rbc * mult).round_ties_even() as i32;
    if ma < 0x40_0000 && mb < 0x40_0000 && (ma >= 0x20_0000 || mb >= 0x20_0000) {
        Some((shift, ma, mb))
    } else {
        None
    }
}

/// QLinearAdd's fixed-point step for one pair of inputs.
#[derive(Clone, Copy)]
struct QlAdd {
    za: i32,
    zb: i32,
    zc: i32,
    ma: i32,
    mb: i32,
    /// 13..=31 (`qladd_params`).
    shift: i32,
}

impl QlAdd {
    /// The portable twin: wrapping 32-bit products and sum (the operands keep them far inside the
    /// range: `|x - z| <= 255`, multipliers below 2^22), a rounding shift on the exact value.
    #[inline(always)]
    fn one(&self, x: u8, y: u8) -> u8 {
        let mut acc = (i32::from(x) - self.za)
            .wrapping_mul(self.ma)
            .wrapping_add((i32::from(y) - self.zb).wrapping_mul(self.mb));
        acc = acc.wrapping_add(acc >> 31); // vsra by 31: subtract one from negatives
        let r = (i64::from(acc) + (1i64 << (self.shift - 1))) >> self.shift;
        (r + i64::from(self.zc)).clamp(0, 255) as u8
    }
}

fn qladd_run_plain(q: &QlAdd, a: &[u8], b: &[u8], out: &mut [u8]) {
    for ((o, &x), &y) in out.iter_mut().zip(a).zip(b) {
        *o = q.one(x, y);
    }
}

/// NEON twin of [`QlAdd::one`], 16 elements a step: `USUBL` (u8 - u8 into 16 bits, exact for
/// [-255, 255]), `SXTL` to 32 bits, `MUL`/`MLA` (32-bit products and sums kept modulo 2^32, as
/// the wrapping scalar ones), `SSRA #31` (acc + (acc >> 31), arithmetic, modulo 2^32), `SRSHL` by
/// `-shift` ((acc + 2^(shift-1)) >> shift on the unbounded value, as the scalar i64 step), `ADD` of
/// the zero point, then `SQXTN` to 16 bits and `SQXTUN` to 8 bits, whose two saturations together
/// are the clamp to [0, 255].
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn qladd_run_neon(q: &QlAdd, a: &[u8], b: &[u8], out: &mut [u8]) {
    use std::arch::aarch64::*;
    let n = out.len().min(a.len()).min(b.len());
    let (za, zb) = (vdup_n_u8(q.za as u8), vdup_n_u8(q.zb as u8));
    let (za16, zb16) = (vdupq_n_u8(q.za as u8), vdupq_n_u8(q.zb as u8));
    let (ma, mb) = (vdupq_n_s32(q.ma), vdupq_n_s32(q.mb));
    let sh = vdupq_n_s32(-q.shift);
    let zc = vdupq_n_s32(q.zc);
    let mut i = 0;
    while i + 16 <= n {
        let x = vld1q_u8(a.as_ptr().add(i));
        let y = vld1q_u8(b.as_ptr().add(i));
        let dx = [
            vreinterpretq_s16_u16(vsubl_u8(vget_low_u8(x), za)),
            vreinterpretq_s16_u16(vsubl_high_u8(x, za16)),
        ];
        let dy = [
            vreinterpretq_s16_u16(vsubl_u8(vget_low_u8(y), zb)),
            vreinterpretq_s16_u16(vsubl_high_u8(y, zb16)),
        ];
        let mut h = [vdupq_n_s16(0); 2];
        for k in 0..2 {
            let mut r = [vdupq_n_s32(0); 2];
            let xs = [vmovl_s16(vget_low_s16(dx[k])), vmovl_high_s16(dx[k])];
            let ys = [vmovl_s16(vget_low_s16(dy[k])), vmovl_high_s16(dy[k])];
            for l in 0..2 {
                let acc = vmlaq_s32(vmulq_s32(xs[l], ma), ys[l], mb);
                let acc = vsraq_n_s32::<31>(acc, acc);
                r[l] = vaddq_s32(vrshlq_s32(acc, sh), zc);
            }
            h[k] = vcombine_s16(vqmovn_s32(r[0]), vqmovn_s32(r[1]));
        }
        let o = vcombine_u8(vqmovun_s16(h[0]), vqmovun_s16(h[1]));
        vst1q_u8(out.as_mut_ptr().add(i), o);
        i += 16;
    }
    qladd_run_plain(q, &a[i..n], &b[i..n], &mut out[i..n]);
}

/// x86 twin of [`QlAdd::one`], 16 elements a step (generic over `super::x86`):
/// * `cvt_u8_i16` (zero extension) minus the zero point (`sub_i16`): `x - za` in [-255, 255],
///   exact, then `cvt_i16_i32` (sign extension) to 32-bit lanes;
/// * `mullo_i32` and `add_i32`: the wrapping products and sum;
/// * `add_i32(acc, srai_i32::<31>(acc))`: the wrapping `acc + (acc >> 31)`;
/// * the rounding shift. The scalar code computes `floor((A + 2^(s-1)) / 2^s)` on the unbounded
///   value, with `A` the i32 above and `s` in 13..=31. Writing `A = q 2^s + rem` with
///   `0 <= rem < 2^s`, that is `q + [rem >= 2^(s-1)]`; `q` is `A >> s` (arithmetic shift) and
///   `[rem >= 2^(s-1)]` is bit `s - 1` of `A`, `(A >> (s - 1)) & 1`. So the lane computes
///   `srav_i32(A, s) + and_i(srav_i32(A, s - 1), 1)`, in i32 without overflow (`|A >> s| <
///   2^19`);
/// * `+ zc`, then the clamp to [0, 255] with `max_i32` and `min_i32` (the result can lie outside
///   the 16-bit range, where the packs alone would not clamp right), after which `packus_i32`,
///   `permute4x64::<0b11_01_10_00>` and `packus_i16_h` only narrow.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn qladd_run_x86<V: super::x86::Simd>(q: &QlAdd, a: &[u8], b: &[u8], out: &mut [u8]) {
    let n = out.len().min(a.len()).min(b.len());
    let (za, zb) = (V::set1_i16(q.za as i16), V::set1_i16(q.zb as i16));
    let (ma, mb) = (V::set1_i32(q.ma), V::set1_i32(q.mb));
    let (s, s1) = (V::set1_i32(q.shift), V::set1_i32(q.shift - 1));
    let (one, zc) = (V::set1_i32(1), V::set1_i32(q.zc));
    let (lo, hi) = (V::zero_i(), V::set1_i32(255));
    let mut i = 0;
    while i + 16 <= n {
        let dx = V::sub_i16(V::cvt_u8_i16(V::loadu_h(a.as_ptr().add(i))), za);
        let dy = V::sub_i16(V::cvt_u8_i16(V::loadu_h(b.as_ptr().add(i))), zb);
        // (a macro, not a closure: a closure would not inherit the CPU features)
        macro_rules! half {
            ($x16:expr, $y16:expr) => {{
                let acc = V::add_i32(
                    V::mullo_i32(V::cvt_i16_i32($x16), ma),
                    V::mullo_i32(V::cvt_i16_i32($y16), mb),
                );
                let acc = V::add_i32(acc, V::srai_i32::<31>(acc));
                let r = V::add_i32(V::srav_i32(acc, s), V::and_i(V::srav_i32(acc, s1), one));
                V::max_i32(V::min_i32(V::add_i32(r, zc), hi), lo)
            }};
        }
        let r0 = half!(V::lo_i(dx), V::lo_i(dy));
        let r1 = half!(V::hi_i(dx), V::hi_i(dy));
        let w = V::permute4x64::<0b11_01_10_00>(V::packus_i32(r0, r1));
        V::storeu_h(
            out.as_mut_ptr().add(i),
            V::packus_i16_h(V::lo_i(w), V::hi_i(w)),
        );
        i += 16;
    }
    qladd_run_plain(q, &a[i..n], &b[i..n], &mut out[i..n]);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn qladd_run_avx2(q: &QlAdd, a: &[u8], b: &[u8], out: &mut [u8]) {
    qladd_run_x86::<super::x86::Avx2>(q, a, b, out)
}

/// QLinearAdd of two equally shaped tensors.
fn qladd_run(q: &QlAdd, a: &[u8], b: &[u8], out: &mut [u8]) {
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        // SAFETY: NEON was detected at run time; the loop stays inside the three slices.
        unsafe { qladd_run_neon(q, a, b, out) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx2 && (13..=31).contains(&q.shift) {
        // SAFETY: AVX2 was detected at run time; the loop stays inside the three slices.
        unsafe { qladd_run_avx2(q, a, b, out) };
        return;
    }
    #[cfg(target_arch = "arm")]
    if super::simd::features().neon {
        let v = super::neon32::QlAdd {
            ma: q.ma,
            mb: q.mb,
            neg_shift: -q.shift,
            zc: q.zc,
            za: q.za as u32,
            zb: q.zb as u32,
        };
        // SAFETY: NEON was detected at run time; the kernel stays inside the three slices.
        let i = unsafe { super::neon32::qladd_run(&v, a, b, out) };
        return qladd_run_plain(q, &a[i..], &b[i..], &mut out[i..]);
    }
    qladd_run_plain(q, a, b, out)
}

/// `MlasQLinearAdd` on uint8, NEON flavour.
pub(crate) fn qlinear_add(
    a: [&Tensor; 3],
    b: [&Tensor; 3],
    c_scale: &Tensor,
    c_zp: Option<&Tensor>,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let (Data::U8(av), Data::U8(bv)) = (&a[0].data, &b[0].data) else {
        return Err(Error::Unsupported(
            "QLinearAdd on types other than uint8".into(),
        ));
    };
    let sa = a[1].scalar_f32()?;
    let sb = b[1].scalar_f32()?;
    let sc = c_scale.scalar_f32()?;
    let zp1 = |t: Option<&Tensor>| -> Result<i32> {
        match t.map(|t| &t.data) {
            None => Ok(0),
            Some(Data::U8(v)) if v.len() == 1 => Ok(i32::from(v[0])),
            _ => rt("QLinearAdd zero points must be single uint8 values"),
        }
    };
    let (za, zb, zc) = (zp1(Some(a[2]))?, zp1(Some(b[2]))?, zp1(c_zp)?);
    let shape = broadcast_shapes(&[&a[0].shape, &b[0].shape])?;
    let n = numel(&shape)?;
    let mut out = ctx.pool.u8_dirty(n);
    match qladd_params(sa / sc, sb / sc) {
        Some((shift, ma, mb)) => {
            let q = QlAdd {
                za,
                zb,
                zc,
                ma,
                mb,
                shift,
            };
            if a[0].shape == b[0].shape {
                qladd_run(&q, av, bv, &mut out);
            } else {
                binary_into(
                    av,
                    &a[0].shape,
                    bv,
                    &b[0].shape,
                    &shape,
                    &mut out,
                    |x, y| q.one(x, y),
                );
            }
        }
        None => {
            let lo = (0 - zc) as f32;
            let hi = (255 - zc) as f32;
            let zcf = zc as f32;
            let f = |x: u8, y: u8| -> u8 {
                let va = sa * (i32::from(x) - za) as f32;
                let v = super::simd::fma(sb, (i32::from(y) - zb) as f32, va) / sc;
                let v = v.max(lo).min(hi);
                (v + zcf).round_ties_even() as i32 as u8
            };
            binary_into(av, &a[0].shape, bv, &b[0].shape, &shape, &mut out, f);
        }
    }
    Ok(Tensor {
        shape,
        data: Data::U8(out),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantize_rounding() {
        assert_eq!(quantize_one(2.5, 1.0, 0, 0, 255), 2);
        assert_eq!(quantize_one(3.5, 1.0, 0, 0, 255), 4);
        assert_eq!(quantize_one(-1.0, 1.0, 10, 0, 255), 9);
        assert_eq!(quantize_one(1e9, 1.0, 10, 0, 255), 255);
        assert_eq!(quantize_one(f32::NAN, 1.0, 10, 0, 255), 0);
        assert_eq!(quantize_one(-1e9, 0.5, 0, -128, 127), -128);
    }

    #[test]
    fn dynamic_parameters() {
        let (s, z) = dynamic_params(&[-1.0, 0.5, 3.0]);
        assert_eq!(s, 4.0 / 255.0);
        assert_eq!(z, 64); // 1 / (4/255) = 63.75 -> 64
        let (s, z) = dynamic_params(&[0.0, 0.0]);
        assert_eq!((s, z), (1.0, 0));
        let (s, z) = dynamic_params(&[2.0, 4.0]);
        assert_eq!((s, z), (4.0 / 255.0, 0));
    }

    #[test]
    fn qladd_fixed_point_matches_float_closely() {
        let (shift, ma, mb) = qladd_params(0.7, 0.3).unwrap();
        assert!((13..=31).contains(&shift) && ma > mb);
        assert!(qladd_params(1e-6, 0.5).is_none());
        assert!(qladd_params(300.0, 0.5).is_none());
    }
}

#[cfg(test)]
mod simd_tests {
    use super::*;

    /// GatherBlockQuantized against its definition, element by element, for 4 and 8 bits, with and
    /// without zero points, a last block that is cut short, and rows of several blocked lines.
    #[test]
    fn gather_block_quantized_matches_the_definition() {
        let mut st = 77u32;
        let mut rnd = || {
            st = st.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (st >> 16) as u8
        };
        for (bits, dims, block) in [
            (4i64, vec![5usize, 24], 16usize),
            (4, vec![4, 3, 10], 16),
            (4, vec![3, 16], 32),
            (8, vec![5, 40], 16),
            (8, vec![3, 2, 33], 32),
        ] {
            let comp = (8 / bits) as usize;
            let rows = dims[0];
            let qdim = dims[dims.len() - 1] * comp;
            let inner = dims[1..].iter().product::<usize>() * comp;
            let nblk = qdim.div_ceil(block);
            let nscales = rows * inner / qdim * nblk;
            let d: Vec<u8> = (0..rows * inner / comp).map(|_| rnd()).collect();
            let sc: Vec<f32> = (0..nscales)
                .map(|i| [0.013f32, -0.7, 1e-41, 3e38][i % 4] * (1.0 + i as f32 * 0.01))
                .collect();
            let zp: Vec<u8> = (0..nscales).map(|_| rnd()).collect();
            let nib = |v: &[u8], i: usize| i32::from((v[i >> 1] >> (4 * (i & 1))) & 15);
            let data = Tensor {
                shape: dims.clone(),
                data: Data::U8(d.clone()),
            };
            let scales = Tensor {
                shape: vec![nscales],
                data: Data::F32(sc.clone()),
            };
            let zps = Tensor {
                shape: vec![nscales],
                data: Data::U8(zp.clone()),
            };
            let ids = [2i64, 0, -1, 2];
            let ix = Tensor {
                shape: vec![4],
                data: Data::I64(ids.to_vec()),
            };
            for z in [None, Some(&zps)] {
                let mut pool = super::super::pool::Pool::default();
                let mut workers = crate::workers::Workers::new(1);
                let mut ctx = Ctx {
                    pool: &mut pool,
                    threads: 1,
                    workers: &mut workers,
                };
                let got = gather_block_quantized(
                    &data,
                    &ix,
                    &scales,
                    z,
                    bits,
                    block as i64,
                    0,
                    -1,
                    &mut ctx,
                )
                .unwrap();
                let Data::F32(g) = &got.data else { panic!() };
                assert_eq!(g.len(), 4 * inner);
                for (i, &id) in ids.iter().enumerate() {
                    let r = id.rem_euclid(rows as i64) as usize;
                    for e in 0..inner {
                        let di = r * inner + e;
                        let si = di / qdim * nblk + di % qdim / block;
                        let (q, zero) = if bits == 4 {
                            (nib(&d, di), z.map_or(8, |_| nib(&zp, si)))
                        } else {
                            (i32::from(d[di]), z.map_or(128, |_| i32::from(zp[si])))
                        };
                        let want = (q - zero) as f32 * sc[si];
                        assert_eq!(want.to_bits(), g[i * inner + e].to_bits(), "{bits} {di}");
                    }
                }
            }
        }
    }

    #[test]
    fn dynamic_quantize_simd_twins_match_plain() {
        let mut v: Vec<f32> = (0..1003)
            .map(|i| ((i * 7919) % 2001) as f32 * 0.013 - 11.0)
            .collect();
        v[17] = -0.0;
        v[100] = 1e-40;
        for (scale, zp) in [dynamic_params(&v), (0.1, 0), (0.05, 255), (1.0, 128)] {
            let mut a = vec![0u8; v.len()];
            let mut b = vec![0u8; v.len()];
            quantize_u8_plain(&v, scale, zp, &mut a);
            quantize_u8(&v, scale, zp, &mut b);
            assert_eq!(a, b);
        }
        let mut w = v.clone();
        w[3] = f32::NAN;
        w[500] = f32::NAN;
        let mut a = vec![0u8; w.len()];
        let mut b = vec![0u8; w.len()];
        quantize_u8_plain(&w, 0.07, 140, &mut a);
        quantize_u8(&w, 0.07, 140, &mut b);
        assert_eq!(a, b);
        assert_eq!(min_max_plain(&w), min_max(&w));
        for len in [0, 1, 3, 4, 9] {
            let (p, q) = (min_max_plain(&v[..len]), min_max(&v[..len]));
            assert!(p.0 == q.0 && p.1 == q.1, "len {len}");
        }
    }

    /// The x86 quantisation and min/max twins on the lane model (every machine) and on the
    /// hardware (x86-64 with AVX2) against the plain loops: NaN (both signs), ±inf, ±0,
    /// subnormals, exact halves (round half to even), values far outside the clamp range, zero
    /// points 0, 128 and 255, and lengths around the 8- and 16-lane steps.
    #[test]
    fn x86_quantize_twins_match_plain() {
        use crate::ops::{wide::Emu16, x86::Emu};
        #[cfg(target_arch = "x86_64")]
        let avx512 = super::super::simd::test_avx512("dynamic quantisation");
        let edge = [
            f32::NAN,
            -f32::NAN,
            f32::INFINITY,
            -f32::INFINITY,
            0.0,
            -0.0,
            1e-42,
            -1e-42,
            0.5,
            1.5,
            2.5,
            -0.5,
            -2.5,
            127.5,
            128.5,
            254.5,
            3e38,
            -3e38,
        ];
        let mut v: Vec<f32> = (0..1031)
            .map(|i| ((i * 7919) % 4001) as f32 * 0.137 - 270.0)
            .collect();
        for (i, x) in edge.iter().enumerate() {
            v[i * 53 % 1031] = *x;
            v[(i * 29 + 7) % 1031] = *x;
        }
        let nan_free: Vec<f32> = v
            .iter()
            .map(|x| if x.is_nan() { 1.0 } else { *x })
            .collect();
        for (scale, zp) in [
            (1.0f32, 0u8),
            (1.0, 128),
            (1.0, 255),
            (0.07, 140),
            (0.5, 3),
            (1e-30, 0),
            (f32::INFINITY, 7),
            (-0.25, 128),
        ] {
            for len in [0usize, 7, 8, 15, 16, 17, 33, 1031] {
                let mut want = vec![0u8; len];
                quantize_u8_plain(&v[..len], scale, zp, &mut want);
                let mut got = vec![0u8; len];
                // SAFETY: the lane model touches only the slices.
                unsafe { quantize_u8_x86::<Emu>(&v[..len], scale, zp, &mut got) };
                assert_eq!(want, got, "model {scale} {zp} {len}");
                let mut got = vec![0u8; len];
                // SAFETY: as above.
                unsafe { quantize_u8_wide::<Emu16>(&v[..len], scale, zp, &mut got) };
                assert_eq!(want, got, "model16 {scale} {zp} {len}");
                #[cfg(target_arch = "x86_64")]
                if avx512 {
                    let mut h = vec![0u8; len];
                    // SAFETY: the AVX-512 set was detected; the loop stays inside the slices.
                    unsafe { quantize_u8_avx512(&v[..len], scale, zp, &mut h) };
                    assert_eq!(want, h, "avx512 {scale} {zp} {len}");
                }
                #[cfg(target_arch = "x86_64")]
                if super::super::simd::features().avx2 {
                    let mut h = vec![0u8; len];
                    // SAFETY: AVX2 was detected; the loop stays inside the slices.
                    unsafe { quantize_u8_avx2(&v[..len], scale, zp, &mut h) };
                    assert_eq!(want, h, "avx2 {scale} {zp} {len}");
                }
            }
        }
        let same = |p: (f32, f32), q: (f32, f32)| p.0 == q.0 && p.1 == q.1;
        // a NaN after a lane's extreme in the same lane must not drop that extreme
        let mut lanes = vec![1.0f32; 40];
        lanes[0] = -5.0;
        lanes[3] = 9.0;
        lanes[8] = f32::NAN;
        lanes[11] = -f32::NAN;
        for w in [&v, &nan_free, &lanes] {
            for len in [0usize, 1, 7, 8, 9, 16, 31, 32, 40, 64, 100, 135, 1031] {
                let len = len.min(w.len());
                let p = min_max_plain(&w[..len]);
                // SAFETY: the lane model touches only the slice.
                let q = unsafe { min_max_x86::<Emu>(&w[..len]) };
                assert!(same(p, q), "model min_max {len}: {p:?} {q:?}");
                assert_eq!(params_from(p), params_from(q));
                // SAFETY: as above.
                let q = unsafe { min_max_x86::<Emu16>(&w[..len]) };
                assert!(same(p, q), "model16 min_max {len}: {p:?} {q:?}");
                assert_eq!(params_from(p), params_from(q));
                #[cfg(target_arch = "x86_64")]
                if avx512 {
                    // SAFETY: the AVX-512 set was detected; the loop stays inside the slice.
                    let h = unsafe { min_max_avx512(&w[..len]) };
                    assert!(same(p, h), "avx512 min_max {len}: {p:?} {h:?}");
                    assert_eq!(params_from(p), params_from(h));
                }
                #[cfg(target_arch = "x86_64")]
                if super::super::simd::features().avx2 {
                    // SAFETY: AVX2 was detected; the loop stays inside the slice.
                    let h = unsafe { min_max_avx2(&w[..len]) };
                    assert!(same(p, h), "avx2 min_max {len}: {p:?} {h:?}");
                    assert_eq!(params_from(p), params_from(h));
                }
            }
        }
        let all_nan = [f32::NAN; 19];
        // SAFETY: the lane model touches only the slice.
        let q = unsafe { min_max_x86::<Emu>(&all_nan) };
        assert_eq!(q, (f32::MAX, f32::MIN));
    }

    #[test]
    fn qlinear_add_simd_twin_matches_plain() {
        let mut st = 3u32;
        let mut rnd = || {
            st = st.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (st >> 16) as u8
        };
        let n = 16 * 37 + 11;
        let a: Vec<u8> = (0..n)
            .map(|i| if i % 13 == 0 { 255 } else { rnd() })
            .collect();
        let b: Vec<u8> = (0..n)
            .map(|i| if i % 17 == 0 { 0 } else { rnd() })
            .collect();
        let mut tried = 0;
        for (ra, rb) in [
            (0.7f32, 0.3f32),
            (1.9, 0.004),
            (6.2e-5, 6.2e-5),
            (255.0, 3.0),
            (0.5, 0.5),
            (37.0, 120.0),
        ] {
            let Some((shift, ma, mb)) = qladd_params(ra, rb) else {
                continue;
            };
            for (za, zb, zc) in [(0, 0, 0), (255, 255, 255), (128, 3, 77), (0, 255, 128)] {
                let q = QlAdd {
                    za,
                    zb,
                    zc,
                    ma,
                    mb,
                    shift,
                };
                let mut p = vec![0u8; n];
                let mut v = vec![1u8; n];
                qladd_run_plain(&q, &a, &b, &mut p);
                qladd_run(&q, &a, &b, &mut v);
                assert_eq!(p, v, "ratios {ra} {rb} zps {za} {zb} {zc}");
                // and every pair of inputs once
                let all_a: Vec<u8> = (0..65536u32).map(|i| (i >> 8) as u8).collect();
                let all_b: Vec<u8> = (0..65536u32).map(|i| i as u8).collect();
                let mut p = vec![0u8; 65536];
                let mut v = vec![1u8; 65536];
                qladd_run_plain(&q, &all_a, &all_b, &mut p);
                qladd_run(&q, &all_a, &all_b, &mut v);
                assert_eq!(p, v, "all pairs, ratios {ra} {rb}");
                let mut e = vec![2u8; 65536];
                // SAFETY: the lane model touches only the slices.
                unsafe { qladd_run_x86::<crate::ops::x86::Emu>(&q, &all_a, &all_b, &mut e) };
                assert_eq!(p, e, "model all pairs, ratios {ra} {rb}");
                tried += 1;
            }
        }
        assert!(tried >= 16);
        // the rounding shift at both ends of its range and the largest multipliers, every pair
        let all_a: Vec<u8> = (0..65536u32 + 5).map(|i| (i >> 8) as u8).collect();
        let all_b: Vec<u8> = (0..65536u32 + 5).map(|i| i as u8).collect();
        for shift in [13, 14, 20, 30, 31] {
            for (ma, mb) in [
                (0x3f_ffff, 0x3f_ffff),
                (0x20_0000, 1),
                (1, 0x3f_ffff),
                (0x25_1234, 0x30_0001),
            ] {
                for (za, zb, zc) in [(0, 0, 0), (255, 255, 255), (128, 3, 77), (0, 255, 128)] {
                    let q = QlAdd {
                        za,
                        zb,
                        zc,
                        ma,
                        mb,
                        shift,
                    };
                    let mut p = vec![0u8; all_a.len()];
                    qladd_run_plain(&q, &all_a, &all_b, &mut p);
                    let mut e = vec![2u8; all_a.len()];
                    // SAFETY: the lane model touches only the slices.
                    unsafe { qladd_run_x86::<crate::ops::x86::Emu>(&q, &all_a, &all_b, &mut e) };
                    assert_eq!(p, e, "model shift {shift} ma {ma} mb {mb}");
                    let mut v = vec![1u8; all_a.len()];
                    qladd_run(&q, &all_a, &all_b, &mut v);
                    assert_eq!(p, v, "dispatch shift {shift} ma {ma} mb {mb}");
                }
            }
        }
        // the two shift instructions on their own, every shift the parameters allow, the ends of
        // the 32-bit range included: SSRA #31 then SRSHL by -shift against the i64 formula
        #[cfg(target_arch = "aarch64")]
        if crate::ops::simd::features().neon {
            use std::arch::aarch64::*;
            let mut vals = vec![i32::MIN, i32::MIN + 1, -1, 0, 1, i32::MAX - 1, i32::MAX];
            vals.extend((0..4000).map(|_| {
                let h = u32::from(rnd()) << 24 | u32::from(rnd()) << 16;
                (h | u32::from(rnd()) << 8 | u32::from(rnd())) as i32
            }));
            for shift in 13..=31 {
                for c in vals.chunks(4) {
                    let mut v = [0i32; 4];
                    v[..c.len()].copy_from_slice(c);
                    let mut got = [0i32; 4];
                    // SAFETY: NEON was detected above.
                    unsafe {
                        let x = vld1q_s32(v.as_ptr());
                        let x = vsraq_n_s32::<31>(x, x);
                        vst1q_s32(got.as_mut_ptr(), vrshlq_s32(x, vdupq_n_s32(-shift)));
                    }
                    for (l, &x) in v.iter().enumerate() {
                        let acc = x.wrapping_add(x >> 31);
                        let want = (i64::from(acc) + (1i64 << (shift - 1))) >> shift;
                        assert_eq!(i64::from(got[l]), want, "x {x} shift {shift}");
                    }
                }
            }
        }
        // the plain step against the formula it replaced (i64 products)
        let (shift, ma, mb) = qladd_params(0.7, 0.3).unwrap();
        let q = QlAdd {
            za: 120,
            zb: 7,
            zc: 131,
            ma,
            mb,
            shift,
        };
        for x in 0..=255u8 {
            for y in 0..=255u8 {
                let mut acc = (i32::from(x) - 120) * ma + (i32::from(y) - 7) * mb;
                acc += acc >> 31;
                let r = (i64::from(acc) + (1i64 << (shift - 1))) >> shift;
                assert_eq!(q.one(x, y), (r + 131).clamp(0, 255) as u8);
            }
        }
    }
}
