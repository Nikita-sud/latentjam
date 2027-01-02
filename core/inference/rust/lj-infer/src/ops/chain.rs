// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Chains: neighbouring operators that run as one parallel job.
//!
//! Waking a sleeping thread takes about 5 microseconds, as long as a third of a small operator, and
//! a transformer layer has some twenty operators. Most of them work row by row (a dense layer, a
//! residual `Add`, a `LayerNormalization`) or matrix by matrix (attention, head by head), so a
//! thread can take a few rows, or one head, through all of them without meeting the others. The
//! threads meet only where a value depends on the whole tensor: the range of a
//! `DynamicQuantizeLinear`. That leaves five jobs per layer.
//!
//! * [`Rows`]: quantise the input rows, multiply by one or more int8 matrices, then Gelu, `Add` and
//!   `LayerNormalization` as they follow.
//! * [`Attention`]: `Transpose` x3, `MatMul`, `Mul` by a scalar, `Add` of a mask, `Softmax`, `MatMul`,
//!   `Transpose`.
//!
//! Either also finds its output's smallest and largest value where a `DynamicQuantizeLinear` reads
//! it. The values in between live in small per-thread buffers instead of whole tensors. Every
//! operator runs the kernel it runs on its own, on the same operands, so no bit changes, however the
//! rows are cut. [`find`] looks for chains when a model loads; the shapes are checked in every run,
//! and a chain that does not fit them runs operator by operator, as every traced run does.

use std::collections::HashSet;
use std::sync::Mutex;

use super::matmul::{self, IntB, MatKernel};
use super::{elementwise, igemm, mathfn, nn, quant, shape, threads_for, units_per_task};
use super::{BinOp, Ctx, Op, COST_DIV, COST_MOVE, COST_POLY, FLOAT_WORK_PER_THREAD};
use super::{INT_PER_COST, SPLIT_ALIGN};
use crate::contraction::Rounding;
use crate::model::Node;
use crate::tensor::{Data, Tensor};

/// Rows a [`Rows`] chain takes through all its steps at a time: whole int8 panels, few enough for
/// the values in between to stay in the nearest caches.
const BLOCK: usize = 2 * SPLIT_ALIGN;

/// A chain in the node list: nodes `first .. first + len`.
#[derive(Debug, Clone)]
pub(crate) struct Chain {
    pub first: usize,
    pub len: usize,
    kind: Kind,
    /// The value whose range is wanted: what a `DynamicQuantizeLinear` reads, the chain's output
    /// itself or a `Reshape` of it.
    range_of: Option<usize>,
}

#[derive(Debug, Clone)]
enum Kind {
    Rows(Rows),
    Attention(Attention),
}

/// Positions are relative to the chain's first node.
#[derive(Debug, Clone)]
struct Rows {
    /// The value the rows come from. With `dense`, the float input of the `DynamicQuantizeLinear`
    /// in front, whose quantised output is made here, row by row; else the first step's running
    /// value.
    input: usize,
    /// How many `MatMulIntegerToFloat` nodes read the quantised rows (0: the chain starts with a
    /// float operator). Only a single one has steps after it.
    dense: usize,
    /// Per following node, which of its inputs is the running value.
    steps: Vec<usize>,
}

#[derive(Debug, Clone)]
struct Attention {
    /// Values: query, key and value as `[batch, length, heads, depth]`.
    q: usize,
    k: usize,
    v: usize,
    /// Scalar factor and mask: the value, and whether it is the operator's first operand.
    scale: Option<(usize, bool)>,
    mask: Option<(usize, bool)>,
}

/// What a chain produced: its outputs, and the range of the last one if it was wanted.
pub(crate) struct Done {
    pub outputs: Vec<(usize, Tensor)>,
    pub range: Option<(usize, (f32, f32))>,
}

fn f32s(t: Option<&Tensor>) -> Option<&[f32]> {
    match t.map(|t| &t.data) {
        Some(Data::F32(v)) => Some(v),
        _ => None,
    }
}

fn take<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The buffers of the threads inside a job: a task takes a set and puts it back.
struct Scratch<S>(Mutex<Vec<S>>);

impl<S> Scratch<S> {
    fn with(&self, f: impl FnOnce(&mut S)) {
        // there is one set per thread, so the list is never empty
        let s = take(&self.0).pop();
        if let Some(mut s) = s {
            f(&mut s);
            take(&self.0).push(s);
        } else {
            unreachable!("more threads than buffers");
        }
    }

    fn into_inner(self) -> Vec<S> {
        self.0.into_inner().unwrap_or_else(|e| e.into_inner())
    }
}

struct RowsScratch {
    q: Vec<u8>,
    packed: Vec<i8>,
    acc: Vec<i32>,
    a: Vec<f32>,
    b: Vec<f32>,
}

struct HeadScratch {
    rows: Vec<f32>,
    kt: Vec<f32>,
    scores: Vec<f32>,
    tmp: Vec<f32>,
    out: Vec<f32>,
    panels: matmul::Panels,
}

