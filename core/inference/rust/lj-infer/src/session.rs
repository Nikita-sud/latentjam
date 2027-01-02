// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Running a model: input checks, buffer reuse, the per-shape cache of shape-only values, threads.

use std::sync::Arc;
use std::time::Instant;

use crate::error::{Error, Result};
use crate::model::{Dim, Model};
use crate::ops::pool::Pool;
use crate::ops::{quant, shape, Ctx, Op};
use crate::tensor::{numel, Data, Tensor, TensorView};
use crate::workers::Workers;

/// Session settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Worker threads for the heavy operators (1 = the calling thread only). Results are identical
    /// for every value.
    pub threads: usize,
}

impl Default for Options {
    fn default() -> Self {
        Options { threads: 1 }
    }
}

/// What the debug hook sees after each node.
pub struct NodeEvent<'a> {
    /// The node's name in the graph (for a fused node, the first node of the pattern).
    pub node: &'a str,
    /// The operator, e.g. `QLinearConv` or `MatMulIntegerToFloat(fused)`.
    pub op: &'static str,
    /// Output names and values.
    pub outputs: &'a [(&'a str, &'a Tensor)],
    /// Time spent in the node; zero when it came from the shape cache.
    pub micros: f64,
}

enum Slot {
    Empty,
    Own(Tensor),
    Shared(Arc<Tensor>),
}

/// Most input-shape signatures whose shape-only values are kept.
const CACHE_SIGNATURES: usize = 8;

/// Named outputs of a run.
pub type Outputs = Vec<(String, Tensor)>;

/// Input shapes, and the shape-only values computed for them.
type ShapeCacheEntry = (Vec<Vec<usize>>, Vec<(usize, Arc<Tensor>)>);

/// A model ready to run. Holds reusable buffers; not shared between threads (make one per thread).
pub struct Session<'m> {
    model: &'m Model,
    opts: Options,
    pool: Pool,
    slots: Vec<Slot>,
    cache: Vec<ShapeCacheEntry>,
    /// Started on the first parallel operator, parked between runs, joined on drop.
    workers: Workers,
}

