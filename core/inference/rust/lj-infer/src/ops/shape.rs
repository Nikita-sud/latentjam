// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Shape and data-movement operators. None of them changes a value, so all are exact.

use super::broadcast::{broadcast_shapes, bstrides, for_each_run};
use super::pool::Pool;
use super::{Ctx, PadMode};
use crate::error::{rt, Error, Result};
use crate::tensor::{numel, Data, Tensor};

/// Element types, so data-movement kernels can be written once.
pub(crate) trait Elem: Copy + Default + 'static {
    fn alloc(pool: &mut Pool, n: usize) -> Vec<Self>;
    /// Unspecified contents: only for outputs written completely.
    fn alloc_dirty(pool: &mut Pool, n: usize) -> Vec<Self>;
    fn wrap(v: Vec<Self>) -> Data;
    fn view(d: &Data) -> &[Self];
}

macro_rules! elem {
    ($t:ty, $variant:ident, $alloc:ident, $dirty:ident) => {
        impl Elem for $t {
            fn alloc(pool: &mut Pool, n: usize) -> Vec<Self> {
                pool.$alloc(n)
            }
            fn alloc_dirty(pool: &mut Pool, n: usize) -> Vec<Self> {
                pool.$dirty(n)
            }
            fn wrap(v: Vec<Self>) -> Data {
                Data::$variant(v)
            }
            fn view(d: &Data) -> &[Self] {
                match d {
                    Data::$variant(v) => v,
                    _ => &[],
                }
            }
        }
    };
}
elem!(f32, F32, f32, f32_dirty);
elem!(i64, I64, i64, i64_dirty);
elem!(i32, I32, i32, i32_dirty);
elem!(u8, U8, u8, u8_dirty);
elem!(i8, I8, i8, i8_dirty);
elem!(bool, Bool, bool, bool_dirty);
impl Elem for u16 {
    fn alloc(_: &mut Pool, n: usize) -> Vec<Self> {
        vec![0; n]
    }
    fn alloc_dirty(_: &mut Pool, n: usize) -> Vec<Self> {
        vec![0; n]
    }
    fn wrap(v: Vec<Self>) -> Data {
        Data::F16(v)
    }
    fn view(d: &Data) -> &[Self] {
        match d {
            Data::F16(v) => v,
            _ => &[],
        }
    }
}

/// Runs a generic body with `$T` bound to the element type of `$data`.
macro_rules! dispatch {
    ($data:expr, $T:ident => $body:expr) => {
        match $data {
            Data::F32(_) => {
                type $T = f32;
                $body
            }
            Data::I64(_) => {
                type $T = i64;
                $body
            }
            Data::I32(_) => {
                type $T = i32;
                $body
            }
            Data::U8(_) => {
                type $T = u8;
                $body
            }
            Data::I8(_) => {
                type $T = i8;
                $body
            }
            Data::Bool(_) => {
                type $T = bool;
                $body
            }
            Data::F16(_) => {
                type $T = u16;
                $body
            }
        }
    };
}

/// Normalises a possibly negative axis against `rank`.
pub(crate) fn norm_axis(axis: i64, rank: usize) -> Result<usize> {
    let r = rank as i64;
    let a = if axis < 0 { axis + r } else { axis };
    if a < 0 || a >= r.max(1) && !(r == 0 && a == 0) {
        return rt(format!("axis {axis} is out of range for rank {rank}"));
    }
    Ok(a as usize)
}

pub(crate) fn copy(x: &Tensor, ctx: &mut Ctx) -> Tensor {
    dispatch!(&x.data, T => {
        let src = T::view(&x.data);
        let mut d = T::alloc_dirty(ctx.pool, src.len());
        d.copy_from_slice(src);
        Tensor { shape: x.shape.clone(), data: T::wrap(d) }
    })
}

/// Same data under a new shape (a copy; the session moves instead when it can).
pub(crate) fn with_shape(x: &Tensor, shape: Vec<usize>, ctx: &mut Ctx) -> Tensor {
    let mut t = copy(x, ctx);
    t.shape = shape;
    t
}

pub(crate) fn shape(x: &Tensor, start: i64, end: Option<i64>) -> Result<Tensor> {
    let r = x.shape.len() as i64;
    let clampi = |v: i64| -> usize { (if v < 0 { v + r } else { v }).clamp(0, r) as usize };
    let s = clampi(start);
    let e = clampi(end.unwrap_or(r));
    let v: Vec<i64> = if s < e {
        x.shape[s..e].iter().map(|&d| d as i64).collect()
    } else {
        Vec::new()
    };
    Tensor::from_i64(vec![v.len()], v)
}

