// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Element-wise operators: arithmetic and comparisons with broadcasting, activations, Cast, Clip,
//! Where. All of these are exact in IEEE arithmetic except the transcendental activations, which
//! follow [`super::mathfn`].

use super::broadcast::{binary_into, broadcast_shapes, bstrides, for_each_run};
use super::mathfn;
use super::{BinOp, Ctx, UnOp};
use crate::error::{rt, Error, Result};
use crate::tensor::{f16_to_f32, numel, DType, Data, Tensor};

/// `max(x, 0)` as `vmaxq_f32` (NaN propagates, -0 becomes +0).
#[inline(always)]
pub(crate) fn relu(x: f32) -> f32 {
    if x.is_nan() || x > 0.0 {
        x
    } else {
        0.0
    }
}

/// One run of float arithmetic: `dst[i] = a[i or 0] op b[i or 0]` (`*_scalar`: element 0 repeated).
#[inline(always)]
fn f32_run_body(op: BinOp, a: &[f32], a_scalar: bool, b: &[f32], b_scalar: bool, dst: &mut [f32]) {
    let n = dst.len();
    macro_rules! go {
        ($f:expr) => {{
            let f = $f;
            match (a_scalar, b_scalar) {
                (false, false) => {
                    let (a, b) = (&a[..n], &b[..n]);
                    for i in 0..n {
                        dst[i] = f(a[i], b[i]);
                    }
                }
                (false, true) => {
                    let (a, y) = (&a[..n], b[0]);
                    for i in 0..n {
                        dst[i] = f(a[i], y);
                    }
                }
                (true, false) => {
                    let (x, b) = (a[0], &b[..n]);
                    for i in 0..n {
                        dst[i] = f(x, b[i]);
                    }
                }
                (true, true) => dst.fill(f(a[0], b[0])),
            }
        }};
    }
    match op {
        BinOp::Add => go!(|p: f32, q: f32| p + q),
        BinOp::Sub => go!(|p: f32, q: f32| p - q),
        BinOp::Mul => go!(|p: f32, q: f32| p * q),
        _ => go!(|p: f32, q: f32| p / q),
    }
}

/// NEON twin (IEEE add, sub, mul and div give the same bits in vector and scalar form).
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn f32_run_neon(
    op: BinOp,
    a: &[f32],
    a_scalar: bool,
    b: &[f32],
    b_scalar: bool,
    dst: &mut [f32],
) {
    use std::arch::aarch64::*;
    let n = dst.len();
    assert!(
        (a_scalar && !a.is_empty() || a.len() >= n) && (b_scalar && !b.is_empty() || b.len() >= n)
    );
    let mut i = 0;
    let (pa, pb, pd) = (a.as_ptr(), b.as_ptr(), dst.as_mut_ptr());
    let va = vdupq_n_f32(a[0]);
    let vb = vdupq_n_f32(b[0]);
    while i + 4 <= n {
        let x = if a_scalar { va } else { vld1q_f32(pa.add(i)) };
        let y = if b_scalar { vb } else { vld1q_f32(pb.add(i)) };
        let r = match op {
            BinOp::Add => vaddq_f32(x, y),
            BinOp::Sub => vsubq_f32(x, y),
            BinOp::Mul => vmulq_f32(x, y),
            _ => vdivq_f32(x, y),
        };
        vst1q_f32(pd.add(i), r);
        i += 4;
    }
    let tail = &mut dst[i..];
    let at = if a_scalar { &a[..1] } else { &a[i..] };
    let bt = if b_scalar { &b[..1] } else { &b[i..] };
    f32_run_body(op, at, a_scalar, bt, b_scalar, tail);
}

