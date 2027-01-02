// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A chain of float element-wise operators after a `Split` along the last axis, run as one pass.
//!
//! The audio front end splits a tensor into halves and combines them with constant tables (the
//! complex twiddle step: `re*tc + im*ts`, `im*tc - re*ts`, then `Concat`; the power step:
//! `re*re + im*im`). Run node by node, every step reads and writes a full tensor. Here the same
//! operations run on a few rows at a time that stay in the cache. Every element still goes through
//! the same IEEE operations in the same order (one rounding per operator), so the results are
//! bit-identical; this changes memory traffic only.
//!
//! When the run-time shapes or types are not the expected ones, the original nodes run one by one.

use super::{BinOp, Ctx, Op};
use crate::error::{rt, Result};
use crate::tensor::{Data, Tensor};

/// An operand of a program step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Src {
    /// Output `j` of the split.
    Part(usize),
    /// Input `i` of the fused node (a constant).
    Input(usize),
    /// The result of step `s`.
    Step(usize),
}

/// One of the original nodes, for the fallback. Value ids: `0..inputs` are the fused node's inputs,
/// higher ids are values made inside.
#[derive(Debug, Clone)]
pub(crate) struct SubNode {
    pub op: Op,
    pub ins: Vec<Option<usize>>,
    pub outs: Vec<Option<usize>>,
}

#[derive(Debug, Clone)]
pub(crate) struct Region {
    /// The split's axis and its output count.
    pub split_axis: i64,
    pub parts: usize,
    pub steps: Vec<(BinOp, Src, Src)>,
    /// The steps whose values leave the region, in output order.
    pub results: Vec<usize>,
    /// `Some(axis)`: the results are concatenated along `axis` into one output.
    pub concat_axis: Option<i64>,
    pub sub: Vec<SubNode>,
    /// Ids of the region's outputs among the sub-nodes' values.
    pub out_ids: Vec<usize>,
}

/// A result `x1 * y1 op x2 * y2` (op: Add or Sub) of four leaf operands.
type Bilinear = (Src, Src, BinOp, Src, Src);

/// Rows of the part shape handled together (their values stay in the L1 cache).
const BLOCK: usize = 32;

/// How a constant operand maps onto rows of the part shape.
#[derive(Clone, Copy)]
enum ConstMap<'a> {
    Scalar(f32),
    /// `period` rows of `l` elements, repeated.
    Rows(&'a [f32], usize),
}

impl Region {
    pub(crate) fn exec(
        &self,
        inputs: &[Option<&Tensor>],
        nout: usize,
        ctx: &mut Ctx,
    ) -> Result<Vec<Tensor>> {
        match self.fast(inputs, nout, ctx)? {
            Some(v) => Ok(v),
            None => self.fallback(inputs, ctx),
        }
    }