fn indices(t: &Tensor) -> Result<Vec<i64>> {
    match &t.data {
        Data::I64(v) => Ok(v.clone()),
        Data::I32(v) => Ok(v.iter().map(|&x| i64::from(x)).collect()),
        _ => rt("indices must be int32 or int64"),
    }
}

pub(crate) fn gather(x: &Tensor, idx: &Tensor, axis: i64, ctx: &mut Ctx) -> Result<Tensor> {
    let rank = x.shape.len();
    if rank == 0 {
        return rt("Gather on a scalar");
    }
    let axis = norm_axis(axis, rank)?;
    let ids = indices(idx)?;
    let dim = x.shape[axis];
    let outer: usize = x.shape[..axis].iter().product();
    let inner: usize = x.shape[axis + 1..].iter().product();
    let mut shape = x.shape[..axis].to_vec();
    shape.extend_from_slice(&idx.shape);
    shape.extend_from_slice(&x.shape[axis + 1..]);
    let mut resolved = Vec::with_capacity(ids.len());
    for &i in &ids {
        let j = if i < 0 { i + dim as i64 } else { i };
        if j < 0 || j >= dim as i64 {
            return rt(format!(
                "Gather index {i} is out of range for a dimension of {dim}"
            ));
        }
        resolved.push(j as usize);
    }
    let n = numel(&shape)?;
    let data = dispatch!(&x.data, T => {
        let src = T::view(&x.data);
        let mut d = T::alloc(ctx.pool, n);
        let mut o = 0;
        for b in 0..outer {
            for &j in &resolved {
                let s = (b * dim + j) * inner;
                d[o..o + inner].copy_from_slice(&src[s..s + inner]);
                o += inner;
            }
        }
        T::wrap(d)
    });
    Ok(Tensor { shape, data })
}

pub(crate) fn unsqueeze_shape(x: &[usize], axes: &[i64]) -> Result<Vec<usize>> {
    let r = x.len() + axes.len();
    let mut ins = vec![false; r];
    for &a in axes {
        let a = norm_axis(a, r)?;
        if ins[a] {
            return rt("Unsqueeze axes repeat");
        }
        ins[a] = true;
    }
    let mut it = x.iter();
    Ok(ins
        .iter()
        .map(|&i| if i { 1 } else { *it.next().unwrap_or(&1) })
        .collect())
}

pub(crate) fn unsqueeze_axes(attr: Option<&[i64]>, input: Option<&Tensor>) -> Result<Vec<i64>> {
    match (attr, input) {
        (Some(a), _) => Ok(a.to_vec()),
        (None, Some(t)) => t.to_i64_vec(),
        (None, None) => rt("Unsqueeze needs axes"),
    }
}

pub(crate) fn unsqueeze(
    x: &Tensor,
    attr: Option<&[i64]>,
    axes: Option<&Tensor>,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let s = unsqueeze_shape(&x.shape, &unsqueeze_axes(attr, axes)?)?;
    Ok(with_shape(x, s, ctx))
}

pub(crate) fn concat(xs: &[&Tensor], axis: i64, ctx: &mut Ctx) -> Result<Tensor> {
    let Some(first) = xs.first() else {
        return rt("Concat with no inputs");
    };
    let rank = first.shape.len();
    let axis = norm_axis(axis, rank)?;
    let mut shape = first.shape.clone();
    shape[axis] = 0;
    for x in xs {
        if x.shape.len() != rank || x.dtype() != first.dtype() {
            return rt("Concat inputs differ in rank or type");
        }
        for d in 0..rank {
            if d != axis && x.shape[d] != first.shape[d] {
                return rt(format!(
                    "Concat shapes {:?} and {:?} differ",
                    first.shape, x.shape
                ));
            }
        }
        shape[axis] += x.shape[axis];
    }
    let outer: usize = shape[..axis].iter().product();
    let inner: usize = shape[axis + 1..].iter().product();
    let n = numel(&shape)?;
    let data = dispatch!(&first.data, T => {
        let mut d = T::alloc_dirty(ctx.pool, n);
        let mut o = 0;
        for b in 0..outer {
            for x in xs {
                let len = x.shape[axis] * inner;
                let src = T::view(&x.data);
                d[o..o + len].copy_from_slice(&src[b * len..(b + 1) * len]);
                o += len;
            }
        }
        T::wrap(d)
    });
    Ok(Tensor { shape, data })
}