struct Dense<'a> {
    ib: &'a IntB,
    scale: f32,
    bias: Option<&'a [f32]>,
    epilogue: Rounding,
}

enum Step<'a> {
    Gelu,
    /// The other operand, whose rows repeat if there are fewer of them, and whether the running
    /// value is the first one.
    Add(&'a [f32], bool),
    LayerNorm(nn::RowNorm<'a>),
}

impl Chain {
    /// Runs the chain. `None`: the shapes or types of this run do not fit it, nothing was done.
    /// `get` gives a value, `quantized` the scale and zero point of the input in front.
    pub(crate) fn run<'a>(
        &self,
        nodes: &'a [Node],
        get: &dyn Fn(usize) -> Option<&'a Tensor>,
        ctx: &mut Ctx,
    ) -> Option<Done> {
        #[cfg(test)]
        if tests::REFUSE.with(|r| r.get()) {
            return None;
        }
        let nodes = &nodes[self.first..self.first + self.len];
        let done = match &self.kind {
            Kind::Rows(r) => r.run(nodes, get, self.range_of, ctx),
            Kind::Attention(a) => a.run(nodes, get, self.range_of, ctx),
        };
        #[cfg(test)]
        tests::RAN.with(|r| r.set(r.get() + usize::from(done.is_some())));
        done
    }
}