impl<'m> Session<'m> {
    pub fn new(model: &'m Model, opts: Options) -> Session<'m> {
        let opts = Options {
            threads: opts.threads.max(1),
        };
        Session {
            model,
            opts,
            pool: Pool::default(),
            slots: Vec::new(),
            cache: Vec::new(),
            workers: Workers::new(opts.threads),
        }
    }

    /// Runs the model; returns the outputs in graph order with their names.
    pub fn run(&mut self, inputs: &[(&str, TensorView)]) -> Result<Outputs> {
        let r = self.run_inner(inputs, None);
        self.pool.settle();
        r
    }

    /// Runs the model and calls `hook` after every node with its outputs (the debug trace). The
    /// nodes run one by one here; [`Session::run`] takes neighbouring ones together, with the same
    /// results.
    pub fn run_traced(
        &mut self,
        inputs: &[(&str, TensorView)],
        hook: &mut dyn FnMut(&NodeEvent),
    ) -> Result<Outputs> {
        let r = self.run_inner(inputs, Some(hook));
        self.pool.settle();
        r
    }

    /// Runs the model and returns every node output (by value name) besides the model outputs.
    pub fn run_debug(&mut self, inputs: &[(&str, TensorView)]) -> Result<(Outputs, Outputs)> {
        let mut all = Vec::new();
        let outs = self.run_traced(inputs, &mut |e: &NodeEvent| {
            for (n, t) in e.outputs {
                all.push((n.to_string(), (*t).clone()));
            }
        })?;
        Ok((outs, all))
    }

    /// Frees the idle buffers and the shape cache (the next run allocates again, as a first run).
    pub fn release_memory(&mut self) {
        self.pool.clear();
        self.cache.clear();
        self.slots = Vec::new();
    }

    /// Bytes held by idle buffers between runs.
    pub fn idle_bytes(&self) -> usize {
        self.pool.idle_bytes()
    }

    fn check_inputs(&self, inputs: &[(&str, TensorView)]) -> Result<Vec<usize>> {
        let m = self.model;
        let mut order = vec![usize::MAX; m.inputs.len()];
        for (k, (name, view)) in inputs.iter().enumerate() {
            let Some(pos) = m.inputs.iter().position(|(_, i)| i.name == *name) else {
                return Err(Error::Input(format!("the model has no input {name:?}")));
            };
            if order[pos] != usize::MAX {
                return Err(Error::Input(format!("input {name:?} given twice")));
            }
            order[pos] = k;
            let decl = &m.inputs[pos].1;
            if decl.dtype != Some(view.dtype()) {
                return Err(Error::Input(format!(
                    "input {name:?} must be {:?}, got {:?}",
                    decl.dtype,
                    view.dtype()
                )));
            }
            let n = numel(view.shape).map_err(|_| {
                Error::Input(format!("input {name:?}: shape {:?} overflows", view.shape))
            })?;
            if n != view.len() {
                return Err(Error::Input(format!(
                    "input {name:?}: shape {:?} holds {n} elements, data has {}",
                    view.shape,
                    view.len()
                )));
            }
            if let Some(dims) = &decl.shape {
                if dims.len() != view.shape.len() {
                    return Err(Error::Input(format!(
                        "input {name:?} must have rank {}, got shape {:?}",
                        dims.len(),
                        view.shape
                    )));
                }
                for (i, (d, &s)) in dims.iter().zip(view.shape).enumerate() {
                    if let Dim::Fixed(f) = d {
                        if *f != s {
                            return Err(Error::Input(format!(
                                "input {name:?} dimension {i} must be {f}, got {s}"
                            )));
                        }
                    }
                }
            }
        }
        for &(v, dim, limit) in &m.limits {
            let Some(pos) = m.inputs.iter().position(|(id, _)| *id == v) else {
                continue;
            };
            if order[pos] == usize::MAX {
                continue;
            }
            let (name, view) = &inputs[order[pos]];
            if let Some(&s) = view.shape.get(dim) {
                if s > limit {
                    return Err(Error::Input(format!(
                        "input {name:?}: dimension {dim} is {s}, longer than the model's {limit} \
                         positions"
                    )));
                }
            }
        }
        if let Some(pos) = order.iter().position(|&k| k == usize::MAX) {
            return Err(Error::Input(format!(
                "input {:?} is missing",
                m.inputs[pos].1.name
            )));
        }
        Ok(order)
    }

    fn run_inner(
        &mut self,
        inputs: &[(&str, TensorView)],
        mut hook: Option<&mut dyn FnMut(&NodeEvent)>,
    ) -> Result<Outputs> {
        let order = self.check_inputs(inputs)?;
        let res = self.execute(inputs, &order, &mut hook);
        // Hand every buffer still held back to the pool, also after an error.
        for s in self.slots.iter_mut() {
            if let Slot::Own(t) = std::mem::replace(s, Slot::Empty) {
                self.pool.recycle(t.data);
            }
            *s = Slot::Empty;
        }
        res
    }

    fn execute(
        &mut self,
        inputs: &[(&str, TensorView)],
        order: &[usize],
        hook: &mut Option<&mut dyn FnMut(&NodeEvent)>,
    ) -> Result<Outputs> {
        let m = self.model;
        self.slots.clear();
        self.slots.resize_with(m.names.len(), || Slot::Empty);
        let signature: Vec<Vec<usize>> =
            order.iter().map(|&k| inputs[k].1.shape.to_vec()).collect();
        for ((v, _), &k) in m.inputs.iter().zip(order) {
            let t = input_tensor(&mut self.pool, &inputs[k].1);
            self.slots[*v] = Slot::Own(t);
        }
        let hit = self.cache.iter().position(|(s, _)| *s == signature);
        let mut record: Option<Vec<(usize, Arc<Tensor>)>> = None;
        if let Some(h) = hit {
            let entry = self.cache.remove(h);
            for (v, t) in &entry.1 {
                self.slots[*v] = Slot::Shared(t.clone());
            }
            self.cache.push(entry); // most recently used last
        } else if m.nodes.iter().any(|n| n.shape_only) {
            record = Some(Vec::new());
        }
        let threads = self.opts.threads;
        // smallest and largest value of what a `DynamicQuantizeLinear` reads, where a chain found
        // them on its way
        let mut ranges: Vec<(usize, (f32, f32))> = Vec::new();
        let mut chains = m.chains.iter().peekable();
        let mut skip = 0usize;
        for (ni, node) in m.nodes.iter().enumerate() {
            // a trace shows every node's output: no chains then
            if hook.is_none() {
                if ni < skip {
                    self.free_inputs(ni, node);
                    continue;
                }
                if let Some(chain) = chains.next_if(|c| c.first == ni) {
                    let done = {
                        let slots = &self.slots;
                        let mut ctx = Ctx {
                            pool: &mut self.pool,
                            threads,
                            workers: &mut self.workers,
                        };
                        chain.run(&m.nodes, &|v| value(m, slots, v), &mut ctx)
                    };
                    if let Some(done) = done {
                        for (v, t) in done.outputs {
                            self.slots[v] = Slot::Own(t);
                        }
                        ranges.extend(done.range);
                        skip = ni + chain.len;
                        self.free_inputs(ni, node);
                        continue;
                    }
                    self.quantize_deferred(node)?;
                }
            }
            if node.shape_only && hit.is_some() {
                if let Some(h) = hook.as_deref_mut() {
                    let outs: Vec<(&str, &Tensor)> = node
                        .outputs
                        .iter()
                        .flatten()
                        .filter_map(|v| match &self.slots[*v] {
                            Slot::Shared(t) => Some((m.names[*v].as_str(), &**t)),
                            _ => None,
                        })
                        .collect();
                    h(&NodeEvent {
                        node: &node.name,
                        op: node.op.name(),
                        outputs: &outs,
                        micros: 0.0,
                    });
                }
                self.free_inputs(ni, node);
                continue;
            }
            let start = hook.as_ref().map(|_| Instant::now());
            let produced = match self.try_view(ni, node)? {
                Some(t) => vec![t],
                None => {
                    let args: Vec<Option<&Tensor>> = node
                        .inputs
                        .iter()
                        .map(|i| i.and_then(|v| value(m, &self.slots, v)))
                        .collect();
                    if let Some((k, _)) = node
                        .inputs
                        .iter()
                        .zip(&args)
                        .enumerate()
                        .find(|(_, (i, a))| i.is_some() && a.is_none())
                    {
                        return Err(Error::Runtime(format!(
                            "node {:?}: input {k} has no value",
                            node.name
                        )));
                    }
                    let mut ctx = Ctx {
                        pool: &mut self.pool,
                        threads,
                        workers: &mut self.workers,
                    };
                    let out = match (&node.op, args.first()) {
                        (Op::DynamicQuantizeLinear, Some(Some(x))) => {
                            let v = node.inputs[0];
                            let known = ranges.iter().find(|(r, _)| Some(*r) == v);
                            let defer = node.defers && hook.is_none();
                            quant::dynamic_quantize(x, known.map(|(_, r)| *r), defer, &mut ctx)
                        }
                        _ => node.op.exec(&args, node.outputs.len(), &mut ctx),
                    };
                    out.map_err(|e| match e {
                        Error::Runtime(s) => Error::Runtime(format!(
                            "node {:?} ({}): {s}",
                            node.name,
                            node.op.name()
                        )),
                        other => other,
                    })?
                }
            };
            let micros = start
                .map(|s| s.elapsed().as_secs_f64() * 1e6)
                .unwrap_or(0.0);
            if produced.len() < node.outputs.iter().flatten().count() {
                return Err(Error::Runtime(format!(
                    "node {:?} produced too few outputs",
                    node.name
                )));
            }
            for (o, t) in node.outputs.iter().zip(produced) {
                let Some(o) = o else {
                    self.pool.recycle(t.data);
                    continue;
                };
                if let Some(rec) = record.as_mut().filter(|_| node.shape_only) {
                    let a = Arc::new(t);
                    rec.push((*o, a.clone()));
                    self.slots[*o] = Slot::Shared(a);
                } else {
                    self.slots[*o] = Slot::Own(t);
                }
            }
            if let Some(h) = hook.as_deref_mut() {
                let outs: Vec<(&str, &Tensor)> = node
                    .outputs
                    .iter()
                    .flatten()
                    .filter_map(|v| match &self.slots[*v] {
                        Slot::Own(t) => Some((m.names[*v].as_str(), t)),
                        Slot::Shared(t) => Some((m.names[*v].as_str(), &**t)),
                        Slot::Empty => None,
                    })
                    .collect();
                h(&NodeEvent {
                    node: &node.name,
                    op: node.op.name(),
                    outputs: &outs,
                    micros,
                });
            }
            self.free_inputs(ni, node);
        }
        if let Some(rec) = record {
            if self.cache.len() >= CACHE_SIGNATURES {
                self.cache.remove(0);
            }
            self.cache.push((signature, rec));
        }
        let mut outs = Vec::with_capacity(m.outputs.len());
        for (v, info) in &m.outputs {
            let t = match std::mem::replace(&mut self.slots[*v], Slot::Empty) {
                Slot::Own(t) => self.pool.detach(t),
                Slot::Shared(t) => (*t).clone(),
                Slot::Empty => match &m.consts[*v] {
                    Some(c) => (**c).clone(),
                    None => match m.inputs.iter().find(|(i, _)| i == v) {
                        Some(_) => {
                            return Err(Error::Runtime(
                                "an output that is an input was consumed".into(),
                            ))
                        }
                        None => {
                            return Err(Error::Runtime(format!(
                                "output {:?} was not produced",
                                info.name
                            )))
                        }
                    },
                },
            };
            // an output listed twice
            if outs.iter().any(|(n, _): &(String, Tensor)| *n == info.name) {
                let prev = outs
                    .iter()
                    .find(|(n, _)| *n == info.name)
                    .map(|(_, t)| t.clone());
                if let Some(p) = prev {
                    outs.push((info.name.clone(), p));
                    continue;
                }
            }
            outs.push((info.name.clone(), t));
        }
        Ok(outs)
    }

    /// Reshape, Unsqueeze, Flatten and Identity reuse their input's buffer when this node is its
    /// last reader.
    fn try_view(&mut self, ni: usize, node: &crate::model::Node) -> Result<Option<Tensor>> {
        let m = self.model;
        let Some(Some(x)) = node.inputs.first() else {
            return Ok(None);
        };
        let x = *x;
        if m.last_use[x] != ni
            || !matches!(self.slots[x], Slot::Own(_))
            || node.inputs.iter().skip(1).any(|v| *v == Some(x))
        {
            return Ok(None);
        }
        let arg = |k: usize| -> Option<&Tensor> {
            node.inputs
                .get(k)
                .copied()
                .flatten()
                .and_then(|v| match &self.slots[v] {
                    Slot::Own(t) => Some(t),
                    Slot::Shared(t) => Some(&**t),
                    Slot::Empty => m.consts[v].as_deref(),
                })
        };
        let Slot::Own(xt) = &self.slots[x] else {
            return Ok(None);
        };
        let new_shape = match &node.op {
            Op::Reshape { allowzero } => match arg(1) {
                Some(t) => shape::reshape_shape(&xt.shape, t, *allowzero)?,
                None => return Ok(None),
            },
            Op::Unsqueeze { axes } => {
                shape::unsqueeze_shape(&xt.shape, &shape::unsqueeze_axes(axes.as_deref(), arg(1))?)?
            }
            Op::Flatten { axis } => shape::flatten_shape(&xt.shape, *axis)?,
            Op::Identity => xt.shape.clone(),
            _ => return Ok(None),
        };
        let Slot::Own(mut t) = std::mem::replace(&mut self.slots[x], Slot::Empty) else {
            return Ok(None);
        };
        t.shape = new_shape;
        Ok(Some(t))
    }

    /// The chain that starts at `node` does not run as one: makes the quantised input it would have
    /// made, for its nodes to run one by one.
    fn quantize_deferred(&mut self, node: &crate::model::Node) -> Result<()> {
        let (Some(Some(q)), Some(Some(zp)), [x, scale]) =
            (node.inputs.first(), node.inputs.get(2), &node.holds[..])
        else {
            return Ok(());
        };
        let get = |v: usize| value(self.model, &self.slots, v);
        let (Some(x), Some(Data::F32(s)), Some(Data::U8(z))) = (
            get(*x),
            get(*scale).map(|t| &t.data),
            get(*zp).map(|t| &t.data),
        ) else {
            return Err(Error::Runtime(format!(
                "node {:?}: its quantised input has no source",
                node.name
            )));
        };
        let mut ctx = Ctx {
            pool: &mut self.pool,
            threads: self.opts.threads,
            workers: &mut self.workers,
        };
        let t = quant::quantize_with(x, s[0], z[0], &mut ctx)?;
        self.slots[*q] = Slot::Own(t);
        Ok(())
    }

    fn free_inputs(&mut self, ni: usize, node: &crate::model::Node) {
        let m = self.model;
        for v in node.inputs.iter().flatten().chain(&node.holds) {
            if m.last_use[*v] == ni {
                if let Slot::Own(t) = std::mem::replace(&mut self.slots[*v], Slot::Empty) {
                    self.pool.recycle(t.data);
                }
            }
        }
        // outputs nobody reads (e.g. unused DynamicQuantizeLinear results)
        for v in node.outputs.iter().flatten() {
            if m.last_use[*v] == ni {
                if let Slot::Own(t) = std::mem::replace(&mut self.slots[*v], Slot::Empty) {
                    self.pool.recycle(t.data);
                }
            }
        }
    }
}

/// A value of the running graph, or a constant.
fn value<'a>(m: &'a Model, slots: &'a [Slot], v: usize) -> Option<&'a Tensor> {
    match &slots[v] {
        Slot::Own(t) => Some(t),
        Slot::Shared(t) => Some(&**t),
        Slot::Empty => m.consts[v].as_deref(),
    }
}

/// Copies an input into a pooled buffer.
fn input_tensor(pool: &mut Pool, v: &TensorView) -> Tensor {
    use crate::tensor::ViewData;
    let data = match v.data {
        ViewData::F32(d) => {
            let mut b = pool.f32_dirty(d.len());
            b.copy_from_slice(d);
            Data::F32(b)
        }
        ViewData::I64(d) => {
            let mut b = pool.i64_dirty(d.len());
            b.copy_from_slice(d);
            Data::I64(b)
        }
        ViewData::I32(d) => {
            let mut b = pool.i32_dirty(d.len());
            b.copy_from_slice(d);
            Data::I32(b)
        }
        ViewData::U8(d) => {
            let mut b = pool.u8_dirty(d.len());
            b.copy_from_slice(d);
            Data::U8(b)
        }
        ViewData::I8(d) => {
            let mut b = pool.i8_dirty(d.len());
            b.copy_from_slice(d);
            Data::I8(b)
        }
        ViewData::Bool(d) => {
            let mut b = pool.bool_dirty(d.len());
            b.copy_from_slice(d);
            Data::Bool(b)
        }
    };
    Tensor {
        shape: v.shape.to_vec(),
        data,
    }
}

/// One mobile analysis stream. Only owned state survives between calls.
/// The graph is borrowed for the duration of run(), without a self-reference.
pub struct OwnedSession {
    model: Model,
    workers: Option<Workers>,
    pool: Pool,
    slots: Vec<Slot>,
    cache: Vec<ShapeCacheEntry>,
}

impl OwnedSession {
    pub fn new(model: Model, options: Options) -> Self {
        Self {
            model,
            workers: Some(Workers::new(options.threads)),
            pool: Pool::default(),
            slots: Vec::new(),
            cache: Vec::new(),
        }
    }

    pub fn run(&mut self, inputs: &[(&str, TensorView)]) -> Result<Outputs> {
        self.run_with_pacing(inputs, false)
    }

    /// A caller-only run leaves the helper parked. The next call can use it again.
    pub fn run_with_pacing(
        &mut self,
        inputs: &[(&str, TensorView)],
        caller_only: bool,
    ) -> Result<Outputs> {
        use std::mem::take;
        // The caller serializes runs, and the same pool parks between
        // windows. A panic drops and joins the worker before it escapes.
        let mut workers = self.workers.take().expect("session poisoned by panic");
        workers.set_caller_only(caller_only);
        let mut session = Session {
            model: &self.model,
            opts: Options {
                threads: workers.threads(),
            },
            pool: take(&mut self.pool),
            slots: take(&mut self.slots),
            cache: take(&mut self.cache),
            workers,
        };
        let result = session.run(inputs);
        self.workers = Some(session.workers);
        self.pool = session.pool;
        self.slots = session.slots;
        self.cache = session.cache;
        result
    }
}