/// Per-axis (start, step, count) of a Slice.
pub(crate) fn slice_plan(
    shape: &[usize],
    starts: &Tensor,
    ends: &Tensor,
    axes: Option<&Tensor>,
    steps: Option<&Tensor>,
) -> Result<Vec<(i64, i64, usize)>> {
    let rank = shape.len();
    let st = starts.to_i64_vec()?;
    let en = ends.to_i64_vec()?;
    if st.len() != en.len() {
        return rt("Slice starts and ends differ in length");
    }
    let ax: Vec<i64> = match axes {
        Some(a) => a.to_i64_vec()?,
        None => (0..st.len() as i64).collect(),
    };
    let sp: Vec<i64> = match steps {
        Some(s) => s.to_i64_vec()?,
        None => vec![1; st.len()],
    };
    if ax.len() != st.len() || sp.len() != st.len() {
        return rt("Slice axes or steps differ in length");
    }
    let mut plan: Vec<(i64, i64, usize)> = shape.iter().map(|&d| (0, 1, d)).collect();
    let mut seen = vec![false; rank];
    for i in 0..st.len() {
        let a = norm_axis(ax[i], rank)?;
        if seen[a] {
            return rt("Slice axes repeat");
        }
        seen[a] = true;
        let d = shape[a] as i64;
        let step = sp[i];
        if step == 0 {
            return rt("Slice step is zero");
        }
        let fix = |v: i64| if v < 0 { v.saturating_add(d) } else { v };
        let (s, e) = (fix(st[i]), fix(en[i]));
        let (s, e) = if step > 0 {
            (s.clamp(0, d), e.clamp(0, d))
        } else if d == 0 {
            (0, 0)
        } else {
            (s.clamp(0, d - 1), e.clamp(-1, d - 1))
        };
        let count = if step > 0 {
            if e > s {
                (e - s + step - 1) / step
            } else {
                0
            }
        } else if s > e {
            (s - e + (-step) - 1) / (-step)
        } else {
            0
        };
        plan[a] = (s, step, count as usize);
    }
    Ok(plan)
}

pub(crate) fn slice(
    x: &Tensor,
    starts: &Tensor,
    ends: &Tensor,
    axes: Option<&Tensor>,
    steps: Option<&Tensor>,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let plan = slice_plan(&x.shape, starts, ends, axes, steps)?;
    let shape: Vec<usize> = plan.iter().map(|p| p.2).collect();
    let n = numel(&shape)?;
    let rank = shape.len();
    // input strides
    let mut ist = vec![1usize; rank];
    for i in (0..rank.saturating_sub(1)).rev() {
        ist[i] = ist[i + 1] * x.shape[i + 1];
    }
    let data = dispatch!(&x.data, T => {
        let src = T::view(&x.data);
        let mut d = T::alloc_dirty(ctx.pool, n);
        if n > 0 {
            if rank == 0 {
                d[0] = src[0];
            } else {
                let mut idx = vec![0usize; rank];
                let inner = shape[rank - 1];
                let (s_in, st_in, _) = plan[rank - 1];
                let mut o = 0;
                loop {
                    let mut base: i64 = 0;
                    for k in 0..rank - 1 {
                        base += (plan[k].0 + plan[k].1 * idx[k] as i64) * ist[k] as i64;
                    }
                    if st_in == 1 {
                        let b = (base + s_in) as usize;
                        d[o..o + inner].copy_from_slice(&src[b..b + inner]);
                    } else {
                        for j in 0..inner {
                            d[o + j] = src[(base + s_in + st_in * j as i64) as usize];
                        }
                    }
                    o += inner;
                    if o >= n {
                        break;
                    }
                    let mut k = rank - 1;
                    loop {
                        k -= 1;
                        idx[k] += 1;
                        if idx[k] < shape[k] {
                            break;
                        }
                        idx[k] = 0;
                    }
                }
            }
        }
        T::wrap(d)
    });
    Ok(Tensor { shape, data })
}