impl Rows {
    fn run<'a>(
        &self,
        nodes: &'a [Node],
        get: &dyn Fn(usize) -> Option<&'a Tensor>,
        range_of: Option<usize>,
        ctx: &mut Ctx,
    ) -> Option<Done> {
        let input = |n: &Node, i: usize| n.inputs.get(i).copied().flatten().and_then(get);
        let scalar = |t: Option<&Tensor>| f32s(t).filter(|v| v.len() == 1).map(|v| v[0]);
        let xt = get(self.input)?;
        let x = f32s(Some(xt))?;
        let k = *xt.shape.last()?;
        if x.is_empty() {
            return None;
        }
        let m = x.len() / k;
        // the dense layers
        let mut dense = Vec::with_capacity(self.dense);
        let mut params = (1.0f32, 0u8);
        let mut work = 0usize;
        for n in &nodes[..self.dense] {
            let Op::MatMulIntegerToFloat {
                has_bias,
                prepared: Some(ib),
                epilogue,
            } = &n.op
            else {
                return None;
            };
            let bias = if *has_bias {
                Some(f32s(input(n, 5))?)
            } else {
                None
            };
            if ib.k() != k || ib.n() == 0 || bias.is_some_and(|b| b.len() != ib.n()) {
                return None;
            }
            dense.push(Dense {
                ib,
                scale: scalar(input(n, 4))?,
                bias,
                epilogue: *epilogue,
            });
            work += m * k * ib.n() / INT_PER_COST + m * ib.n() * COST_MOVE;
        }
        if let Some(d) = dense.first() {
            params = self.params(nodes, get)?;
            work += x.len() * COST_DIV;
            // one packed copy of the rows serves every layer
            if dense.iter().any(|o| !o.ib.same_packing(d.ib)) {
                return None;
            }
        }
        let width = dense.first().map_or(k, |d| d.ib.n());
        let widest = dense.iter().map(|d| d.ib.n()).max().unwrap_or(k);
        // the steps after them
        let mut steps = Vec::with_capacity(self.steps.len());
        let mut shape = xt.shape.clone();
        *shape.last_mut()? = width;
        for (n, &at) in nodes[self.dense..].iter().zip(&self.steps) {
            let cost;
            steps.push(match &n.op {
                Op::Gelu => {
                    cost = COST_POLY;
                    Step::Gelu
                }
                Op::Binary(BinOp::Add) => {
                    cost = COST_MOVE;
                    let o = input(n, 1 - at)?;
                    // the same shape, or the last axes of it
                    let ones = o.shape.iter().take_while(|&&d| d == 1).count();
                    let own = &o.shape[ones.min(o.shape.len().saturating_sub(1))..];
                    if o.shape != shape
                        && (o.shape.len() > shape.len()
                            || own.last() != Some(&width)
                            || !shape.ends_with(own))
                    {
                        return None;
                    }
                    Step::Add(f32s(Some(o))?, at == 0)
                }
                Op::LayerNorm {
                    axis,
                    epsilon,
                    squares,
                } => {
                    cost = COST_DIV;
                    if *axis != -1 && *axis != shape.len() as i64 - 1 {
                        return None;
                    }
                    let bias = match n.inputs.get(2).copied().flatten() {
                        Some(v) => Some(f32s(get(v))?),
                        None => None,
                    };
                    let scale = f32s(input(n, 1))?;
                    if scale.len() != width || bias.is_some_and(|b| b.len() != width) {
                        return None;
                    }
                    Step::LayerNorm(nn::RowNorm {
                        scale,
                        bias,
                        eps: *epsilon,
                        squares: *squares,
                    })
                }
                _ => return None,
            });
            work += m * width * cost;
        }
        if range_of.is_some() {
            work += m * width * COST_MOVE;
        }

        let units = m.div_ceil(SPLIT_ALIGN);
        let t = threads_for(
            ctx.threads,
            units,
            super::split_work(work),
            FLOAT_WORK_PER_THREAD,
        );
        let per = if t <= 1 {
            m
        } else {
            units_per_task(units, t) * SPLIT_ALIGN
        };
        let tasks = m.div_ceil(per);
        let block = BLOCK.min(m);
        let scratch: Vec<RowsScratch> = (0..t.min(tasks))
            .map(|_| {
                let packed = dense
                    .first()
                    .map_or(0, |d| igemm::a_len(block, d.ib.packed_k()));
                let between = if steps.is_empty() { 0 } else { block * width };
                RowsScratch {
                    q: ctx
                        .pool
                        .u8_dirty(if dense.is_empty() { 0 } else { block * k }),
                    packed: ctx.pool.i8_dirty(packed),
                    acc: ctx
                        .pool
                        .i32_dirty(if dense.is_empty() { 0 } else { block * widest }),
                    a: ctx.pool.f32_dirty(between),
                    b: ctx
                        .pool
                        .f32_dirty(if steps.len() < 2 { 0 } else { between }),
                }
            })
            .collect();
        let scratch = Scratch(Mutex::new(scratch));
        let widths: Vec<usize> = if dense.is_empty() {
            vec![width]
        } else {
            dense.iter().map(|d| d.ib.n()).collect()
        };
        let mut outs: Vec<Vec<f32>> = widths.iter().map(|&n| ctx.pool.f32_dirty(m * n)).collect();
        let mut ranges = vec![quant::NO_RANGE; tasks];
        {
            let parts: Vec<_> = outs
                .iter_mut()
                .zip(&widths)
                .map(|(o, &n)| crate::workers::chunks(o, per * n))
                .collect();
            let ranges = crate::workers::chunks(&mut ranges, 1);
            let (scale, zp) = params;
            let off = 128 - i32::from(zp);
            ctx.workers.run(t, tasks, &|ti| {
                scratch.with(|s| {
                    let mut dst: Vec<_> = parts.iter().map(|p| take(&p[ti])).collect();
                    let (r0, r1) = (ti * per, m.min((ti + 1) * per));
                    let mut range = quant::NO_RANGE;
                    for b0 in (r0..r1).step_by(block) {
                        let r = block.min(r1 - b0);
                        let rows = &x[b0 * k..(b0 + r) * k];
                        if let Some(d) = dense.first() {
                            let q = &mut s.q[..r * k];
                            quant::quantize_u8(rows, scale, zp, q);
                            d.ib.pack_rows(q, r, &mut s.packed);
                        }
                        for (d, o) in dense.iter().zip(dst.iter_mut()) {
                            let n = d.ib.n();
                            let acc = &mut s.acc[..r * n];
                            d.ib.multiply_rows(&s.packed, r, off, acc);
                            let to = if steps.is_empty() {
                                &mut o[(b0 - r0) * n..(b0 - r0 + r) * n]
                            } else {
                                &mut s.a[..r * n]
                            };
                            matmul::scale_rows(acc, n, d.scale, d.bias, d.epilogue, to);
                        }
                        let o = &mut dst[0][(b0 - r0) * width..(b0 - r0 + r) * width];
                        for (i, step) in steps.iter().enumerate() {
                            let from = if i == 0 && dense.is_empty() {
                                rows
                            } else {
                                &s.a[..r * width]
                            };
                            let last = i + 1 == steps.len();
                            let to = if last { &mut *o } else { &mut s.b[..r * width] };
                            match step {
                                Step::Gelu => nn::gelu_slice(from, to),
                                Step::Add(other, first) => {
                                    // up to where the other operand's rows start again
                                    let mut i = 0;
                                    while i < from.len() {
                                        let j = (b0 * width + i) % other.len();
                                        let l = (from.len() - i).min(other.len() - j);
                                        let (x, y) = (&from[i..i + l], &other[j..j + l]);
                                        let (x, y) = if *first { (x, y) } else { (y, x) };
                                        let to = &mut to[i..i + l];
                                        elementwise::f32_run(BinOp::Add, x, false, y, false, to);
                                        i += l;
                                    }
                                }
                                Step::LayerNorm(ln) => ln.rows(from, to),
                            }
                            if !last {
                                std::mem::swap(&mut s.a, &mut s.b);
                            }
                        }
                        if range_of.is_some() {
                            range = quant::combine_min_max(&[range, quant::min_max(o)]);
                        }
                    }
                    take(&ranges[ti])[0] = range;
                })
            });
        }
        for s in scratch.into_inner() {
            ctx.pool.recycle(Data::U8(s.q));
            ctx.pool.recycle(Data::I8(s.packed));
            ctx.pool.recycle(Data::I32(s.acc));
            ctx.pool.recycle(Data::F32(s.a));
            ctx.pool.recycle(Data::F32(s.b));
        }
        // each dense layer's own output, or the last step's
        let ends = if steps.is_empty() {
            nodes
        } else {
            &nodes[nodes.len() - 1..]
        };
        let mut outputs = Vec::with_capacity(outs.len());
        for ((node, o), n) in ends.iter().zip(outs).zip(widths) {
            let mut shape = shape.clone();
            *shape.last_mut()? = n;
            let data = Data::F32(o);
            outputs.push(((*node.outputs.first()?)?, Tensor { shape, data }));
        }
        Some(Done {
            outputs,
            range: range_of.map(|v| (v, quant::combine_min_max(&ranges))),
        })
    }

    /// Scale and zero point of the quantised input, from its `DynamicQuantizeLinear`: the zero
    /// point is an input of every dense layer, the scale one of the values the chain holds.
    fn params<'a>(
        &self,
        nodes: &'a [Node],
        get: &dyn Fn(usize) -> Option<&'a Tensor>,
    ) -> Option<(f32, u8)> {
        let zp = |n: &Node| {
            let z = n.inputs.get(2).copied().flatten().and_then(get)?;
            match &z.data {
                Data::U8(z) if z.len() == 1 => Some(z[0]),
                _ => None,
            }
        };
        let z = zp(nodes.first()?)?;
        if nodes[..self.dense].iter().any(|n| zp(n) != Some(z)) {
            return None;
        }
        let s = f32s(nodes.first()?.holds.get(1).copied().and_then(get))?;
        Some((*s.first()?, z))
    }
}