/// x86 twin of [`f32_run_body`], one vector at a time: each lane is one IEEE `add_f`, `sub_f`,
/// `mul_f` or `div_f`, the same operation the scalar loop performs. (With NaN in both operands
/// which of the two comes out is not fixed: the compiler may swap the operands of a commutative
/// operation in either form.)
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn f32_run_x86<V: super::wide::Wide>(
    op: BinOp,
    a: &[f32],
    a_scalar: bool,
    b: &[f32],
    b_scalar: bool,
    dst: &mut [f32],
) {
    let n = dst.len();
    assert!(
        (a_scalar && !a.is_empty() || a.len() >= n) && (b_scalar && !b.is_empty() || b.len() >= n)
    );
    let mut i = 0;
    let (pa, pb, pd) = (a.as_ptr(), b.as_ptr(), dst.as_mut_ptr());
    let va = V::set1_f(a[0]);
    let vb = V::set1_f(b[0]);
    while i + V::W <= n {
        let x = if a_scalar { va } else { V::loadu_f(pa.add(i)) };
        let y = if b_scalar { vb } else { V::loadu_f(pb.add(i)) };
        let r = match op {
            BinOp::Add => V::add_f(x, y),
            BinOp::Sub => V::sub_f(x, y),
            BinOp::Mul => V::mul_f(x, y),
            _ => V::div_f(x, y),
        };
        V::storeu_f(pd.add(i), r);
        i += V::W;
    }
    let tail = &mut dst[i..];
    let at = if a_scalar { &a[..1] } else { &a[i..] };
    let bt = if b_scalar { &b[..1] } else { &b[i..] };
    f32_run_body(op, at, a_scalar, bt, b_scalar, tail);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma,avx512f,avx512bw,avx512dq,avx512vl,avx512vnni")]
unsafe fn f32_run_avx512(
    op: BinOp,
    a: &[f32],
    a_scalar: bool,
    b: &[f32],
    b_scalar: bool,
    dst: &mut [f32],
) {
    f32_run_x86::<super::wide::Avx512>(op, a, a_scalar, b, b_scalar, dst)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn f32_run_avx2(
    op: BinOp,
    a: &[f32],
    a_scalar: bool,
    b: &[f32],
    b_scalar: bool,
    dst: &mut [f32],
) {
    f32_run_x86::<super::x86::Avx2>(op, a, a_scalar, b, b_scalar, dst)
}

pub(crate) fn f32_run(
    op: BinOp,
    a: &[f32],
    a_scalar: bool,
    b: &[f32],
    b_scalar: bool,
    dst: &mut [f32],
) {
    if dst.is_empty() {
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        // SAFETY: NEON was detected at run time; lengths are asserted inside.
        unsafe { f32_run_neon(op, a, a_scalar, b, b_scalar, dst) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx512_vnni {
        // SAFETY: the AVX-512 set was detected at run time; lengths are asserted inside.
        unsafe { f32_run_avx512(op, a, a_scalar, b, b_scalar, dst) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx2 {
        // SAFETY: AVX2 was detected at run time; lengths are asserted inside.
        unsafe { f32_run_avx2(op, a, a_scalar, b, b_scalar, dst) };
        return;
    }
    f32_run_body(op, a, a_scalar, b, b_scalar, dst)
}

/// Float arithmetic with broadcasting, run by run.
fn binary_f32(
    op: BinOp,
    a: &[f32],
    ash: &[usize],
    b: &[f32],
    bsh: &[usize],
    shape: &[usize],
    dst: &mut [f32],
) {
    if ash == bsh {
        return f32_run(op, a, false, b, false, dst);
    }
    if b.len() == 1 && a.len() == dst.len() {
        return f32_run(op, a, false, b, true, dst);
    }
    if a.len() == 1 && b.len() == dst.len() {
        return f32_run(op, a, true, b, false, dst);
    }
    // One side is the full tensor and the other repeats as a trailing block (e.g. [N, 32, 32] by
    // [32, 32]): whole blocks at a time.
    let trailing = |small: &[usize]| {
        let s: Vec<usize> = small.iter().copied().skip_while(|&d| d == 1).collect();
        !s.is_empty() && shape.len() >= s.len() && shape[shape.len() - s.len()..] == s[..]
    };
    if a.len() == dst.len() && !b.is_empty() && trailing(bsh) {
        for (d, x) in dst.chunks_mut(b.len()).zip(a.chunks(b.len())) {
            f32_run(op, x, false, b, false, d);
        }
        return;
    }
    if b.len() == dst.len() && !a.is_empty() && trailing(ash) {
        for (d, y) in dst.chunks_mut(a.len()).zip(b.chunks(a.len())) {
            f32_run(op, a, false, y, false, d);
        }
        return;
    }
    let sa = bstrides(ash, shape);
    let sb = bstrides(bsh, shape);
    for_each_run(shape, [&sa, &sb], |o, [oa, ob], [ia, ib], n| {
        let d = &mut dst[o..o + n];
        match (ia, ib) {
            (1, 1) => f32_run(op, &a[oa..], false, &b[ob..], false, d),
            (1, 0) => f32_run(op, &a[oa..], false, &b[ob..], true, d),
            (0, 1) => f32_run(op, &a[oa..], true, &b[ob..], false, d),
            (0, 0) => f32_run(op, &a[oa..], true, &b[ob..], true, d),
            _ => {
                for (i, v) in d.iter_mut().enumerate() {
                    let mut one = [0.0f32];
                    f32_run_body(
                        op,
                        &a[oa + i * ia..],
                        true,
                        &b[ob + i * ib..],
                        true,
                        &mut one,
                    );
                    *v = one[0];
                }
            }
        }
    });
}

/// [`binary_f32`] cut along the output's first axis into pieces for the session's threads (when
/// the tensor is large): each piece is the same broadcast over a smaller first dimension, an
/// input with that axis sliced to the piece's rows and an input broadcast along it (lower rank,
/// or size 1) passed whole. Every element is the one IEEE operation of its two inputs, whichever
/// piece computes it.
#[allow(clippy::too_many_arguments)]
fn par_binary_f32(
    op: BinOp,
    a: &[f32],
    ash: &[usize],
    b: &[f32],
    bsh: &[usize],
    shape: &[usize],
    dst: &mut [f32],
    ctx: &mut Ctx,
) {
    let rows = shape.first().copied().unwrap_or(1);
    if shape.len() < 2 || rows < 2 || dst.is_empty() {
        return binary_f32(op, a, ash, b, bsh, shape, dst);
    }
    let row_len = dst.len() / rows;
    let rank = shape.len();
    // the rows [r0, r0 + k) of an input, with its shape
    let part = |v: &'_ [f32], sh: &'_ [usize], r0: usize, k: usize| -> (usize, usize, Vec<usize>) {
        if sh.len() == rank && sh[0] == rows {
            let inner = v.len() / rows;
            let mut s = sh.to_vec();
            s[0] = k;
            (r0 * inner, (r0 + k) * inner, s)
        } else {
            (0, v.len(), sh.to_vec())
        }
    };
    super::par_rows(ctx, dst, rows, row_len, 1, super::COST_MOVE, &|r0, d| {
        let k = d.len() / row_len;
        if k == rows {
            return binary_f32(op, a, ash, b, bsh, shape, d);
        }
        let (a0, a1, sa) = part(a, ash, r0, k);
        let (b0, b1, sb) = part(b, bsh, r0, k);
        let mut so = shape.to_vec();
        so[0] = k;
        binary_f32(op, &a[a0..a1], &sa, &b[b0..b1], &sb, &so, d);
    });
}

pub(crate) fn binary(op: BinOp, a: &Tensor, b: &Tensor, ctx: &mut Ctx) -> Result<Tensor> {
    let shape = broadcast_shapes(&[&a.shape, &b.shape])?;
    let n = numel(&shape)?;
    let (ash, bsh) = (&a.shape[..], &b.shape[..]);
    macro_rules! arith {
        ($x:expr, $y:expr, $alloc:ident, $variant:ident, $add:expr, $sub:expr, $mul:expr, $div:expr) => {{
            let mut d = ctx.pool.$alloc(n);
            match op {
                BinOp::Add => binary_into($x, ash, $y, bsh, &shape, &mut d, $add),
                BinOp::Sub => binary_into($x, ash, $y, bsh, &shape, &mut d, $sub),
                BinOp::Mul => binary_into($x, ash, $y, bsh, &shape, &mut d, $mul),
                BinOp::Div => binary_into($x, ash, $y, bsh, &shape, &mut d, $div),
                _ => unreachable!(),
            }
            Data::$variant(d)
        }};
    }
    macro_rules! compare {
        ($x:expr, $y:expr, $f:expr) => {{
            let mut d = ctx.pool.bool(n);
            binary_into($x, ash, $y, bsh, &shape, &mut d, $f);
            Data::Bool(d)
        }};
    }
    let data = match (op, &a.data, &b.data) {
        (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, Data::F32(x), Data::F32(y)) => {
            let mut d = ctx.pool.f32_dirty(n);
            par_binary_f32(op, x, ash, y, bsh, &shape, &mut d, ctx);
            Data::F32(d)
        }
        (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, Data::I64(x), Data::I64(y)) => {
            if op == BinOp::Div && y.contains(&0) {
                return rt("integer division by zero");
            }
            arith!(
                x,
                y,
                i64,
                I64,
                |p: i64, q: i64| p.wrapping_add(q),
                |p: i64, q: i64| p.wrapping_sub(q),
                |p: i64, q: i64| p.wrapping_mul(q),
                |p: i64, q: i64| p.wrapping_div(q)
            )
        }
        (BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div, Data::I32(x), Data::I32(y)) => {
            if op == BinOp::Div && y.contains(&0) {
                return rt("integer division by zero");
            }
            arith!(
                x,
                y,
                i32,
                I32,
                |p: i32, q: i32| p.wrapping_add(q),
                |p: i32, q: i32| p.wrapping_sub(q),
                |p: i32, q: i32| p.wrapping_mul(q),
                |p: i32, q: i32| p.wrapping_div(q)
            )
        }
        (BinOp::Equal, Data::F32(x), Data::F32(y)) => compare!(x, y, |p: f32, q: f32| p == q),
        (BinOp::Equal, Data::I64(x), Data::I64(y)) => compare!(x, y, |p: i64, q: i64| p == q),
        (BinOp::Equal, Data::I32(x), Data::I32(y)) => compare!(x, y, |p: i32, q: i32| p == q),
        (BinOp::Equal, Data::Bool(x), Data::Bool(y)) => compare!(x, y, |p: bool, q: bool| p == q),
        (BinOp::Equal, Data::U8(x), Data::U8(y)) => compare!(x, y, |p: u8, q: u8| p == q),
        (BinOp::GreaterOrEqual, Data::F32(x), Data::F32(y)) => {
            compare!(x, y, |p: f32, q: f32| p >= q)
        }
        (BinOp::GreaterOrEqual, Data::I64(x), Data::I64(y)) => {
            compare!(x, y, |p: i64, q: i64| p >= q)
        }
        (BinOp::GreaterOrEqual, Data::I32(x), Data::I32(y)) => {
            compare!(x, y, |p: i32, q: i32| p >= q)
        }
        (BinOp::And, Data::Bool(x), Data::Bool(y)) => compare!(x, y, |p: bool, q: bool| p && q),
        _ => {
            return rt(format!(
                "{op:?} is not implemented for {:?} and {:?}",
                a.dtype(),
                b.dtype()
            ));
        }
    };
    Ok(Tensor { shape, data })
}

pub(crate) fn unary(op: UnOp, x: &Tensor, ctx: &mut Ctx) -> Result<Tensor> {
    let Data::F32(v) = &x.data else {
        return rt(format!("{op:?} needs float input, got {:?}", x.dtype()));
    };
    let mut d = ctx.pool.f32_dirty(v.len());
    match op {
        UnOp::Relu => d.iter_mut().zip(v).for_each(|(o, &a)| *o = relu(a)),
        UnOp::Erf => mathfn::erf_slice(v, &mut d),
        UnOp::Log => mathfn::log_slice(v, &mut d),
        UnOp::Sigmoid => mathfn::logistic_slice(v, &mut d),
    }
    Ok(Tensor {
        shape: x.shape.clone(),
        data: Data::F32(d),
    })
}

pub(crate) fn where_(c: &Tensor, x: &Tensor, y: &Tensor, ctx: &mut Ctx) -> Result<Tensor> {
    let Data::Bool(cv) = &c.data else {
        return rt("Where condition must be bool");
    };
    if x.dtype() != y.dtype() {
        return rt("Where branches must have the same type");
    }
    let shape = broadcast_shapes(&[&c.shape, &x.shape, &y.shape])?;
    let n = numel(&shape)?;
    let sc = bstrides(&c.shape, &shape);
    let sx = bstrides(&x.shape, &shape);
    let sy = bstrides(&y.shape, &shape);
    fn go<T: Copy>(
        cv: &[bool],
        xv: &[T],
        yv: &[T],
        d: &mut [T],
        shape: &[usize],
        s: [&[usize]; 3],
    ) {
        for_each_run(shape, s, |o, [oc, ox, oy], [ic, ix, iy], len| {
            for i in 0..len {
                d[o + i] = if cv[oc + i * ic] {
                    xv[ox + i * ix]
                } else {
                    yv[oy + i * iy]
                };
            }
        });
    }
    let s = [&sc[..], &sx[..], &sy[..]];
    let data = match (&x.data, &y.data) {
        (Data::F32(a), Data::F32(b)) => {
            let mut d = ctx.pool.f32(n);
            go(cv, a, b, &mut d, &shape, s);
            Data::F32(d)
        }
        (Data::I64(a), Data::I64(b)) => {
            let mut d = ctx.pool.i64(n);
            go(cv, a, b, &mut d, &shape, s);
            Data::I64(d)
        }
        (Data::I32(a), Data::I32(b)) => {
            let mut d = ctx.pool.i32(n);
            go(cv, a, b, &mut d, &shape, s);
            Data::I32(d)
        }
        (Data::Bool(a), Data::Bool(b)) => {
            let mut d = ctx.pool.bool(n);
            go(cv, a, b, &mut d, &shape, s);
            Data::Bool(d)
        }
        _ => return rt(format!("Where is not implemented for {:?}", x.dtype())),
    };
    Ok(Tensor { shape, data })
}

pub(crate) fn cast(x: &Tensor, to: DType, ctx: &mut Ctx) -> Result<Tensor> {
    let n = x.len();
    macro_rules! conv {
        ($alloc:ident, $variant:ident, $f:expr) => {{
            let mut d = ctx.pool.$alloc(n);
            match &x.data {
                Data::F32(v) => d
                    .iter_mut()
                    .zip(v)
                    .for_each(|(o, &a)| *o = $f(f64::from(a), a != 0.0)),
                Data::F16(v) => d.iter_mut().zip(v).for_each(|(o, &a)| {
                    let a = f16_to_f32(a);
                    *o = $f(f64::from(a), a != 0.0)
                }),
                Data::I64(v) => d
                    .iter_mut()
                    .zip(v)
                    .for_each(|(o, &a)| *o = $f(a as f64, a != 0)),
                Data::I32(v) => d
                    .iter_mut()
                    .zip(v)
                    .for_each(|(o, &a)| *o = $f(f64::from(a), a != 0)),
                Data::U8(v) => d
                    .iter_mut()
                    .zip(v)
                    .for_each(|(o, &a)| *o = $f(f64::from(a), a != 0)),
                Data::I8(v) => d
                    .iter_mut()
                    .zip(v)
                    .for_each(|(o, &a)| *o = $f(f64::from(a), a != 0)),
                Data::Bool(v) => d
                    .iter_mut()
                    .zip(v)
                    .for_each(|(o, &a)| *o = $f(if a { 1.0 } else { 0.0 }, a)),
            }
            Data::$variant(d)
        }};
    }
    // i64 -> f32 must round once (not via f64), so it gets its own path.
    let data = match (to, &x.data) {
        (DType::F32, Data::I64(v)) => {
            let mut d = ctx.pool.f32(n);
            d.iter_mut().zip(v).for_each(|(o, &a)| *o = a as f32);
            Data::F32(d)
        }
        (DType::F32, Data::I32(v)) => {
            let mut d = ctx.pool.f32(n);
            d.iter_mut().zip(v).for_each(|(o, &a)| *o = a as f32);
            Data::F32(d)
        }
        (DType::F32, _) => conv!(f32, F32, |v: f64, _| v as f32),
        (DType::I64, _) => conv!(i64, I64, |v: f64, _| v as i64),
        (DType::I32, _) => conv!(i32, I32, |v: f64, _| v as i32),
        (DType::U8, _) => conv!(u8, U8, |v: f64, _| (v as i64) as u8),
        (DType::I8, _) => conv!(i8, I8, |v: f64, _| (v as i64) as i8),
        (DType::Bool, _) => conv!(bool, Bool, |_, nz: bool| nz),
        (DType::F16, _) => return Err(Error::Unsupported("Cast to float16".into())),
    };
    Ok(Tensor {
        shape: x.shape.clone(),
        data,
    })
}

pub(crate) fn clip(
    x: &Tensor,
    lo: Option<&Tensor>,
    hi: Option<&Tensor>,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    match &x.data {
        Data::F32(v) => {
            let lo = lo.map(|t| t.scalar_f32()).transpose()?.unwrap_or(f32::MIN);
            let hi = hi.map(|t| t.scalar_f32()).transpose()?.unwrap_or(f32::MAX);
            let mut d = ctx.pool.f32(v.len());
            // Eigen cwiseMax then cwiseMin (vmaxq / vminq): NaN propagates.
            for (o, &a) in d.iter_mut().zip(v) {
                let t = if a.is_nan() || a > lo { a } else { lo };
                *o = if t.is_nan() || t < hi { t } else { hi };
            }
            Ok(Tensor {
                shape: x.shape.clone(),
                data: Data::F32(d),
            })
        }
        Data::I64(v) => {
            let get = |t: Option<&Tensor>, dflt: i64| -> Result<i64> {
                match t {
                    None => Ok(dflt),
                    Some(t) => t
                        .to_i64_vec()?
                        .first()
                        .copied()
                        .ok_or_else(|| Error::Runtime("empty Clip bound".into())),
                }
            };
            let (l, h) = (get(lo, i64::MIN)?, get(hi, i64::MAX)?);
            let mut d = ctx.pool.i64(v.len());
            d.iter_mut().zip(v).for_each(|(o, &a)| *o = a.max(l).min(h));
            Ok(Tensor {
                shape: x.shape.clone(),
                data: Data::I64(d),
            })
        }
        _ => rt(format!("Clip is not implemented for {:?}", x.dtype())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_runs_simd_twin_matches_plain() {
        let a: Vec<f32> = (0..37).map(|i| (i as f32 - 18.0) * 0.37).collect();
        let mut b: Vec<f32> = (0..37).map(|i| 1.0 / (i as f32 - 3.5)).collect();
        b[5] = 0.0;
        b[6] = f32::NAN;
        for op in [BinOp::Add, BinOp::Sub, BinOp::Mul, BinOp::Div] {
            for (sa, sb) in [(false, false), (false, true), (true, false)] {
                let mut x = vec![0.0f32; 37];
                let mut y = vec![0.0f32; 37];
                f32_run_body(op, &a, sa, &b, sb, &mut x);
                f32_run(op, &a, sa, &b, sb, &mut y);
                assert_eq!(
                    x.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    y.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
                );
            }
        }
    }

    /// The x86 twin on the lane model (every machine) and on the hardware (x86-64 with AVX2): edge
    /// values, all four operations, scalar operands on either side and on both, an infinite scalar
    /// too, tails. Results that are not NaN are compared bit for bit. With a NaN in one operand
    /// the model's result bits are fixed; with NaN in both, and on x86-64, only NaN-ness is.
    #[test]
    fn x86_float_runs_match_plain() {
        let edge = [
            0.0f32,
            -0.0,
            f32::INFINITY,
            -f32::INFINITY,
            1e-42,
            3e38,
            -3e38,
            1.0,
        ];
        let a: Vec<f32> = (0..45)
            .map(|i| {
                if i % 4 == 1 {
                    edge[i % 8]
                } else {
                    (i as f32 - 18.0) * 0.37
                }
            })
            .collect();
        let mut b: Vec<f32> = (0..45)
            .map(|i| {
                if i % 3 == 2 {
                    edge[(i / 3) % 8]
                } else {
                    1.0 / (i as f32 - 3.5)
                }
            })
            .collect();
        b[6] = f32::NAN;
        b[20] = -f32::NAN;
        let mut an = a.clone();
        an[20] = f32::NAN;
        // infinities where a scalar operand is read: against the other operand's infinities and
        // zeros, and with each other (inf - inf, inf * 0, inf / inf)
        let (mut ai, mut am) = (a.clone(), a.clone());
        ai[0] = f32::INFINITY;
        am[0] = -f32::INFINITY;
        let mut bi = b.clone();
        bi[0] = f32::INFINITY;
        for op in [BinOp::Add, BinOp::Sub, BinOp::Mul, BinOp::Div] {
            for (sa, sb) in [(false, false), (false, true), (true, false), (true, true)] {
                for len in [1usize, 7, 8, 9, 16, 45] {
                    for (av, b, exact) in [
                        (&a, &b, true),
                        (&an, &b, false),
                        (&ai, &b, true),
                        (&am, &b, true),
                        (&a, &bi, true),
                        (&ai, &bi, true),
                        (&am, &bi, true),
                    ] {
                        let mut x = vec![0.0f32; len];
                        let mut y = vec![1.0f32; len];
                        f32_run_body(op, av, sa, b, sb, &mut x);
                        // SAFETY: the lane model touches only the slices, as asserted inside.
                        unsafe { f32_run_x86::<crate::ops::x86::Emu>(op, av, sa, b, sb, &mut y) };
                        let same = |p: f32, q: f32, exact: bool| {
                            p.to_bits() == q.to_bits() || (!exact && p.is_nan() && q.is_nan())
                        };
                        let exact = exact && !cfg!(target_arch = "x86_64");
                        for (&p, &q) in x.iter().zip(&y) {
                            assert!(same(p, q, exact), "model {op:?} {sa} {sb} {len}");
                        }
                        // SAFETY: as above.
                        unsafe {
                            f32_run_x86::<crate::ops::wide::Emu16>(op, av, sa, b, sb, &mut y)
                        };
                        for (&p, &q) in x.iter().zip(&y) {
                            assert!(same(p, q, exact), "model16 {op:?} {sa} {sb} {len}");
                        }
                        #[cfg(target_arch = "x86_64")]
                        if crate::ops::simd::features().avx512_vnni {
                            let mut h = vec![2.0f32; len];
                            // SAFETY: the AVX-512 set was detected; lengths asserted inside.
                            unsafe { f32_run_avx512(op, av, sa, b, sb, &mut h) };
                            for (&p, &q) in x.iter().zip(&h) {
                                assert!(same(p, q, false), "avx512 {op:?} {sa} {sb} {len}");
                            }
                        }
                        #[cfg(target_arch = "x86_64")]
                        if crate::ops::simd::features().avx2 {
                            let mut h = vec![2.0f32; len];
                            // SAFETY: AVX2 was detected; lengths asserted inside.
                            unsafe { f32_run_avx2(op, av, sa, b, sb, &mut h) };
                            for (&p, &q) in x.iter().zip(&h) {
                                assert!(same(p, q, false), "avx2 {op:?} {sa} {sb} {len}");
                            }
                        }
                    }
                }
            }
        }
    }
}