pub(crate) fn reshape_shape(x: &[usize], target: &Tensor, allowzero: bool) -> Result<Vec<usize>> {
    let t = target.to_i64_vec()?;
    let total = numel(x)?;
    let mut out = Vec::with_capacity(t.len());
    let mut infer = None;
    for (i, &v) in t.iter().enumerate() {
        if v == -1 {
            if infer.is_some() {
                return rt("Reshape has two -1 dimensions");
            }
            infer = Some(i);
            out.push(1);
        } else if v == 0 && !allowzero {
            let Some(&d) = x.get(i) else {
                return rt("Reshape copies a dimension that does not exist");
            };
            out.push(d);
        } else if v < 0 {
            return rt(format!("Reshape dimension {v}"));
        } else {
            out.push(v as usize);
        }
    }
    let known = numel(&out)?;
    if let Some(i) = infer {
        if known == 0 || total % known != 0 {
            return rt(format!("cannot reshape {x:?} to {t:?}"));
        }
        out[i] = total / known;
    } else if known != total {
        return rt(format!("cannot reshape {x:?} to {t:?}"));
    }
    Ok(out)
}

pub(crate) fn reshape(
    x: &Tensor,
    target: &Tensor,
    allowzero: bool,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let s = reshape_shape(&x.shape, target, allowzero)?;
    Ok(with_shape(x, s, ctx))
}

pub(crate) fn flatten_shape(x: &[usize], axis: i64) -> Result<Vec<usize>> {
    let r = x.len() as i64;
    let a = if axis < 0 { axis + r } else { axis };
    if a < 0 || a > r {
        return rt(format!("Flatten axis {axis} out of range"));
    }
    let a = a as usize;
    Ok(vec![x[..a].iter().product(), x[a..].iter().product()])
}

pub(crate) fn flatten(x: &Tensor, axis: i64, ctx: &mut Ctx) -> Result<Tensor> {
    let s = flatten_shape(&x.shape, axis)?;
    Ok(with_shape(x, s, ctx))
}

/// `dst[j * r + i] = src[i * c + j]` (an `r` x `c` matrix transposed).
pub(crate) fn transpose_tiles<T: Copy>(src: &[T], r: usize, c: usize, dst: &mut [T]) {
    // four source rows at a time: each column gives four neighbouring destination elements
    let mut i = 0;
    while i + 4 <= r {
        let (r0, r1, r2, r3) = (
            &src[i * c..(i + 1) * c],
            &src[(i + 1) * c..(i + 2) * c],
            &src[(i + 2) * c..(i + 3) * c],
            &src[(i + 3) * c..(i + 4) * c],
        );
        for j in 0..c {
            let d = &mut dst[j * r + i..j * r + i + 4];
            d[0] = r0[j];
            d[1] = r1[j];
            d[2] = r2[j];
            d[3] = r3[j];
        }
        i += 4;
    }
    while i < r {
        for j in 0..c {
            dst[j * r + i] = src[i * c + j];
        }
        i += 1;
    }
}