/// The output of an attention job: each head writes its own slices of every row.
struct Heads(*mut f32);
// SAFETY: a pointer to a buffer of `f32`s the job borrows mutably; the tasks write disjoint parts
// (see `Attention::run`).
unsafe impl Sync for Heads {}

impl Attention {
    fn run<'a>(
        &self,
        nodes: &'a [Node],
        get: &dyn Fn(usize) -> Option<&'a Tensor>,
        range_of: Option<usize>,
        ctx: &mut Ctx,
    ) -> Option<Done> {
        let (qt, kt, vt) = (get(self.q)?, get(self.k)?, get(self.v)?);
        let (q, k, v) = (f32s(Some(qt))?, f32s(Some(kt))?, f32s(Some(vt))?);
        let &[batch, m, heads, depth] = &qt.shape[..] else {
            return None;
        };
        let &[kb, n, kh, kd] = &kt.shape[..] else {
            return None;
        };
        // (a single matrix goes another way in MatMul; the results are the same, but there is
        // nothing to share out either)
        if q.is_empty()
            || n == 0
            || batch * heads < 2
            || (kb, kh, kd) != (batch, heads, depth)
            || vt.shape != kt.shape
        {
            return None;
        }
        let scale = match self.scale {
            Some((v, first)) => {
                let t = get(v)?;
                match f32s(Some(t))? {
                    // (one of a higher rank would give the scores that rank)
                    &[s] if t.shape.len() <= 4 => Some((s, first)),
                    _ => return None,
                }
            }
            None => None,
        };
        // [batch or 1, heads or 1, m, n]
        let mask = match self.mask {
            Some((v, first)) => {
                let t = get(v)?;
                let &[b, h, r, c] = &t.shape[..] else {
                    return None;
                };
                if (r, c) != (m, n) || (b != 1 && b != batch) || (h != 1 && h != heads) {
                    return None;
                }
                Some((f32s(Some(t))?, b, h, first))
            }
            None => None,
        };
        let units = batch * heads;
        let first = MatKernel::new(m, n, depth);
        let second = MatKernel::new(m, depth, n);
        let work = units
            * (2 * m * n * depth
                + m * n * (COST_POLY + 2 * COST_MOVE)
                + (m + 2 * n) * depth * COST_MOVE);
        let t = threads_for(
            ctx.threads,
            units,
            super::split_work(work),
            FLOAT_WORK_PER_THREAD,
        );
        let per = if t <= 1 {
            units
        } else {
            units_per_task(units, t)
        };
        let tasks = units.div_ceil(per);
        let scratch: Vec<HeadScratch> = (0..t.min(tasks))
            .map(|_| HeadScratch {
                rows: ctx.pool.f32_dirty(n * depth),
                kt: ctx.pool.f32_dirty(n * depth),
                scores: ctx.pool.f32_dirty(m * n),
                tmp: ctx.pool.f32_dirty(m * n),
                out: ctx.pool.f32_dirty(m * depth),
                panels: matmul::Panels::default(),
            })
            .collect();
        let scratch = Scratch(Mutex::new(scratch));
        let stride = heads * depth;
        let mut out = ctx.pool.f32_dirty(q.len());
        assert_eq!(out.len(), batch * m * stride);
        let mut ranges = vec![quant::NO_RANGE; tasks];
        {
            let to = &Heads(out.as_mut_ptr());
            let ranges = crate::workers::chunks(&mut ranges, 1);
            ctx.workers.run(t, tasks, &|ti| {
                scratch.with(|s| {
                    let mut range = quant::NO_RANGE;
                    for u in ti * per..units.min((ti + 1) * per) {
                        let (b, h) = (u / heads, u % heads);
                        // row `r` of this head in a [batch, len, heads, depth] tensor
                        let at = |len: usize, r: usize| ((b * len + r) * heads + h) * depth;
                        let gather = |src: &[f32], rows: &mut [f32]| {
                            for (r, d) in rows.chunks_exact_mut(depth).enumerate() {
                                d.copy_from_slice(&src[at(n, r)..at(n, r) + depth]);
                            }
                        };
                        gather(k, &mut s.rows);
                        shape::transpose_tiles(&s.rows, n, depth, &mut s.kt);
                        first.run(&q[at(m, 0)..], stride, &s.kt, &mut s.scores, &mut s.panels);
                        if let Some((f, front)) = scale {
                            let f = [f];
                            let (x, y) = (&s.scores[..], &f[..]);
                            let (x, y) = if front { (y, x) } else { (x, y) };
                            elementwise::f32_run(BinOp::Mul, x, front, y, !front, &mut s.tmp);
                            std::mem::swap(&mut s.scores, &mut s.tmp);
                        }
                        if let Some((mask, mb, mh, front)) = mask {
                            let i = (b % mb * mh + h % mh) * m * n;
                            let (x, y) = (&s.scores[..], &mask[i..i + m * n]);
                            let (x, y) = if front { (y, x) } else { (x, y) };
                            elementwise::f32_run(BinOp::Add, x, false, y, false, &mut s.tmp);
                            std::mem::swap(&mut s.scores, &mut s.tmp);
                        }
                        for row in s.scores.chunks_exact_mut(n) {
                            mathfn::softmax_row(row);
                        }
                        gather(v, &mut s.rows);
                        second.run(&s.scores, n, &s.rows, &mut s.out, &mut s.panels);
                        for (r, row) in s.out.chunks_exact(depth).enumerate() {
                            // SAFETY: `at(m, r) + depth <= batch * m * heads * depth`, the length
                            // of `out` (asserted above), which outlives the job. Each unit (b, h)
                            // belongs to one task, and (b, r, h) names one slice of `depth`
                            // elements, so no two tasks write the same element.
                            unsafe {
                                let d = to.0.add(at(m, r));
                                std::ptr::copy_nonoverlapping(row.as_ptr(), d, depth);
                            }
                        }
                        if range_of.is_some() {
                            range = quant::combine_min_max(&[range, quant::min_max(&s.out)]);
                        }
                    }
                    take(&ranges[ti])[0] = range;
                })
            });
        }
        for s in scratch.into_inner() {
            for v in [s.rows, s.kt, s.scores, s.tmp, s.out] {
                ctx.pool.recycle(Data::F32(v));
            }
        }
        let value = (*nodes.last()?.outputs.first()?)?;
        let shape = qt.shape.clone();
        let data = Data::F32(out);
        Some(Done {
            outputs: vec![(value, Tensor { shape, data })],
            range: range_of.map(|v| (v, quant::combine_min_max(&ranges))),
        })
    }
}