    /// The fused pass, or `None` when the shapes are not the simple case.
    fn fast(
        &self,
        inputs: &[Option<&Tensor>],
        nout: usize,
        ctx: &mut Ctx,
    ) -> Result<Option<Vec<Tensor>>> {
        let Some(x) = inputs.first().copied().flatten() else {
            return Ok(None);
        };
        let Data::F32(xv) = &x.data else {
            return Ok(None);
        };
        let rank = x.shape.len();
        let expect_out = if self.concat_axis.is_some() {
            1
        } else {
            self.results.len()
        };
        if rank == 0 || nout != expect_out || self.parts == 0 {
            return Ok(None);
        }
        let axis = self.split_axis;
        if !(axis == -1 || axis == rank as i64 - 1) {
            return Ok(None);
        }
        let w = x.shape[rank - 1];
        if w % self.parts != 0 {
            return Ok(None);
        }
        let l = w / self.parts;
        if let Some(s) = inputs.get(1).copied().flatten() {
            let Ok(v) = s.to_i64_vec() else {
                return Ok(None);
            };
            if v.len() != self.parts || v.iter().any(|&p| p != l as i64) {
                return Ok(None);
            }
        }
        if l == 0 {
            return Ok(None);
        }
        let mut pshape = x.shape.clone();
        pshape[rank - 1] = l;
        let rows = xv.len() / w;
        // constants: a scalar, or a block of whole rows that broadcasts as a suffix of the shape
        let mut consts: Vec<Option<ConstMap>> = vec![None; inputs.len()];
        for &(_, a, b) in &self.steps {
            for s in [a, b] {
                if let Src::Input(i) = s {
                    let Some(t) = inputs.get(i).copied().flatten() else {
                        return Ok(None);
                    };
                    let Data::F32(v) = &t.data else {
                        return Ok(None);
                    };
                    let core: Vec<usize> =
                        t.shape.iter().copied().skip_while(|&d| d == 1).collect();
                    let m = if v.len() == 1 && t.shape.len() <= rank {
                        ConstMap::Scalar(v[0])
                    } else if t.shape.len() <= rank
                        && !core.is_empty()
                        && pshape[rank - core.len()..] == core[..]
                    {
                        ConstMap::Rows(v, v.len() / l)
                    } else {
                        return Ok(None);
                    };
                    consts[i] = Some(m);
                }
            }
        }
        // output layout: result t, part-shape element e = o * inner + rem goes to
        // (o * T + t) * inner + rem
        let nres = self.results.len();
        let (inner, oshape) = match self.concat_axis {
            Some(a) => {
                let a = if a < 0 { a + rank as i64 } else { a };
                if a < 0 || a >= rank as i64 {
                    return Ok(None);
                }
                let a = a as usize;
                let mut s = pshape.clone();
                s[a] *= nres;
                (pshape[a..].iter().product::<usize>(), s)
            }
            None => (l, pshape.clone()),
        };
        let total = rows * l;
        let mut outs: Vec<Vec<f32>> = match self.concat_axis {
            Some(_) => vec![ctx.pool.f32_dirty(total * nres)],
            None => (0..nres).map(|_| ctx.pool.f32_dirty(total)).collect(),
        };
        let rows_per_o = inner / l;
        let outer = rows / rows_per_o.max(1);
        // every result `x1*y1 ± x2*y2` of split parts and constant tables: computed straight from
        // the operands (the same three roundings per element, without the step buffers)
        let leaf_ok = |s: Src| match s {
            Src::Part(_) => true,
            Src::Input(i) => matches!(consts[i], Some(ConstMap::Rows(..))),
            Src::Step(_) => false,
        };
        let bilinear: Option<Vec<Bilinear>> = self
            .results
            .iter()
            .map(|&r| {
                let (op, Src::Step(p), Src::Step(q)) = self.steps[r] else {
                    return None;
                };
                let (BinOp::Mul, a, b) = self.steps[p] else {
                    return None;
                };
                let (BinOp::Mul, c, d) = self.steps[q] else {
                    return None;
                };
                (matches!(op, BinOp::Add | BinOp::Sub) && [a, b, c, d].into_iter().all(leaf_ok))
                    .then_some((a, b, op, c, d))
            })
            .collect();
        let work = |o0: usize, o1: usize, dst: &mut [&mut [f32]]| {
            let nsteps = self.steps.len();
            let mut regs = vec![0.0f32; nsteps * BLOCK * l];
            // the split parts of a block, gathered into contiguous rows once
            let mut pbuf = vec![0.0f32; self.parts * BLOCK * l];
            let (r0, r1) = (o0 * rows_per_o, o1 * rows_per_o);
            let mut rb = r0;
            while rb < r1 {
                // a block stays inside one constant period and one output group, so every operand
                // is rows at a fixed stride and every result is one contiguous run
                let mut cnt = BLOCK.min(r1 - rb);
                if self.concat_axis.is_some() {
                    cnt = cnt.min(rows_per_o - rb % rows_per_o);
                }
                for c in consts.iter().flatten() {
                    if let ConstMap::Rows(_, period) = *c {
                        cnt = cnt.min(period - rb % period);
                    }
                }
                let n = cnt * l;
                if let Some(bl) = &bilinear {
                    let e = rb * l;
                    let (o, rem) = (e / inner, e % inner);
                    for (t, &(a, b, op, c, d)) in bl.iter().enumerate() {
                        let (di, pos) = if self.concat_axis.is_some() {
                            (0, (o * nres + t) * inner + rem - o0 * nres * inner)
                        } else {
                            (t, e - o0 * inner)
                        };
                        for (r, orow) in dst[di][pos..pos + n].chunks_exact_mut(l).enumerate() {
                            let row = rb + r;
                            let leaf = |s: Src| -> &[f32] {
                                match s {
                                    Src::Part(j) => &xv[row * w + j * l..row * w + (j + 1) * l],
                                    Src::Input(i) => match consts[i] {
                                        Some(ConstMap::Rows(v, period)) => {
                                            let cr = row % period;
                                            &v[cr * l..(cr + 1) * l]
                                        }
                                        _ => &[],
                                    },
                                    Src::Step(_) => &[],
                                }
                            };
                            let (x1, y1, x2, y2) = (leaf(a), leaf(b), leaf(c), leaf(d));
                            let it = orow.iter_mut().zip(x1).zip(y1).zip(x2).zip(y2);
                            if op == BinOp::Add {
                                for ((((o, &p), &q), &u), &v) in it {
                                    *o = p * q + u * v;
                                }
                            } else {
                                for ((((o, &p), &q), &u), &v) in it {
                                    *o = p * q - u * v;
                                }
                            }
                        }
                    }
                    rb += cnt;
                    continue;
                }
                for r in 0..cnt {
                    let row = &xv[(rb + r) * w..(rb + r + 1) * w];
                    for (j, part) in row.chunks_exact(l).enumerate() {
                        let d = j * BLOCK * l + r * l;
                        pbuf[d..d + l].copy_from_slice(part);
                    }
                }
                for (si, &(op, a, b)) in self.steps.iter().enumerate() {
                    let (done, rest) = regs.split_at_mut(si * BLOCK * l);
                    let out = &mut rest[..n];
                    // (data from the block's first row, row stride) or a scalar
                    let operand = |s: Src| -> (&[f32], usize, Option<f32>) {
                        match s {
                            Src::Part(j) => (&pbuf[j * BLOCK * l..], l, None),
                            Src::Input(i) => match consts[i] {
                                Some(ConstMap::Rows(v, period)) => {
                                    (&v[(rb % period) * l..], l, None)
                                }
                                Some(ConstMap::Scalar(v)) => (&[], 0, Some(v)),
                                None => (&[], 0, Some(0.0)),
                            },
                            Src::Step(t) => (&done[t * BLOCK * l..], l, None),
                        }
                    };
                    let (av, astr, sa) = operand(a);
                    let (bv, bstr, sb) = operand(b);
                    apply_rows(op, (av, astr, sa), (bv, bstr, sb), out, l);
                }
                let e = rb * l;
                let (o, rem) = (e / inner, e % inner);
                for (t, &si) in self.results.iter().enumerate() {
                    let val = &regs[si * BLOCK * l..si * BLOCK * l + n];
                    let (d, pos) = if self.concat_axis.is_some() {
                        (0, (o * nres + t) * inner + rem - o0 * nres * inner)
                    } else {
                        (t, e - o0 * inner)
                    };
                    dst[d][pos..pos + n].copy_from_slice(val);
                }
                rb += cnt;
            }
        };
        let t = super::threads_for(
            ctx.threads,
            outer,
            total * self.steps.len(),
            super::FLOAT_WORK_PER_THREAD,
        );
        if t <= 1 || self.concat_axis.is_none() && nres > 1 {
            let mut d: Vec<&mut [f32]> = outs.iter_mut().map(|v| &mut v[..]).collect();
            work(0, outer, &mut d);
        } else {
            let per = super::units_per_task(outer, t);
            let span = per * nres * inner;
            let width = if self.concat_axis.is_some() {
                span
            } else {
                per * inner
            };
            ctx.workers
                .for_chunks(t, &mut outs[0], width, &|ci, ch: &mut [f32]| {
                    let o0 = ci * per;
                    let o1 = (o0 + per).min(outer);
                    work(o0, o1, &mut [ch]);
                });
        }
        Ok(Some(
            outs.into_iter()
                .map(|v| Tensor {
                    shape: oshape.clone(),
                    data: Data::F32(v),
                })
                .collect(),
        ))
    }