pub(crate) fn transpose(x: &Tensor, perm: Option<&[i64]>, ctx: &mut Ctx) -> Result<Tensor> {
    let rank = x.shape.len();
    let perm: Vec<usize> = match perm {
        Some(p) => {
            if p.len() != rank {
                return rt("Transpose perm has the wrong length");
            }
            let mut seen = vec![false; rank];
            let mut v = Vec::with_capacity(rank);
            for &a in p {
                let a = norm_axis(a, rank)?;
                if seen[a] {
                    return rt("Transpose perm repeats an axis");
                }
                seen[a] = true;
                v.push(a);
            }
            v
        }
        None => (0..rank).rev().collect(),
    };
    let shape: Vec<usize> = perm.iter().map(|&p| x.shape[p]).collect();
    // Axes of size 1 do not move data: drop them, then merge input axes that stay neighbours.
    let keep: Vec<usize> = (0..rank).filter(|&a| x.shape[a] != 1).collect();
    let mut rshape: Vec<usize> = keep.iter().map(|&a| x.shape[a]).collect();
    let mut rperm: Vec<usize> = perm
        .iter()
        .filter(|&&p| x.shape[p] != 1)
        .map(|&p| keep.iter().position(|&k| k == p).unwrap_or(0))
        .collect();
    let mut i = 0;
    while i + 1 < rperm.len() {
        if rperm[i + 1] == rperm[i] + 1 {
            let a = rperm[i];
            rshape[a] *= rshape[a + 1];
            rshape.remove(a + 1);
            rperm.remove(i + 1);
            for p in rperm.iter_mut() {
                if *p > a {
                    *p -= 1;
                }
            }
        } else {
            i += 1;
        }
    }
    let rr = rperm.len();
    let mut ist = vec![1usize; rr];
    for i in (0..rr.saturating_sub(1)).rev() {
        ist[i] = ist[i + 1] * rshape[i + 1];
    }
    let st: Vec<usize> = rperm.iter().map(|&p| ist[p]).collect();
    let oshape: Vec<usize> = rperm.iter().map(|&p| rshape[p]).collect();
    let n = numel(&shape)?;
    // the last two (merged) axes swapped, the rest in place: batched 2-D transposes in tiles
    let swap2 = rr >= 2
        && rperm[rr - 1] == rr - 2
        && rperm[rr - 2] == rr - 1
        && (0..rr - 2).all(|i| rperm[i] == i);
    let data = dispatch!(&x.data, T => {
        let src = T::view(&x.data);
        let mut d = T::alloc_dirty(ctx.pool, n);
        if swap2 {
            let (r, c) = (rshape[rr - 2], rshape[rr - 1]);
            if let Some(batches) = n.checked_div(r * c) {
                // batch by batch, batches split over the threads
                super::par_rows(ctx, &mut d, batches, r * c, 1, super::COST_MOVE, &|b0, o| {
                    let s = &src[b0 * r * c..b0 * r * c + o.len()];
                    for (sb, db) in s.chunks_exact(r * c).zip(o.chunks_exact_mut(r * c)) {
                        transpose_tiles(sb, r, c, db);
                    }
                });
            }
            return Ok(Tensor { shape, data: T::wrap(d) });
        }
        // the output's first (merged) axis split over the threads: rows [o0, o0 + k) are the
        // same walk over [k, rest] with the source offset by o0 * st[0]
        let rows = if rr >= 2 { oshape[0] } else { 1 };
        if n > 0 {
            let row_len = n / rows;
            super::par_rows(ctx, &mut d, rows, row_len, 1, super::COST_MOVE, &|o0, dd| {
                let mut sub = oshape.clone();
                let base = if rr >= 2 {
                    sub[0] = dd.len() / row_len;
                    o0 * st[0]
                } else {
                    0
                };
                for_each_run(&sub, [&st], |o, [off], [inner], len| {
                    let off = base + off;
                    if inner == 1 {
                        dd[o..o + len].copy_from_slice(&src[off..off + len]);
                    } else {
                        for (j, v) in dd[o..o + len].iter_mut().enumerate() {
                            *v = src[off + j * inner];
                        }
                    }
                });
            });
        }
        T::wrap(d)
    });
    Ok(Tensor { shape, data })
}

fn shape_from(t: &Tensor) -> Result<Vec<usize>> {
    t.to_i64_vec()?
        .into_iter()
        .map(|v| usize::try_from(v).map_err(|_| Error::Runtime(format!("negative dimension {v}"))))
        .collect()
}

pub(crate) fn expand(x: &Tensor, shape_t: &Tensor, ctx: &mut Ctx) -> Result<Tensor> {
    let target = shape_from(shape_t)?;
    let shape = broadcast_shapes(&[&x.shape, &target])?;
    let st = bstrides(&x.shape, &shape);
    let n = numel(&shape)?;
    let data = dispatch!(&x.data, T => {
        let src = T::view(&x.data);
        let mut d = T::alloc(ctx.pool, n);
        for_each_run(&shape, [&st], |o, [off], [inner], len| {
            for (j, v) in d[o..o + len].iter_mut().enumerate() {
                *v = src[off + j * inner];
            }
        });
        T::wrap(d)
    });
    Ok(Tensor { shape, data })
}