// ---------------------------------------------------------------- finding chains at load

/// The graph as the search sees it.
struct Graph<'a> {
    nodes: &'a [Node],
    /// Is the value a graph output?
    output: Vec<bool>,
}

impl Graph<'_> {
    fn readers(&self, v: usize) -> Vec<usize> {
        (0..self.nodes.len())
            .filter(|&i| self.nodes[i].inputs.contains(&Some(v)))
            .collect()
    }

    /// The only output of node `i`, when exactly one node reads it, once, and the graph does not.
    fn next(&self, i: usize) -> Option<usize> {
        let v = self.out(i)?;
        match self.readers(v)[..] {
            [r] if !self.output[v] && !self.nodes[r].shape_only => {
                let once = self.nodes[r].inputs.iter().filter(|x| **x == Some(v));
                (once.count() == 1).then_some(r)
            }
            _ => None,
        }
    }

    fn out(&self, i: usize) -> Option<usize> {
        self.nodes[i].outputs.first().copied().flatten()
    }

    fn maker(&self, v: usize) -> Option<usize> {
        self.nodes.iter().position(|n| n.outputs.contains(&Some(v)))
    }

    /// Which input of node `r` the value `v` is.
    fn slot(&self, r: usize, v: usize) -> Option<usize> {
        self.nodes[r].inputs.iter().position(|x| *x == Some(v))
    }

    /// The steps after node `i`: single readers that work row by row.
    fn steps(&self, i: usize, members: &mut Vec<usize>) -> Vec<usize> {
        let mut steps = Vec::new();
        let mut at = i;
        while let (Some(r), Some(v)) = (self.next(at), self.out(at)) {
            let fits = match (&self.nodes[r].op, self.slot(r, v)) {
                (Op::Gelu | Op::LayerNorm { .. }, Some(0)) => Some(0),
                (Op::Binary(BinOp::Add), s) => s,
                _ => None,
            };
            let (Some(s), None) = (fits, self.nodes[r].chain) else {
                break;
            };
            steps.push(s);
            members.push(r);
            at = r;
        }
        steps
    }

    /// What a `DynamicQuantizeLinear` reads of the value `v`: itself, or its one `Reshape`.
    fn range_of(&self, v: usize) -> Option<usize> {
        let quantized = |v: usize| {
            let dq = |&r: &usize| matches!(self.nodes[r].op, Op::DynamicQuantizeLinear);
            self.readers(v).iter().any(dq)
        };
        if quantized(v) {
            return Some(v);
        }
        self.readers(v).into_iter().find_map(|r| {
            let w = self.out(r)?;
            let view = matches!(self.nodes[r].op, Op::Reshape { .. }) && self.slot(r, v) == Some(0);
            (view && quantized(w)).then_some(w)
        })
    }

    /// The dense layers behind the `DynamicQuantizeLinear` node `i`, and the steps after them.
    fn dense(&self, i: usize) -> Option<(Vec<usize>, Kind)> {
        let node = &self.nodes[i];
        if !matches!(node.op, Op::DynamicQuantizeLinear) {
            return None;
        }
        let x = node.inputs.first().copied().flatten()?;
        let &[Some(q), Some(_), Some(z)] = &node.outputs[..] else {
            return None;
        };
        let mut members = self.readers(q);
        let fits = |&r: &usize| {
            let n = &self.nodes[r];
            let prepared = matches!(
                n.op,
                Op::MatMulIntegerToFloat {
                    prepared: Some(_),
                    ..
                }
            );
            prepared
                && n.chain.is_none()
                && n.inputs.iter().filter(|x| **x == Some(q)).count() == 1
                && n.inputs[0] == Some(q)
                && n.inputs.get(2) == Some(&Some(z))
                && self.out(r).is_some()
        };
        if self.output[q] || members.is_empty() || !members.iter().all(fits) {
            return None;
        }
        let dense = members.len();
        let steps = if dense == 1 {
            self.steps(members[0], &mut members)
        } else {
            Vec::new()
        };
        let rows = Rows {
            input: x,
            dense,
            steps,
        };
        Some((members, Kind::Rows(rows)))
    }

    /// Two or more float steps from node `i` on.
    fn float(&self, i: usize) -> Option<(Vec<usize>, Kind)> {
        let node = &self.nodes[i];
        if !matches!(node.op, Op::Binary(BinOp::Add)) {
            return None;
        }
        let input = node.inputs.first().copied().flatten()?;
        let mut members = vec![i];
        let mut steps = vec![0];
        steps.extend(self.steps(i, &mut members));
        // only chains that end in a normalisation: plain sums are elsewhere integers or shapes
        let norm = matches!(self.nodes[*members.last()?].op, Op::LayerNorm { .. });
        let rows = Rows {
            input,
            dense: 0,
            steps,
        };
        (members.len() > 1 && norm).then_some((members, Kind::Rows(rows)))
    }

    /// The attention whose first `MatMul` is node `i`.
    fn attention(&self, i: usize) -> Option<(Vec<usize>, Kind)> {
        let plain = |r: usize| {
            matches!(
                self.nodes[r].op,
                Op::MatMul { alpha, trans_a: false, trans_b: false, packed_b: false, .. }
                    if alpha == 1.0
            )
        };
        // a Transpose with this permutation that only node `r` reads
        let transposed = |r: usize, input: usize, want: [i64; 4]| {
            let t = self.maker(self.nodes[r].inputs.get(input).copied().flatten()?)?;
            let perm =
                matches!(&self.nodes[t].op, Op::Transpose { perm: Some(p) } if p[..] == want);
            let x = self.nodes[t].inputs.first().copied().flatten()?;
            (perm && self.next(t) == Some(r)).then_some((t, x))
        };
        if !plain(i) {
            return None;
        }
        let (tq, q) = transposed(i, 0, [0, 2, 1, 3])?;
        let (tk, k) = transposed(i, 1, [0, 2, 3, 1])?;
        let mut members = vec![tq, tk, i];
        let mut at = i;
        // Mul by a scalar, then Add of a mask, each if it is there
        let mut operand = |op: BinOp| {
            let r = self.next(at)?;
            if !matches!(self.nodes[r].op, Op::Binary(b) if b == op) {
                return None;
            }
            let other = 1 - self.slot(r, self.out(at)?)?;
            let v = self.nodes[r].inputs[other]?;
            members.push(r);
            at = r;
            Some((v, other == 0))
        };
        let scale = operand(BinOp::Mul);
        let mask = operand(BinOp::Add);
        let softmax = self.next(at)?;
        if !matches!(self.nodes[softmax].op, Op::Softmax { axis: -1 | 3 }) {
            return None;
        }
        let second = self.next(softmax)?;
        if !plain(second) || self.slot(second, self.out(softmax)?) != Some(0) {
            return None;
        }
        let (tv, v) = transposed(second, 1, [0, 2, 1, 3])?;
        let back = self.next(second)?;
        if !matches!(&self.nodes[back].op, Op::Transpose { perm: Some(p) } if p[..] == [0, 2, 1, 3])
        {
            return None;
        }
        members.extend([tv, softmax, second, back]);
        let kind = Kind::Attention(Attention {
            q,
            k,
            v,
            scale,
            mask,
        });
        Some((members, kind))
    }
}