    /// The original nodes, one by one.
    fn fallback(&self, inputs: &[Option<&Tensor>], ctx: &mut Ctx) -> Result<Vec<Tensor>> {
        let n_in = inputs.len();
        let mut vals: Vec<Option<Tensor>> = Vec::new();
        for s in &self.sub {
            let args: Vec<Option<&Tensor>> = s
                .ins
                .iter()
                .map(|i| {
                    i.and_then(|id| {
                        if id < n_in {
                            inputs[id]
                        } else {
                            vals.get(id - n_in).and_then(|v| v.as_ref())
                        }
                    })
                })
                .collect();
            let res = s.op.exec(&args, s.outs.len(), ctx)?;
            for (o, t) in s.outs.iter().zip(res) {
                if let Some(id) = o {
                    let k = id - n_in;
                    if vals.len() <= k {
                        vals.resize_with(k + 1, || None);
                    }
                    vals[k] = Some(t);
                }
            }
        }
        self.out_ids
            .iter()
            .map(|&id| {
                vals.get_mut(id - n_in)
                    .and_then(|v| v.take())
                    .map_or_else(|| rt("fused region: an output was not computed"), Ok)
            })
            .collect()
    }
}

/// Row `r` of `out` (rows of `l`) = row `r` of `a` op row `r` of `b`; an operand is (data, row
/// stride, scalar). The same IEEE operations as `Binary`, one per element.
#[inline(always)]
fn apply_rows(
    op: BinOp,
    a: (&[f32], usize, Option<f32>),
    b: (&[f32], usize, Option<f32>),
    out: &mut [f32],
    l: usize,
) {
    if out.is_empty() || l == 0 {
        return;
    }
    // operands laid out like the output: one long row
    let flat = (a.2.is_some() || a.1 == l) && (b.2.is_some() || b.1 == l);
    let l = if flat { out.len() } else { l };
    macro_rules! go {
        ($f:expr) => {{
            let f = $f;
            match (a.2, b.2) {
                (None, None) => {
                    for (r, o) in out.chunks_exact_mut(l).enumerate() {
                        let x = &a.0[r * a.1..r * a.1 + l];
                        let y = &b.0[r * b.1..r * b.1 + l];
                        for k in 0..l {
                            o[k] = f(x[k], y[k]);
                        }
                    }
                }
                (None, Some(q)) => {
                    for (r, o) in out.chunks_exact_mut(l).enumerate() {
                        let x = &a.0[r * a.1..r * a.1 + l];
                        for k in 0..l {
                            o[k] = f(x[k], q);
                        }
                    }
                }
                (Some(p), None) => {
                    for (r, o) in out.chunks_exact_mut(l).enumerate() {
                        let y = &b.0[r * b.1..r * b.1 + l];
                        for k in 0..l {
                            o[k] = f(p, y[k]);
                        }
                    }
                }
                (Some(p), Some(q)) => out.fill(f(p, q)),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::pool::Pool;
    use crate::workers::Workers;

    fn rnd(n: usize, seed: u64) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|i| {
                s = s
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                match i % 97 {
                    13 => -0.0,
                    41 => f32::NAN,
                    77 => f32::INFINITY,
                    _ => ((s >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 8.0,
                }
            })
            .collect()
    }

    /// The region with its fallback built from the steps, as the loader would.
    fn region(steps: Vec<(BinOp, Src, Src)>, results: Vec<usize>, concat: Option<i64>) -> Region {
        let n_in = 5; // x, sizes, three constants
        let parts = 2;
        let id = |s: Src| match s {
            Src::Part(j) => n_in + j,
            Src::Input(i) => i,
            Src::Step(t) => n_in + parts + t,
        };
        let mut sub = vec![SubNode {
            op: Op::Split {
                axis: -1,
                num_outputs: Some(2),
            },
            ins: vec![Some(0), None],
            outs: vec![Some(n_in), Some(n_in + 1)],
        }];
        for (t, &(op, a, b)) in steps.iter().enumerate() {
            sub.push(SubNode {
                op: Op::Binary(op),
                ins: vec![Some(id(a)), Some(id(b))],
                outs: vec![Some(n_in + parts + t)],
            });
        }
        let out_ids = match concat {
            Some(axis) => {
                let o = n_in + parts + steps.len();
                sub.push(SubNode {
                    op: Op::Concat { axis },
                    ins: results.iter().map(|&r| Some(n_in + parts + r)).collect(),
                    outs: vec![Some(o)],
                });
                vec![o]
            }
            None => results.iter().map(|&r| n_in + parts + r).collect(),
        };
        Region {
            split_axis: -1,
            parts,
            steps,
            results,
            concat_axis: concat,
            sub,
            out_ids,
        }
    }

    /// Shapes and bits; on 32-bit Arm any NaN as one value (which NaN comes out of two depends on
    /// the operand order that the compiler picks).
    fn bits(ts: &[Tensor]) -> Vec<(Vec<usize>, Vec<u32>)> {
        let of = |x: &f32| match x.is_nan() && cfg!(target_arch = "arm") {
            true => u32::MAX,
            false => x.to_bits(),
        };
        ts.iter()
            .map(|t| {
                let Data::F32(v) = &t.data else { panic!() };
                (t.shape.clone(), v.iter().map(of).collect())
            })
            .collect()
    }

    #[test]
    fn fused_pass_matches_the_nodes_one_by_one() {
        use BinOp::*;
        use Src::*;
        let twiddle = vec![
            (Mul, Part(0), Input(2)),
            (Mul, Part(1), Input(3)),
            (Add, Step(0), Step(1)),
            (Mul, Part(1), Input(2)),
            (Mul, Part(0), Input(3)),
            (Sub, Step(3), Step(4)),
        ];
        let general = vec![
            (Mul, Part(0), Input(4)),
            (Div, Step(0), Part(1)),
            (Sub, Step(1), Input(2)),
            (Add, Input(3), Step(2)),
        ];
        let cases = [
            (twiddle.clone(), vec![2, 5], Some(2)),
            (twiddle.clone(), vec![5, 2], Some(-1)),
            (twiddle.clone(), vec![2, 5], Some(0)),
            (twiddle, vec![2, 5], None),
            (general.clone(), vec![3], None),
            (general.clone(), vec![1, 3], Some(1)),
            (general, vec![1, 3], None),
        ];
        for (shape, threads) in [(vec![2usize, 3, 4, 10], 1usize), (vec![4, 64, 4, 64], 4)] {
            let l = shape[3] / 2;
            let x = Tensor::from_f32(shape.clone(), rnd(shape.iter().product(), 1)).unwrap();
            let c1 = Tensor::from_f32(vec![1, 4, l], rnd(4 * l, 2)).unwrap();
            let c2 = Tensor::from_f32(vec![l], rnd(l, 3)).unwrap();
            let c3 = Tensor::from_f32(vec![], vec![0.75]).unwrap();
            let inputs = [Some(&x), None, Some(&c1), Some(&c2), Some(&c3)];
            for (steps, results, concat) in &cases {
                let r = region(steps.clone(), results.clone(), *concat);
                let nout = if concat.is_some() { 1 } else { results.len() };
                let mut pool = Pool::default();
                let mut workers = Workers::new(threads);
                let mut ctx = Ctx {
                    pool: &mut pool,
                    threads,
                    workers: &mut workers,
                };
                let fast = r.fast(&inputs, nout, &mut ctx).unwrap().expect("fast path");
                let slow = r.fallback(&inputs, &mut ctx).unwrap();
                assert_eq!(
                    bits(&fast),
                    bits(&slow),
                    "{steps:?} {results:?} {concat:?} {shape:?}"
                );
            }
        }
    }

    #[test]
    fn unexpected_shapes_take_the_fallback() {
        use BinOp::*;
        use Src::*;
        let r = region(vec![(Mul, Part(0), Input(2))], vec![0], None);
        // the constant does not broadcast as a block of rows: a column vector
        let x = Tensor::from_f32(vec![3, 8], rnd(24, 4)).unwrap();
        let c = Tensor::from_f32(vec![3, 1], rnd(3, 5)).unwrap();
        let inputs = [Some(&x), None, Some(&c), None, None];
        let mut pool = Pool::default();
        let mut ctx = Ctx {
            pool: &mut pool,
            threads: 1,
            workers: &mut Workers::new(1),
        };
        assert!(r.fast(&inputs, 1, &mut ctx).unwrap().is_none());
        let out = r.exec(&inputs, 1, &mut ctx).unwrap();
        assert_eq!(out[0].shape, vec![3, 4]);
    }
}