pub(crate) fn range(start: &Tensor, limit: &Tensor, delta: &Tensor) -> Result<Tensor> {
    match (&start.data, &limit.data, &delta.data) {
        (Data::I64(s), Data::I64(l), Data::I64(d))
            if s.len() == 1 && l.len() == 1 && d.len() == 1 =>
        {
            let (s, l, d) = (s[0], l[0], d[0]);
            if d == 0 {
                return rt("Range delta is zero");
            }
            let span = (l as i128 - s as i128) as f64 / d as f64;
            let n = span.ceil().max(0.0);
            if n > 1e9 {
                return rt("Range is too long");
            }
            let n = n as usize;
            let mut v = Vec::with_capacity(n);
            let mut x = s;
            for _ in 0..n {
                v.push(x);
                x = x.wrapping_add(d);
            }
            Tensor::from_i64(vec![n], v)
        }
        (Data::F32(s), Data::F32(l), Data::F32(d))
            if s.len() == 1 && l.len() == 1 && d.len() == 1 =>
        {
            let (s, l, d) = (s[0], l[0], d[0]);
            if d == 0.0 || !(s.is_finite() && l.is_finite() && d.is_finite()) {
                return rt("Range arguments are not usable");
            }
            let n = ((f64::from(l) - f64::from(s)) / f64::from(d))
                .ceil()
                .max(0.0);
            if n > 1e9 {
                return rt("Range is too long");
            }
            let n = n as usize;
            let mut v = Vec::with_capacity(n);
            let mut x = s;
            for _ in 0..n {
                v.push(x);
                x += d;
            }
            Tensor::from_f32(vec![n], v)
        }
        _ => rt("Range needs three scalars of the same type (int64 or float)"),
    }
}

pub(crate) fn constant_of_shape(shape_t: &Tensor, value: &Tensor) -> Result<Tensor> {
    let shape = shape_from(shape_t)?;
    let n = numel(&shape)?;
    if n > (1 << 31) {
        return rt("ConstantOfShape is too large");
    }
    let data = dispatch!(&value.data, T => {
        let v = T::view(&value.data)[0];
        T::wrap(vec![v; n])
    });
    Ok(Tensor { shape, data })
}

pub(crate) fn pad(
    x: &Tensor,
    pads: &Tensor,
    cval: Option<&Tensor>,
    axes: Option<&Tensor>,
    mode: PadMode,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let rank = x.shape.len();
    let p = pads.to_i64_vec()?;
    let ax: Vec<usize> = match axes {
        Some(a) => a
            .to_i64_vec()?
            .into_iter()
            .map(|v| norm_axis(v, rank))
            .collect::<Result<_>>()?,
        None => (0..rank).collect(),
    };
    if p.len() != 2 * ax.len() {
        return rt("Pad pads have the wrong length");
    }
    let mut before = vec![0i64; rank];
    let mut after = vec![0i64; rank];
    for (i, &a) in ax.iter().enumerate() {
        before[a] = p[i];
        after[a] = p[i + ax.len()];
    }
    let mut shape = Vec::with_capacity(rank);
    for d in 0..rank {
        let s = x.shape[d] as i64 + before[d] + after[d];
        if s < 0 {
            return rt("Pad makes a dimension negative");
        }
        if mode == PadMode::Reflect
            && (before[d] >= x.shape[d] as i64 || after[d] >= x.shape[d] as i64)
            && (before[d] > 0 || after[d] > 0)
        {
            return rt("Pad reflect needs pads smaller than the dimension");
        }
        if mode != PadMode::Constant && x.shape[d] == 0 && s > 0 {
            return rt("Pad of an empty dimension");
        }
        shape.push(s as usize);
    }
    let n = numel(&shape)?;
    let mut ist = vec![1usize; rank];
    for i in (0..rank.saturating_sub(1)).rev() {
        ist[i] = ist[i + 1] * x.shape[i + 1];
    }
    let map = |d: usize, o: usize| -> Option<usize> {
        let len = x.shape[d] as i64;
        let i = o as i64 - before[d];
        if (0..len).contains(&i) {
            return Some(i as usize);
        }
        match mode {
            PadMode::Constant => None,
            PadMode::Edge => Some(i.clamp(0, len - 1) as usize),
            PadMode::Reflect => {
                if len == 1 {
                    return Some(0);
                }
                let period = 2 * (len - 1);
                let mut m = i.rem_euclid(period);
                if m >= len {
                    m = period - m;
                }
                Some(m as usize)
            }
        }
    };
    let data = dispatch!(&x.data, T => {
        let src = T::view(&x.data);
        let fill: T = match cval {
            Some(c) if !c.is_empty() => T::view(&c.data).first().copied().unwrap_or_default(),
            _ => T::default(),
        };
        let mut d = T::alloc_dirty(ctx.pool, n);
        if rank == 0 {
            if let Some(v) = src.first() {
                d[0] = *v;
            }
        } else {
            // Row by row over the last axis: the middle is one copy, the ends map one by one.
            let last = rank - 1;
            let ow = shape[last];
            let iw = x.shape[last];
            let lo = (before[last].max(0) as usize).min(ow);
            let hi = ((before[last] + iw as i64).clamp(0, ow as i64)) as usize;
            let src_lo = (lo as i64 - before[last]) as usize;
            let mut idx = vec![0usize; last];
            for row in d.chunks_mut(ow.max(1)).take(n.checked_div(ow).unwrap_or(0)) {
                let mut off = Some(0usize);
                for k in 0..last {
                    off = match (off, map(k, idx[k])) {
                        (Some(o), Some(i)) => Some(o + i * ist[k]),
                        _ => None,
                    };
                }
                match off {
                    None => row.fill(fill),
                    Some(o) => {
                        if hi > lo {
                            row[lo..hi].copy_from_slice(&src[o + src_lo..o + src_lo + (hi - lo)]);
                        }
                        for j in (0..lo).chain(hi..ow) {
                            row[j] = match map(last, j) {
                                Some(i) => src[o + i],
                                None => fill,
                            };
                        }
                    }
                }
                for k in (0..last).rev() {
                    idx[k] += 1;
                    if idx[k] < shape[k] {
                        break;
                    }
                    idx[k] = 0;
                }
            }
        }
        T::wrap(d)
    });
    Ok(Tensor { shape, data })
}