/// Finds the chains of a graph and moves each one's nodes next to each other (the order stays
/// topological). Marks the `DynamicQuantizeLinear` nodes whose quantised output a chain makes
/// itself, and the values such a chain reads besides its nodes' inputs.
pub(crate) fn find(nodes: &mut Vec<Node>, values: usize, outputs: &[usize]) -> Vec<Chain> {
    let mut output = vec![false; values];
    for &v in outputs {
        output[v] = true;
    }
    let mut kinds: Vec<(Kind, Option<usize>)> = Vec::new();
    // by name of the first output: positions change as nodes move
    let seeds: Vec<usize> = nodes
        .iter()
        .filter_map(|n| n.outputs.first().copied().flatten())
        .collect();
    for seed in seeds {
        let g = Graph {
            nodes,
            output: std::mem::take(&mut output),
        };
        let found = g.maker(seed).and_then(|i| {
            if g.nodes[i].chain.is_some() || g.nodes[i].shape_only {
                return None;
            }
            let (members, kind) = g
                .dense(i)
                .or_else(|| g.attention(i))
                .or_else(|| g.float(i))?;
            if members
                .iter()
                .any(|&m| g.nodes[m].chain.is_some() || g.nodes[m].shape_only)
            {
                return None;
            }
            let wide = matches!(&kind, Kind::Rows(r) if r.dense > 1);
            let range_of = members
                .iter()
                .copied()
                .max()
                .filter(|_| !wide)
                .and_then(|last| g.out(last))
                .and_then(|v| g.range_of(v));
            Some((i, members, kind, range_of))
        });
        output = g.output;
        let Some((seed, mut members, kind, range_of)) = found else {
            continue;
        };
        members.sort_unstable();
        let id = kinds.len();
        // what a dense chain needs of the `DynamicQuantizeLinear` in front: its input and scale
        let front = matches!(&kind, Kind::Rows(r) if r.dense > 0).then_some(seed);
        let holds: Vec<usize> = front.map_or(Vec::new(), |i| {
            let n = &nodes[i];
            n.inputs[..1]
                .iter()
                .chain(&n.outputs[1..2])
                .flatten()
                .copied()
                .collect()
        });
        if !gather(nodes, &members, id) {
            continue;
        }
        for n in nodes.iter_mut().filter(|n| n.chain == Some(id)) {
            n.holds = holds.clone();
        }
        if let Some(i) = front {
            // (it stands before all its readers, so nothing has moved it)
            nodes[i].defers = true;
        }
        kinds.push((kind, range_of));
    }
    let mut chains: Vec<Chain> = kinds
        .into_iter()
        .enumerate()
        .filter_map(|(id, (kind, range_of))| {
            let first = nodes.iter().position(|n| n.chain == Some(id))?;
            Some(Chain {
                first,
                len: nodes.iter().filter(|n| n.chain == Some(id)).count(),
                kind,
                range_of,
            })
        })
        .collect();
    // in the order they run, which is not always the order they were found in
    chains.sort_unstable_by_key(|c| c.first);
    chains
}

/// Moves `members` (ascending) next to each other as chain `id`: the nodes between them that need
/// one of them go behind, the others in front. False, and nothing changed, if a member needs a
/// node that would have to go behind. Other chains move as a whole.
fn gather(nodes: &mut Vec<Node>, members: &[usize], id: usize) -> bool {
    let (Some(&lo), Some(&hi)) = (members.first(), members.last()) else {
        return false;
    };
    let mut late: HashSet<usize> = HashSet::new();
    let mut behind_values: HashSet<usize> = HashSet::new();
    let (mut front, mut behind) = (Vec::new(), Vec::new());
    let mut i = lo;
    while i <= hi {
        let mut end = i + 1;
        if members.contains(&i) {
            if nodes[i]
                .inputs
                .iter()
                .flatten()
                .any(|v| behind_values.contains(v))
            {
                return false;
            }
            late.extend(nodes[i].outputs.iter().flatten());
        } else {
            while nodes[i].chain.is_some()
                && end < nodes.len()
                && nodes[end].chain == nodes[i].chain
            {
                end += 1;
            }
            let group = &nodes[i..end];
            let needs = |n: &Node| {
                let mut reads = n.inputs.iter().flatten().chain(&n.holds);
                reads.any(|v| late.contains(v) || behind_values.contains(v))
            };
            if group.iter().any(needs) {
                behind.extend(i..end);
                behind_values.extend(group.iter().flat_map(|n| n.outputs.iter().flatten()));
            } else {
                front.extend(i..end);
            }
        }
        i = end;
    }
    // (a chain that starts inside the range may end behind it)
    let end = i;
    let order: Vec<usize> = front
        .into_iter()
        .chain(members.iter().copied())
        .chain(behind)
        .collect();
    debug_assert_eq!(order.len(), end - lo);
    let mut old: Vec<Option<Node>> = nodes.drain(lo..end).map(Some).collect();
    let moved: Vec<Node> = order
        .iter()
        .filter_map(|&o| {
            let mut n = old[o - lo].take()?;
            if members.contains(&o) {
                n.chain = Some(id);
            }
            Some(n)
        })
        .collect();
    nodes.splice(lo..lo, moved);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Contraction, Model, Options, Session, TensorView};
    use std::cell::Cell;

    thread_local! {
        /// No chain runs: every one falls back to its operators.
        pub(super) static REFUSE: Cell<bool> = const { Cell::new(false) };
        /// How many chains ran.
        pub(super) static RAN: Cell<usize> = const { Cell::new(0) };
    }

    fn shipped(name: &str, c: Contraction) -> Model {
        let dir = std::env::var_os("LJ_INFER_MODELS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../../androidApp/src/main/assets/ml")
            });
        Model::load_with(dir.join(format!("{name}.onnx")), c).expect("shipped model")
    }

    fn bits(o: &[(String, Tensor)]) -> Vec<(String, Vec<usize>, Vec<u32>)> {
        o.iter()
            .map(|(n, t)| {
                let v = f32s(Some(t)).expect("float output");
                let v = v.iter().map(|x| x.to_bits()).collect();
                (n.clone(), t.shape.clone(), v)
            })
            .collect()
    }

    /// Three layers of five jobs, the embeddings' sums and the projection; the other two models
    /// have none.
    #[test]
    fn the_text_encoder_is_all_chains() {
        let text = shipped("text_encoder", Contraction::Clang);
        assert_eq!(text.chains.len(), 17);
        for c in &text.chains {
            let own = text.nodes[c.first].chain;
            assert!(own.is_some());
            for (i, n) in text.nodes.iter().enumerate() {
                let inside = (c.first..c.first + c.len).contains(&i);
                assert_eq!(n.chain == own, inside, "{}", n.name);
            }
        }
        // still in topological order
        let mut made: HashSet<usize> = HashSet::new();
        made.extend(text.inputs.iter().map(|(v, _)| *v));
        for n in &text.nodes {
            for v in n.inputs.iter().flatten() {
                assert!(made.contains(v) || text.consts[*v].is_some(), "{}", n.name);
            }
            made.extend(n.outputs.iter().flatten());
        }
        for other in ["mnv4_audio", "universal_semantic_head"] {
            assert!(shipped(other, Contraction::Clang).chains.is_empty());
        }
    }

    /// The chains, the operators one by one (a traced run), and chains that all fall back give the
    /// same bits, at every thread count, for lengths on and off the kernels' block sizes.
    #[test]
    fn chains_change_no_bit() {
        for c in [Contraction::Clang, Contraction::Gcc] {
            let m = shipped("text_encoder", c);
            for (batch, len) in [
                (1usize, 1usize),
                (1, 7),
                (1, 48),
                (2, 5),
                (3, 33),
                (5, 16),
                (16, 48),
            ] {
                let shape = [batch, len];
                let n = batch * len;
                let ids: Vec<i64> = (0..n).map(|i| 5 + (i as i64 * 7919) % 2000).collect();
                // padding of a different length in every row
                let mask: Vec<i64> = (0..n)
                    .map(|i| i64::from(i % len <= len - 1 - (i / len) % len.div_ceil(2)))
                    .collect();
                let types = vec![0i64; n];
                let inputs = [
                    ("input_ids", TensorView::i64(&shape, &ids)),
                    ("attention_mask", TensorView::i64(&shape, &mask)),
                    ("token_type_ids", TensorView::i64(&shape, &types)),
                ];
                let mut plain = Session::new(&m, Options { threads: 1 });
                let want = bits(&plain.run_traced(&inputs, &mut |_| {}).expect("traced"));
                for threads in [1, 2, 3, 4, 8] {
                    let what = format!("{c:?} {batch}x{len} at {threads} threads");
                    let mut s = Session::new(&m, Options { threads });
                    super::super::FORCE_SPLIT.with(|f| f.set(true));
                    // twice: the second run reuses buffers and the shape cache
                    for _ in 0..2 {
                        RAN.with(|r| r.set(0));
                        assert!(bits(&s.run(&inputs).expect("run")) == want, "{what}");
                        assert_eq!(RAN.with(|r| r.get()), m.chains.len(), "{what}");
                    }
                    REFUSE.with(|r| r.set(true));
                    let got = bits(&s.run(&inputs).expect("run"));
                    REFUSE.with(|r| r.set(false));
                    super::super::FORCE_SPLIT.with(|f| f.set(false));
                    assert!(got == want, "{what}, operator by operator");
                }
            }
        }
    }
}