pub(crate) fn split(
    x: &Tensor,
    sizes: Option<&Tensor>,
    axis: i64,
    num_outputs: Option<i64>,
    nout: usize,
    ctx: &mut Ctx,
) -> Result<Vec<Tensor>> {
    let rank = x.shape.len();
    let axis = norm_axis(axis, rank)?;
    let dim = x.shape[axis];
    let parts: Vec<usize> = match sizes {
        Some(s) => s
            .to_i64_vec()?
            .into_iter()
            .map(|v| usize::try_from(v).map_err(|_| Error::Runtime("negative split".into())))
            .collect::<Result<_>>()?,
        None => {
            let k = num_outputs.map(|v| v as usize).unwrap_or(nout).max(1);
            let each = dim.div_ceil(k);
            (0..k)
                .map(|i| each.min(dim.saturating_sub(i * each)))
                .collect()
        }
    };
    if parts.iter().sum::<usize>() != dim || parts.len() != nout {
        return rt(format!(
            "Split sizes {parts:?} do not fit dimension {dim} into {nout} outputs"
        ));
    }
    let outer: usize = x.shape[..axis].iter().product();
    let inner: usize = x.shape[axis + 1..].iter().product();
    let mut outs = Vec::with_capacity(nout);
    let mut start = 0;
    for &p in &parts {
        let mut shape = x.shape.clone();
        shape[axis] = p;
        let data = dispatch!(&x.data, T => {
            let src = T::view(&x.data);
            let mut d = T::alloc_dirty(ctx.pool, outer * p * inner);
            for b in 0..outer {
                let s = (b * dim + start) * inner;
                d[b * p * inner..(b + 1) * p * inner].copy_from_slice(&src[s..s + p * inner]);
            }
            T::wrap(d)
        });
        outs.push(Tensor { shape, data });
        start += p;
    }
    Ok(outs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_run<R>(f: impl FnOnce(&mut Ctx) -> R) -> R {
        let mut pool = Pool::default();
        let mut ctx = Ctx {
            pool: &mut pool,
            threads: 1,
            workers: &mut crate::workers::Workers::new(1),
        };
        f(&mut ctx)
    }

    fn t64(shape: Vec<usize>, v: Vec<i64>) -> Tensor {
        Tensor::from_i64(shape, v).unwrap()
    }

    #[test]
    fn slice_and_transpose() {
        ctx_run(|ctx| {
            let x = t64(vec![2, 5], (0..10).collect());
            let s = slice(
                &x,
                &t64(vec![1], vec![1]),
                &t64(vec![1], vec![-1]),
                Some(&t64(vec![1], vec![1])),
                None,
                ctx,
            )
            .unwrap();
            assert_eq!(s.shape, vec![2, 3]);
            assert_eq!(s.as_i64().unwrap(), &[1, 2, 3, 6, 7, 8]);
            let s = slice(
                &x,
                &t64(vec![1], vec![-1]),
                &t64(vec![1], vec![i64::MIN]),
                Some(&t64(vec![1], vec![1])),
                Some(&t64(vec![1], vec![-2])),
                ctx,
            )
            .unwrap();
            assert_eq!(s.as_i64().unwrap(), &[4, 2, 0, 9, 7, 5]);
            let t = transpose(&x, Some(&[1, 0]), ctx).unwrap();
            assert_eq!(t.shape, vec![5, 2]);
            assert_eq!(t.as_i64().unwrap(), &[0, 5, 1, 6, 2, 7, 3, 8, 4, 9]);
        });
    }

    #[test]
    fn pad_modes() {
        ctx_run(|ctx| {
            let x = t64(vec![1, 4], vec![1, 2, 3, 4]);
            let p = pad(
                &x,
                &t64(vec![4], vec![0, 2, 0, 3]),
                None,
                None,
                PadMode::Reflect,
                ctx,
            )
            .unwrap();
            assert_eq!(p.as_i64().unwrap(), &[3, 2, 1, 2, 3, 4, 3, 2, 1]);
            let p = pad(
                &x,
                &t64(vec![4], vec![0, 1, 0, 1]),
                Some(&t64(vec![], vec![9])),
                None,
                PadMode::Constant,
                ctx,
            )
            .unwrap();
            assert_eq!(p.as_i64().unwrap(), &[9, 1, 2, 3, 4, 9]);
            let p = pad(
                &x,
                &t64(vec![4], vec![0, 2, 0, 1]),
                None,
                None,
                PadMode::Edge,
                ctx,
            )
            .unwrap();
            assert_eq!(p.as_i64().unwrap(), &[1, 1, 1, 2, 3, 4, 4]);
            assert!(pad(
                &x,
                &t64(vec![4], vec![0, 4, 0, 0]),
                None,
                None,
                PadMode::Reflect,
                ctx
            )
            .is_err());
        });
    }

    #[test]
    fn gather_and_reshape() {
        ctx_run(|ctx| {
            let x = t64(vec![3, 2], vec![1, 2, 3, 4, 5, 6]);
            let g = gather(&x, &t64(vec![2], vec![2, -3]), 0, ctx).unwrap();
            assert_eq!(g.as_i64().unwrap(), &[5, 6, 1, 2]);
            assert!(gather(&x, &t64(vec![1], vec![3]), 0, ctx).is_err());
            let g = gather(&x, &t64(vec![], vec![1]), 1, ctx).unwrap();
            assert_eq!(g.shape, vec![3]);
            assert_eq!(
                reshape_shape(&[2, 3, 4], &t64(vec![2], vec![0, -1]), false).unwrap(),
                vec![2, 12]
            );
            assert!(reshape_shape(&[2, 3], &t64(vec![1], vec![5]), false).is_err());
            assert_eq!(unsqueeze_shape(&[3], &[0, -1]).unwrap(), vec![1, 3, 1]);
        });
    }

    #[test]
    fn transpose_matches_index_reference() {
        let cases: &[(&[usize], &[i64])] = &[
            (&[1, 1001, 128, 1], &[0, 2, 1, 3]),
            (&[1, 1, 7, 5], &[0, 3, 2, 1]),
            (&[2, 3, 4], &[0, 2, 1]),
            (&[2, 3, 4], &[2, 0, 1]),
            (&[3, 1, 4, 5], &[3, 1, 0, 2]),
            (&[5, 6], &[1, 0]),
            (&[2, 3, 4, 5], &[0, 1, 3, 2]),
            (&[1, 1, 1], &[2, 1, 0]),
            (&[4, 0, 3], &[2, 1, 0]),
            (&[], &[]),
        ];
        for &(shape, perm) in cases {
            let n: usize = shape.iter().product();
            let x = Tensor::from_f32(shape.to_vec(), (0..n).map(|i| i as f32).collect()).unwrap();
            let y = ctx_run(|c| transpose(&x, Some(perm), c)).unwrap();
            let oshape: Vec<usize> = perm.iter().map(|&p| shape[p as usize]).collect();
            assert_eq!(y.shape, oshape);
            let Data::F32(yv) = &y.data else { panic!() };
            let rank = shape.len();
            let mut ist = vec![1usize; rank];
            for i in (0..rank.saturating_sub(1)).rev() {
                ist[i] = ist[i + 1] * shape[i + 1];
            }
            for (o, &got) in yv.iter().enumerate() {
                let mut rem = o;
                let mut src = 0;
                for d in (0..rank).rev() {
                    let idx = rem % oshape[d];
                    rem /= oshape[d];
                    src += idx * ist[perm[d] as usize];
                }
                assert_eq!(got, src as f32, "{shape:?} {perm:?} at {o}");
            }
        }
    }
}
