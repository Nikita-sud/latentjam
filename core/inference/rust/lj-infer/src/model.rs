// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Loading: parse, check every operator and attribute, fold constants, fuse what ONNX Runtime fuses,
//! prepare weights, and plan which values only depend on input shapes.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::contraction::Contraction;
use crate::error::{Error, Result};
use crate::ops::chain::{self, Chain};
use crate::ops::pool::Pool;
use crate::ops::{BinOp, Ctx, Op, UnOp};
pub use crate::proto::Dim;
use crate::proto::{AttrValue, ModelProto, NodeProto};
use crate::tensor::{DType, Data, Tensor};

/// Largest model file accepted (the app's models are a few MB).
const MAX_MODEL_BYTES: usize = 1 << 30;
/// Largest tensor produced by load-time constant folding; bigger results stay as nodes.
const MAX_FOLD_ELEMS: usize = 1 << 24;

/// A model input or output as declared by the graph.
#[derive(Debug, Clone, PartialEq)]
pub struct ValueInfo {
    pub name: String,
    /// `None` when the graph declares a type this engine does not have.
    pub dtype: Option<DType>,
    /// `None` when the graph declares no shape.
    pub shape: Option<Vec<Dim>>,
}

#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub op: Op,
    pub name: String,
    pub inputs: Vec<Option<usize>>,
    pub outputs: Vec<Option<usize>>,
    /// The outputs depend only on constants and input shapes: computed once per shape signature.
    pub shape_only: bool,
    /// The chain the node is part of (see [`crate::ops::chain`]).
    pub chain: Option<usize>,
    /// Values the node's chain reads that are no inputs of its nodes; kept as long as inputs.
    pub holds: Vec<usize>,
    /// A `DynamicQuantizeLinear` whose quantised output only a chain reads, which makes it itself.
    pub defers: bool,
}

/// A loaded, checked and prepared model. Immutable; any number of sessions can share it.
#[derive(Debug)]
pub struct Model {
    pub(crate) names: Vec<String>,
    pub(crate) consts: Vec<Option<Arc<Tensor>>>,
    pub(crate) nodes: Vec<Node>,
    /// Neighbouring nodes that run as one job.
    pub(crate) chains: Vec<Chain>,
    pub(crate) inputs: Vec<(usize, ValueInfo)>,
    pub(crate) outputs: Vec<(usize, ValueInfo)>,
    /// Index of the last node reading each value; `usize::MAX` for graph outputs (never freed).
    pub(crate) last_use: Vec<usize>,
    /// Number of graph nodes before folding and fusion, for reports.
    pub(crate) original_nodes: usize,
    /// Input dimensions the graph cannot go beyond: (input value, dimension, largest size). Found
    /// where a dimension of an input slices a constant table (e.g. the text model's position ids).
    pub(crate) limits: Vec<(usize, usize, usize)>,
    /// The float arithmetic the nodes were prepared with.
    pub(crate) contraction: Contraction,
}

/// What the graph declares about a value (its `value_info`, inputs, outputs, initializers): the
/// facts ONNX Runtime's fusions check.
struct Declared {
    float: bool,
    shape: Option<Vec<Dim>>,
}

fn info(v: &crate::proto::ValueInfoProto) -> ValueInfo {
    ValueInfo {
        name: v.name.clone(),
        dtype: DType::from_onnx(v.elem_type),
        shape: v.shape.clone(),
    }
}

fn constant_node(node: &NodeProto) -> Result<Tensor> {
    if node.attributes.len() != 1 {
        return Err(Error::Invalid(format!(
            "Constant node {:?} needs exactly one attribute",
            node.name
        )));
    }
    let a = &node.attributes[0];
    let bad = || {
        Error::Unsupported(format!(
            "attribute {:?} of operator Constant (node {:?})",
            a.name, node.name
        ))
    };
    match (a.name.as_str(), &a.value) {
        ("value", AttrValue::Tensor(t)) => Tensor::from_proto(t),
        ("value_float", AttrValue::Float(f)) => Tensor::from_f32(vec![], vec![*f]),
        ("value_floats", AttrValue::Floats(f)) => Tensor::from_f32(vec![f.len()], f.clone()),
        ("value_int", AttrValue::Int(i)) => Tensor::from_i64(vec![], vec![*i]),
        ("value_ints", AttrValue::Ints(i)) => Tensor::from_i64(vec![i.len()], i.clone()),
        _ => Err(bad()),
    }
}

/// A float scalar constant's value.
fn scalar_const(t: Option<&Arc<Tensor>>) -> Option<f32> {
    match t.map(|t| &t.data) {
        Some(Data::F32(v)) if v.len() == 1 => Some(v[0]),
        _ => None,
    }
}

impl Model {
    /// Reads and loads a model file, with the phone's arithmetic ([`Contraction::Clang`]).
    pub fn load(path: impl AsRef<Path>) -> Result<Model> {
        Model::load_with(path, Contraction::default())
    }

    /// Reads and loads a model file with the given float arithmetic.
    pub fn load_with(path: impl AsRef<Path>, contraction: Contraction) -> Result<Model> {
        let path = path.as_ref();
        let meta =
            std::fs::metadata(path).map_err(|e| Error::Io(format!("{}: {e}", path.display())))?;
        if meta.len() > MAX_MODEL_BYTES as u64 {
            return Err(Error::Parse(format!(
                "{} is larger than {MAX_MODEL_BYTES} bytes",
                path.display()
            )));
        }
        let bytes =
            std::fs::read(path).map_err(|e| Error::Io(format!("{}: {e}", path.display())))?;
        Model::from_bytes_with(&bytes, contraction)
    }

    /// Loads a model from its bytes, with the phone's arithmetic ([`Contraction::Clang`]).
    pub fn from_bytes(bytes: &[u8]) -> Result<Model> {
        Model::from_bytes_with(bytes, Contraction::default())
    }

    /// Loads a model from its bytes with the given float arithmetic.
    pub fn from_bytes_with(bytes: &[u8], contraction: Contraction) -> Result<Model> {
        if bytes.len() > MAX_MODEL_BYTES {
            return Err(Error::Parse("model larger than 1 GiB".into()));
        }
        let mp = ModelProto::parse(bytes)?;
        let mut opset = None;
        for (d, v) in &mp.opsets {
            if d.is_empty() || d == "ai.onnx" {
                opset = Some(*v);
            }
        }
        let opset =
            opset.ok_or_else(|| Error::Invalid("model imports no default-domain opset".into()))?;
        if !(13..=21).contains(&opset) {
            return Err(Error::Unsupported(format!(
                "default-domain opset {opset} (13 to 21 are supported)"
            )));
        }
        let g = &mp.graph;
        if g.has_sparse {
            return Err(Error::Unsupported("sparse initializers".into()));
        }

        let mut ids: HashMap<String, usize> = HashMap::new();
        let mut names: Vec<String> = Vec::new();
        let mut consts: Vec<Option<Arc<Tensor>>> = Vec::new();
        let mut new_value = |name: &str,
                             ids: &mut HashMap<String, usize>,
                             consts: &mut Vec<Option<Arc<Tensor>>>|
         -> Result<usize> {
            if ids.contains_key(name) {
                return Err(Error::Invalid(format!("value {name:?} is defined twice")));
            }
            let id = names.len();
            names.push(name.to_string());
            consts.push(None);
            ids.insert(name.to_string(), id);
            Ok(id)
        };

        for t in &g.initializers {
            let id = new_value(&t.name, &mut ids, &mut consts)?;
            consts[id] = Some(Arc::new(Tensor::from_proto(t)?));
        }
        let mut inputs = Vec::new();
        for v in &g.inputs {
            if ids.contains_key(&v.name) {
                continue; // an initializer listed as an input: treated as the constant it holds
            }
            let id = new_value(&v.name, &mut ids, &mut consts)?;
            let vi = info(v);
            if vi.dtype.is_none() {
                return Err(Error::Unsupported(format!(
                    "input {:?} has element type {}",
                    v.name,
                    DType::onnx_name(v.elem_type)
                )));
            }
            inputs.push((id, vi));
        }

        let mut nodes = Vec::new();
        for n in &g.nodes {
            let mut ins = Vec::with_capacity(n.inputs.len());
            for i in &n.inputs {
                if i.is_empty() {
                    ins.push(None);
                } else {
                    let id = *ids.get(i).ok_or_else(|| {
                        Error::Invalid(format!(
                            "node {:?} reads {i:?} before it is produced (or it is never produced)",
                            n.name
                        ))
                    })?;
                    ins.push(Some(id));
                }
            }
            if n.op_type == "Constant" && (n.domain.is_empty() || n.domain == "ai.onnx") {
                let t = constant_node(n)?;
                let out = n
                    .outputs
                    .first()
                    .ok_or_else(|| Error::Invalid("Constant without an output".into()))?;
                let id = new_value(out, &mut ids, &mut consts)?;
                consts[id] = Some(Arc::new(t));
                continue;
            }
            let op = Op::parse(n, opset, contraction)?;
            let mut outs = Vec::with_capacity(n.outputs.len());
            for o in &n.outputs {
                if o.is_empty() {
                    outs.push(None);
                } else {
                    outs.push(Some(new_value(o, &mut ids, &mut consts)?));
                }
            }
            nodes.push(Node {
                op,
                name: n.name.clone(),
                inputs: ins,
                outputs: outs,
                shape_only: false,
                chain: None,
                holds: Vec::new(),
                defers: false,
            });
        }
        let original_nodes = g.nodes.len();
        let mut outputs = Vec::new();
        for v in &g.outputs {
            let id = *ids.get(&v.name).ok_or_else(|| {
                Error::Invalid(format!("graph output {:?} is never produced", v.name))
            })?;
            outputs.push((id, info(v)));
        }

        let mut declared: HashMap<usize, Declared> = HashMap::new();
        for v in g.value_info.iter().chain(&g.inputs).chain(&g.outputs) {
            if let Some(&id) = ids.get(&v.name) {
                declared.insert(
                    id,
                    Declared {
                        float: v.elem_type == 1,
                        shape: v.shape.clone(),
                    },
                );
            }
        }
        for t in &g.initializers {
            let Some(&id) = ids.get(&t.name) else {
                continue;
            };
            if let Some(c) = consts[id].as_ref() {
                declared.insert(
                    id,
                    Declared {
                        float: c.dtype() == DType::F32,
                        shape: Some(c.shape.iter().map(|&d| Dim::Fixed(d)).collect()),
                    },
                );
            }
        }

        let mut m = Model {
            names,
            consts,
            nodes,
            chains: Vec::new(),
            inputs,
            outputs,
            last_use: Vec::new(),
            original_nodes,
            limits: Vec::new(),
            contraction,
        };
        m.fold_constants()?;
        m.find_limits();
        m.fuse();
        m.mark_skip_layer_norms(&declared);
        m.fuse_regions();
        m.remove_dead();
        m.prepare()?;
        m.plan();
        let outputs: Vec<usize> = m.outputs.iter().map(|(v, _)| *v).collect();
        m.chains = chain::find(&mut m.nodes, m.names.len(), &outputs);
        m.plan(); // the nodes have moved
        Ok(m)
    }

    fn fold_constants(&mut self) -> Result<()> {
        let mut pool = Pool::default();
        let mut keep = Vec::with_capacity(self.nodes.len());
        let nodes = std::mem::take(&mut self.nodes);
        for node in nodes {
            let all_const = !node.inputs.is_empty()
                && node
                    .inputs
                    .iter()
                    .all(|i| i.is_none_or(|v| self.consts[v].is_some()));
            let foldable =
                all_const && !matches!(node.op, Op::Q4Conv1x1 { .. } | Op::QLinearConv(..));
            if foldable {
                let args: Vec<Option<&Tensor>> = node
                    .inputs
                    .iter()
                    .map(|i| i.and_then(|v| self.consts[v].as_deref()))
                    .collect();
                let mut ctx = Ctx {
                    pool: &mut pool,
                    threads: 1,
                    workers: &mut crate::workers::Workers::new(1),
                };
                let res = node.op.exec(&args, node.outputs.len(), &mut ctx);
                match res {
                    Ok(outs) if outs.iter().all(|t| t.len() <= MAX_FOLD_ELEMS) => {
                        for (o, t) in node.outputs.iter().zip(outs) {
                            if let Some(o) = o {
                                self.consts[*o] = Some(Arc::new(t));
                            }
                        }
                        continue;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        return Err(Error::Invalid(format!(
                            "node {:?} ({}) fails on its constant inputs: {e}",
                            node.name,
                            node.op.name()
                        )))
                    }
                }
            }
            keep.push(node);
        }
        self.nodes = keep;
        Ok(())
    }

    /// How many node inputs read each value; graph outputs count as one more reader each.
    /// Finds `Slice(constant, start, f(input shape))` whose result indexes a `Gather`: the sliced
    /// constant is as long as that input dimension may get (e.g. 64 position ids).
    fn find_limits(&mut self) {
        let producer = |v: usize| self.nodes.iter().find(|n| n.outputs.contains(&Some(v)));
        let int_const = |v: Option<usize>| -> Option<Vec<i64>> {
            v.and_then(|v| self.consts[v].as_ref())
                .and_then(|t| t.to_i64_vec().ok())
        };
        // the (input, dimension) a scalar shape value comes from
        let trace = |mut v: usize| -> Option<(usize, usize)> {
            for _ in 0..8 {
                let n = producer(v)?;
                match &n.op {
                    Op::Unsqueeze { .. } | Op::Cast { .. } | Op::Identity => v = n.inputs[0]?,
                    Op::Gather { .. } => {
                        let idx = int_const(n.inputs.get(1).copied().flatten())?;
                        let s = producer(n.inputs[0]?)?;
                        let Op::Shape { start, .. } = s.op else {
                            return None;
                        };
                        let x = s.inputs[0]?;
                        let (_, info) = self.inputs.iter().find(|(id, _)| *id == x)?;
                        let rank = info.shape.as_ref()?.len() as i64;
                        let start = if start < 0 { start + rank } else { start };
                        let d = start + *idx.first()?;
                        let d = if d < 0 { d + rank } else { d };
                        return (idx.len() == 1 && (0..rank).contains(&d))
                            .then_some((x, d as usize));
                    }
                    _ => return None,
                }
            }
            None
        };
        let mut found = Vec::new();
        for n in &self.nodes {
            if !matches!(n.op, Op::Slice) {
                continue;
            }
            let Some(data) = n.inputs.first().copied().flatten() else {
                continue;
            };
            let Some(table) = self.consts[data].as_ref() else {
                continue;
            };
            let (Some(starts), Some(ends)) = (
                int_const(n.inputs.get(1).copied().flatten()),
                n.inputs.get(2).copied().flatten(),
            ) else {
                continue;
            };
            let axes = match n.inputs.get(3).copied().flatten() {
                Some(a) => match int_const(Some(a)) {
                    Some(a) => a,
                    None => continue,
                },
                None => vec![0],
            };
            let steps_ok = match n.inputs.get(4).copied().flatten() {
                Some(st) => int_const(Some(st)).is_some_and(|v| v.iter().all(|&x| x == 1)),
                None => true,
            };
            if !steps_ok || starts.len() != 1 || axes.len() != 1 {
                continue;
            }
            let rank = table.shape.len() as i64;
            let ax = if axes[0] < 0 { axes[0] + rank } else { axes[0] };
            if !(0..rank).contains(&ax) || starts[0] < 0 {
                continue;
            }
            let len = table.shape[ax as usize] as i64 - starts[0];
            let Some(out) = n.outputs.first().copied().flatten() else {
                continue;
            };
            let feeds_gather = self.nodes.iter().any(|g| {
                matches!(g.op, Op::Gather { .. }) && g.inputs.get(1).copied().flatten() == Some(out)
            });
            if len <= 0 || !feeds_gather {
                continue;
            }
            if let Some((x, d)) = trace(ends) {
                found.push((x, d, len as usize));
            }
        }
        self.limits = found;
    }

    fn readers(&self) -> Vec<usize> {
        let mut r = vec![0usize; self.names.len()];
        for n in &self.nodes {
            for v in n.inputs.iter().flatten() {
                r[*v] += 1;
            }
        }
        for (v, _) in &self.outputs {
            r[*v] += 1;
        }
        r
    }

    /// The single node reading `v`, if exactly one node does and `v` is not a graph output.
    fn sole_reader(&self, v: usize, readers: &[usize], alive: &[bool]) -> Option<usize> {
        if readers[v] != 1 {
            return None;
        }
        self.nodes
            .iter()
            .enumerate()
            .position(|(i, n)| alive[i] && n.inputs.contains(&Some(v)))
    }

    /// The same fusions ONNX Runtime applies at `ORT_ENABLE_ALL` on these graphs, where they change
    /// the arithmetic (under some [`Contraction`]). Fusions that do not change a single bit (e.g. a
    /// scalar Mul after a one-block MatMul into its alpha) are not needed. Add + LayerNormalization
    /// into SkipLayerNormalization keeps both nodes but changes how the LayerNorm rounds:
    /// [`Model::mark_skip_layer_norms`].
    fn fuse(&mut self) {
        let mut alive = vec![true; self.nodes.len()];
        let readers = self.readers();
        let f32_const = |m: &Model, v: Option<usize>| {
            v.and_then(|v| m.consts[v].clone())
                .filter(|t| t.dtype() == DType::F32)
        };
        for i in 0..self.nodes.len() {
            if !alive[i] {
                continue;
            }
            match self.nodes[i].op {
                // MatMulInteger -> Cast(float) -> Mul(scale) [-> Add(bias)] => MatMulIntegerToFloat
                Op::MatMulInteger { .. } => {
                    let b_const = self.nodes[i]
                        .inputs
                        .get(1)
                        .copied()
                        .flatten()
                        .is_some_and(|v| self.consts[v].is_some());
                    let Some(m_out) = self.nodes[i].outputs[0] else {
                        continue;
                    };
                    if !b_const {
                        continue;
                    }
                    let Some(ci) = self.sole_reader(m_out, &readers, &alive) else {
                        continue;
                    };
                    if !matches!(self.nodes[ci].op, Op::Cast { to: DType::F32 }) {
                        continue;
                    }
                    let Some(c_out) = self.nodes[ci].outputs[0] else {
                        continue;
                    };
                    let Some(mi) = self.sole_reader(c_out, &readers, &alive) else {
                        continue;
                    };
                    if !matches!(self.nodes[mi].op, Op::Binary(BinOp::Mul)) {
                        continue;
                    }
                    let mins = &self.nodes[mi].inputs;
                    let scale = if mins[0] == Some(c_out) {
                        mins[1]
                    } else {
                        mins[0]
                    };
                    let Some(scale) = scale else { continue };
                    let Some(y) = self.nodes[mi].outputs[0] else {
                        continue;
                    };
                    let n = self.consts[self.nodes[i].inputs[1].unwrap_or(0)]
                        .as_ref()
                        .and_then(|b| b.shape.last().copied());
                    // optional bias Add with a constant [N] vector
                    let mut bias = None;
                    let mut last = mi;
                    if let Some(ai) = self.sole_reader(y, &readers, &alive) {
                        if matches!(self.nodes[ai].op, Op::Binary(BinOp::Add)) {
                            let ains = &self.nodes[ai].inputs;
                            let other = if ains[0] == Some(y) { ains[1] } else { ains[0] };
                            if let Some(t) = f32_const(self, other) {
                                if t.shape.len() == 1 && Some(t.shape[0]) == n {
                                    bias = other;
                                    last = ai;
                                }
                            }
                        }
                    }
                    let mut ins: Vec<Option<usize>> = self.nodes[i].inputs.clone();
                    ins.resize(4, None);
                    ins.push(Some(scale));
                    if bias.is_some() {
                        ins.push(bias);
                    }
                    let outs = self.nodes[last].outputs.clone();
                    let name = self.nodes[i].name.clone();
                    self.nodes[i] = Node {
                        op: Op::MatMulIntegerToFloat {
                            has_bias: bias.is_some(),
                            prepared: None,
                            epilogue: self.contraction.across_statements(),
                        },
                        name,
                        inputs: ins,
                        outputs: outs,
                        shape_only: false,
                        chain: None,
                        holds: Vec::new(),
                        defers: false,
                    };
                    alive[ci] = false;
                    alive[mi] = false;
                    alive[last] = false;
                }
                // Div(x, sqrt 2) -> Erf -> Add(1) -> Mul(x, .) -> Mul(0.5) => Gelu
                Op::Binary(BinOp::Div) => {
                    let ins = &self.nodes[i].inputs;
                    let (Some(x), Some(c)) = (ins[0], ins[1]) else {
                        continue;
                    };
                    if scalar_const(self.consts[c].as_ref()) != Some(std::f32::consts::SQRT_2) {
                        continue;
                    }
                    let Some(d) = self.nodes[i].outputs[0] else {
                        continue;
                    };
                    let Some(ei) = self.sole_reader(d, &readers, &alive) else {
                        continue;
                    };
                    if !matches!(self.nodes[ei].op, Op::Unary(UnOp::Erf)) {
                        continue;
                    }
                    let Some(e) = self.nodes[ei].outputs[0] else {
                        continue;
                    };
                    let Some(ai) = self.sole_reader(e, &readers, &alive) else {
                        continue;
                    };
                    if !matches!(self.nodes[ai].op, Op::Binary(BinOp::Add)) {
                        continue;
                    }
                    let other = if self.nodes[ai].inputs[0] == Some(e) {
                        self.nodes[ai].inputs[1]
                    } else {
                        self.nodes[ai].inputs[0]
                    };
                    if scalar_const(other.and_then(|v| self.consts[v].as_ref())) != Some(1.0) {
                        continue;
                    }
                    let Some(a) = self.nodes[ai].outputs[0] else {
                        continue;
                    };
                    let Some(m1) = self.sole_reader(a, &readers, &alive) else {
                        continue;
                    };
                    let m1ins = &self.nodes[m1].inputs;
                    if !matches!(self.nodes[m1].op, Op::Binary(BinOp::Mul))
                        || !(m1ins.contains(&Some(x)) && m1ins.contains(&Some(a)))
                    {
                        continue;
                    }
                    let Some(p) = self.nodes[m1].outputs[0] else {
                        continue;
                    };
                    let Some(m2) = self.sole_reader(p, &readers, &alive) else {
                        continue;
                    };
                    if !matches!(self.nodes[m2].op, Op::Binary(BinOp::Mul)) {
                        continue;
                    }
                    let other = if self.nodes[m2].inputs[0] == Some(p) {
                        self.nodes[m2].inputs[1]
                    } else {
                        self.nodes[m2].inputs[0]
                    };
                    if scalar_const(other.and_then(|v| self.consts[v].as_ref())) != Some(0.5) {
                        continue;
                    }
                    let outs = self.nodes[m2].outputs.clone();
                    let name = self.nodes[i].name.clone();
                    self.nodes[i] = Node {
                        op: Op::Gelu,
                        name,
                        inputs: vec![Some(x)],
                        outputs: outs,
                        shape_only: false,
                        chain: None,
                        holds: Vec::new(),
                        defers: false,
                    };
                    alive[ei] = false;
                    alive[ai] = false;
                    alive[m1] = false;
                    alive[m2] = false;
                }
                // MatMul(A, constant 2-D B) -> Add(constant [N] bias) => Gemm
                Op::MatMul {
                    alpha: 1.0,
                    trans_a: false,
                    trans_b: false,
                    ..
                } => {
                    let ins = &self.nodes[i].inputs;
                    let Some(b) = f32_const(self, ins[1]) else {
                        continue;
                    };
                    if b.shape.len() != 2 {
                        continue;
                    }
                    let Some(mo) = self.nodes[i].outputs[0] else {
                        continue;
                    };
                    let Some(ai) = self.sole_reader(mo, &readers, &alive) else {
                        continue;
                    };
                    if !matches!(self.nodes[ai].op, Op::Binary(BinOp::Add)) {
                        continue;
                    }
                    let other = if self.nodes[ai].inputs[0] == Some(mo) {
                        self.nodes[ai].inputs[1]
                    } else {
                        self.nodes[ai].inputs[0]
                    };
                    let Some(bias) = f32_const(self, other) else {
                        continue;
                    };
                    if bias.shape != [b.shape[1]] {
                        continue;
                    }
                    let ins = vec![ins[0], ins[1], other];
                    let outs = self.nodes[ai].outputs.clone();
                    let name = self.nodes[i].name.clone();
                    self.nodes[i] = Node {
                        op: Op::MatMulBias { prepared: None },
                        name,
                        inputs: ins,
                        outputs: outs,
                        shape_only: false,
                        chain: None,
                        holds: Vec::new(),
                        defers: false,
                    };
                    alive[ai] = false;
                }
                _ => {}
            }
        }
        let nodes = std::mem::take(&mut self.nodes);
        self.nodes = nodes
            .into_iter()
            .zip(alive)
            .filter(|(_, a)| *a)
            .map(|(n, _)| n)
            .collect();
    }

    /// Finds the LayerNormalization nodes ONNX Runtime 1.26.0 runs as `SkipLayerNormalization` and
    /// gives them that kernel's rounding of the sum of squares (separate under
    /// [`Contraction::Clang`], fused under [`Contraction::Gcc`]; plain LayerNormalization is fused
    /// in both). The values are unchanged otherwise: `x + skip` is the same one rounding as the Add.
    ///
    /// The condition is ORT's `SkipLayerNormFusion` (onnxruntime/core/optimizer/
    /// skip_layer_norm_fusion.cc at v1.26.0, MIT licence), which runs after ORT has already folded
    /// the dense layers' bias Adds into MatMulIntegerToFloat, as [`Model::fuse`] has here. The
    /// LayerNormalization's input 0 comes from an `Add` that
    /// * feeds nothing else (one output edge) and is not a graph output;
    /// * has float inputs whose declared shapes are both 3-D and equal dimension by dimension:
    ///   the same fixed size, or else the same symbolic name (an unnamed dimension never matches);
    ///
    /// and the LayerNormalization's scale and bias are float and 1-D. ORT reads the shapes the
    /// model file declares (`value_info`); its own shape inference adds nothing to them here.
    ///
    /// In the text encoder this picks `layer.N/output/LayerNorm` and leaves
    /// `layer.N/attention/output/LayerNorm` and the embeddings' LayerNorm plain: the attention
    /// output reaches its Add through a Reshape whose target shape is computed at run time
    /// (Shape, Gather, Concat), so the export's shape inference gave its batch and sequence
    /// dimensions fresh names (`unk__39`, `unk__40` in layer 0) that differ from the residual's
    /// (`unk__2`, `unk__3`); likewise the position embeddings (`unk__0`, `unk__1`) against the
    /// word embeddings (`batch`, `seq`). The feed-forward output keeps the names of its input, the
    /// attention block's LayerNorm, which is its residual. This matches the graph ORT 1.26.0
    /// writes at `ORT_ENABLE_ALL`: three SkipLayerNormalization and four LayerNormalization nodes.
    ///
    /// ORT's two other patterns also fold a second Add of a constant 1-D bias into the fused node
    /// (`x + skip + bias` in its own order); they need the same first Add, so the node is marked
    /// here, but that three-way sum's order is not reproduced. None of the app's graphs has such a
    /// bias Add left at this point.
    fn mark_skip_layer_norms(&mut self, declared: &HashMap<usize, Declared>) {
        let mut edges = vec![0usize; self.names.len()];
        for n in &self.nodes {
            for v in n.inputs.iter().flatten() {
                edges[*v] += 1;
            }
        }
        let graph_output = |v: usize| self.outputs.iter().any(|(o, _)| *o == v);
        let same_dims = |a: &[Dim], b: &[Dim]| {
            a.len() == 3
                && b.len() == 3
                && a.iter().zip(b).all(|(x, y)| match (x, y) {
                    (Dim::Fixed(p), Dim::Fixed(q)) => p == q,
                    (Dim::Dynamic(p), Dim::Dynamic(q)) => !p.is_empty() && p == q,
                    _ => false,
                })
        };
        let float_1d = |v: Option<usize>| {
            v.and_then(|v| self.consts[v].as_ref())
                .is_some_and(|t| t.dtype() == DType::F32 && t.shape.len() == 1)
        };
        let mut marked = Vec::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if !matches!(n.op, Op::LayerNorm { .. }) {
                continue;
            }
            let Some(x) = n.inputs.first().copied().flatten() else {
                continue;
            };
            let Some(add) = self.nodes.iter().find(|p| p.outputs.contains(&Some(x))) else {
                continue;
            };
            if !matches!(add.op, Op::Binary(BinOp::Add))
                || add
                    .outputs
                    .iter()
                    .flatten()
                    .any(|&o| edges[o] != 1 || graph_output(o))
            {
                continue;
            }
            let (Some(a), Some(b)) = (add.inputs[0], add.inputs[1]) else {
                continue;
            };
            let ok_inputs = match (declared.get(&a), declared.get(&b)) {
                (
                    Some(Declared {
                        float: true,
                        shape: Some(sa),
                    }),
                    Some(Declared {
                        float: true,
                        shape: Some(sb),
                    }),
                ) => same_dims(sa, sb),
                _ => false,
            };
            let beta = n.inputs.get(2).copied().flatten();
            if ok_inputs
                && float_1d(n.inputs.get(1).copied().flatten())
                && (beta.is_none() || float_1d(beta))
            {
                marked.push(i);
            }
        }
        let squares = self.contraction.across_statements();
        for i in marked {
            if let Op::LayerNorm { squares: s, .. } = &mut self.nodes[i].op {
                *s = squares;
            }
        }
    }

    /// A `Split` followed by float element-wise operators on its parts (and constants), ending in
    /// one value or one `Concat`: one fused pass with the same arithmetic (see `ops::region`).
    fn fuse_regions(&mut self) {
        use crate::ops::region::{Region, Src, SubNode};
        let readers = self.readers();
        let mut alive = vec![true; self.nodes.len()];
        for i in 0..self.nodes.len() {
            if !alive[i] {
                continue;
            }
            let Op::Split { axis, .. } = self.nodes[i].op else {
                continue;
            };
            let Some(x) = self.nodes[i].inputs.first().copied().flatten() else {
                continue;
            };
            let sizes = self.nodes[i].inputs.get(1).copied().flatten();
            let Some(parts) = self.nodes[i]
                .outputs
                .iter()
                .copied()
                .collect::<Option<Vec<usize>>>()
            else {
                continue;
            };
            if parts.is_empty() {
                continue;
            }
            let f32_const = |v: usize| {
                self.consts[v]
                    .as_ref()
                    .is_some_and(|t| t.dtype() == DType::F32)
            };
            // grow over the following nodes (they are in topological order)
            let mut region_vals: Vec<usize> = parts.clone();
            let mut members: Vec<usize> = Vec::new();
            for j in i + 1..self.nodes.len() {
                if !alive[j] {
                    continue;
                }
                let n = &self.nodes[j];
                if !matches!(
                    n.op,
                    Op::Binary(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div)
                ) || n.inputs.len() != 2
                    || n.outputs.len() != 1
                {
                    continue;
                }
                let (Some(a), Some(b), Some(o)) = (n.inputs[0], n.inputs[1], n.outputs[0]) else {
                    continue;
                };
                let inside = |v: usize| region_vals.contains(&v);
                let ok = |v: usize| inside(v) || f32_const(v);
                if ok(a) && ok(b) && (inside(a) || inside(b)) {
                    members.push(j);
                    region_vals.push(o);
                }
            }
            if members.is_empty() {
                continue;
            }
            let mut inner_reads: HashMap<usize, usize> = HashMap::new();
            for &j in &members {
                for v in self.nodes[j].inputs.iter().flatten() {
                    if region_vals.contains(v) {
                        *inner_reads.entry(*v).or_default() += 1;
                    }
                }
            }
            let reads_in = |v: usize| inner_reads.get(&v).copied().unwrap_or(0);
            if parts.iter().any(|&p| readers[p] != reads_in(p)) {
                continue;
            }
            let member_outs: Vec<usize> = members
                .iter()
                .filter_map(|&j| self.nodes[j].outputs[0])
                .collect();
            let leaving: Vec<usize> = member_outs
                .iter()
                .copied()
                .filter(|&v| readers[v] > reads_in(v))
                .collect();
            let (results, concat) = match leaving.len() {
                0 => continue,
                1 => (leaving, None),
                _ => {
                    // all leaving values read once more, by one Concat that reads nothing else
                    let Some(c) = (i + 1..self.nodes.len()).find(|&c| {
                        alive[c]
                            && matches!(self.nodes[c].op, Op::Concat { .. })
                            && self.nodes[c].inputs.contains(&Some(leaving[0]))
                    }) else {
                        continue;
                    };
                    let cins: Option<Vec<usize>> = self.nodes[c].inputs.iter().copied().collect();
                    let Some(cins) = cins else { continue };
                    let mut sorted = cins.clone();
                    sorted.sort_unstable();
                    sorted.dedup();
                    let mut want = leaving.clone();
                    want.sort_unstable();
                    if sorted != want
                        || cins.len() != want.len()
                        || cins.iter().any(|&v| readers[v] != reads_in(v) + 1)
                    {
                        continue;
                    }
                    (cins, Some(c))
                }
            };
            // the fused node's inputs: x, the split sizes, then the constants used
            let mut consts: Vec<usize> = Vec::new();
            for &j in &members {
                for v in self.nodes[j].inputs.iter().flatten() {
                    if !region_vals.contains(v) && !consts.contains(v) {
                        consts.push(*v);
                    }
                }
            }
            let n_in = 2 + consts.len();
            let src = |v: usize| -> Src {
                if let Some(p) = parts.iter().position(|&q| q == v) {
                    Src::Part(p)
                } else if let Some(s) = member_outs.iter().position(|&q| q == v) {
                    Src::Step(s)
                } else {
                    Src::Input(2 + consts.iter().position(|&q| q == v).unwrap_or(0))
                }
            };
            let steps: Vec<(BinOp, Src, Src)> = members
                .iter()
                .map(|&j| {
                    let n = &self.nodes[j];
                    let op = match n.op {
                        Op::Binary(b) => b,
                        _ => BinOp::Add,
                    };
                    (
                        op,
                        src(n.inputs[0].unwrap_or(0)),
                        src(n.inputs[1].unwrap_or(0)),
                    )
                })
                .collect();
            let res_steps: Vec<usize> = results
                .iter()
                .filter_map(|v| member_outs.iter().position(|q| q == v))
                .collect();
            // the original nodes for the fallback, on local value ids
            let local = |v: usize| -> usize {
                if v == x {
                    0
                } else if Some(v) == sizes {
                    1
                } else if let Some(c) = consts.iter().position(|&q| q == v) {
                    2 + c
                } else if let Some(p) = parts.iter().position(|&q| q == v) {
                    n_in + p
                } else if let Some(s) = member_outs.iter().position(|&q| q == v) {
                    n_in + parts.len() + s
                } else {
                    n_in + parts.len() + member_outs.len()
                }
            };
            let mut sub = vec![SubNode {
                op: self.nodes[i].op.clone(),
                ins: vec![Some(0), sizes.map(|_| 1)],
                outs: parts.iter().map(|&p| Some(local(p))).collect(),
            }];
            for &j in &members {
                let n = &self.nodes[j];
                sub.push(SubNode {
                    op: n.op.clone(),
                    ins: n.inputs.iter().map(|v| v.map(local)).collect(),
                    outs: n.outputs.iter().map(|v| v.map(local)).collect(),
                });
            }
            let (outputs, concat_axis, out_ids) = match concat {
                Some(c) => {
                    let Op::Concat { axis: ca } = self.nodes[c].op else {
                        continue;
                    };
                    let id = n_in + parts.len() + member_outs.len();
                    sub.push(SubNode {
                        op: self.nodes[c].op.clone(),
                        ins: self.nodes[c].inputs.iter().map(|v| v.map(local)).collect(),
                        outs: vec![Some(id)],
                    });
                    (self.nodes[c].outputs.clone(), Some(ca), vec![id])
                }
                None => (vec![Some(results[0])], None, vec![local(results[0])]),
            };
            let mut inputs = vec![Some(x), sizes];
            inputs.extend(consts.iter().map(|&c| Some(c)));
            let name = format!("{}+fused", self.nodes[i].name);
            self.nodes[i] = Node {
                op: Op::Region(Box::new(Region {
                    split_axis: axis,
                    parts: parts.len(),
                    steps,
                    results: res_steps,
                    concat_axis,
                    sub,
                    out_ids,
                })),
                name,
                inputs,
                outputs,
                shape_only: false,
                chain: None,
                holds: Vec::new(),
                defers: false,
            };
            for &j in &members {
                alive[j] = false;
            }
            if let Some(c) = concat {
                alive[c] = false;
            }
        }
        let nodes = std::mem::take(&mut self.nodes);
        self.nodes = nodes
            .into_iter()
            .zip(alive)
            .filter(|(_, a)| *a)
            .map(|(n, _)| n)
            .collect();
    }

    /// Drops nodes none of whose outputs are read.
    fn remove_dead(&mut self) {
        loop {
            let readers = self.readers();
            let before = self.nodes.len();
            self.nodes
                .retain(|n| n.outputs.iter().flatten().any(|v| readers[*v] > 0));
            if self.nodes.len() == before {
                break;
            }
        }
    }

    fn prepare(&mut self) -> Result<()> {
        for i in 0..self.nodes.len() {
            let consts: Vec<Option<&Tensor>> = self.nodes[i]
                .inputs
                .iter()
                .map(|v| v.and_then(|v| self.consts[v].as_deref()))
                .collect();
            let mut op = self.nodes[i].op.clone();
            op.prepare(&consts, &self.nodes[i].name)?;
            self.nodes[i].op = op;
        }
        Ok(())
    }

    /// Marks nodes whose outputs depend only on input shapes, and each value's last reader.
    fn plan(&mut self) {
        let nv = self.names.len();
        let mut value_static: Vec<bool> = self.consts.iter().map(|c| c.is_some()).collect();
        let mut shape_static = value_static.clone();
        for (v, _) in &self.inputs {
            shape_static[*v] = true;
        }
        for n in self.nodes.iter_mut() {
            let is_static = |v: &Option<usize>| v.is_none_or(|v| value_static[v]);
            let vs = match n.op {
                Op::Shape { .. } => n.inputs[0].is_some_and(|v| shape_static[v]),
                _ => n.inputs.iter().all(is_static),
            };
            let shape_inputs_known = n.op.shape_inputs().iter().all(|&k| {
                n.inputs
                    .get(k)
                    .copied()
                    .flatten()
                    .is_none_or(|v| value_static[v])
            });
            let ss = vs
                || (shape_inputs_known
                    && n.inputs.iter().all(|v| v.is_none_or(|v| shape_static[v])));
            n.shape_only = vs;
            for o in n.outputs.iter().flatten() {
                value_static[*o] = vs;
                shape_static[*o] = ss;
            }
        }
        let mut last = vec![0usize; nv];
        for (i, n) in self.nodes.iter().enumerate() {
            for v in n.outputs.iter().flatten() {
                last[*v] = i; // read by nobody: freed right after its node
            }
        }
        for (i, n) in self.nodes.iter().enumerate() {
            for v in n.inputs.iter().flatten().chain(&n.holds) {
                last[*v] = i;
            }
        }
        for (v, _) in &self.outputs {
            last[*v] = usize::MAX;
        }
        self.last_use = last;
    }

    /// The graph's inputs (initializers excluded).
    /// The float arithmetic this model was loaded with.
    pub fn contraction(&self) -> Contraction {
        self.contraction
    }

    pub fn inputs(&self) -> Vec<ValueInfo> {
        self.inputs.iter().map(|(_, i)| i.clone()).collect()
    }

    /// The graph's outputs.
    pub fn outputs(&self) -> Vec<ValueInfo> {
        self.outputs.iter().map(|(_, i)| i.clone()).collect()
    }

    /// Input dimensions the graph cannot exceed, as (input name, dimension, largest size), found
    /// from the graph (for the text model: `input_ids` dimension 1, 64 positions). A larger input
    /// is rejected by [`crate::Session::run`] with [`crate::Error::Input`].
    pub fn input_limits(&self) -> Vec<(String, usize, usize)> {
        self.limits
            .iter()
            .map(|&(v, d, l)| (self.names[v].clone(), d, l))
            .collect()
    }

    /// One line per node after folding and fusion: operator, name, inputs (constants with their
    /// shape), outputs. For debugging and reports.
    pub fn describe_nodes(&self) -> Vec<String> {
        let val = |v: &Option<usize>| match v {
            None => "-".to_string(),
            Some(i) => match &self.consts[*i] {
                Some(t) => format!("{}=const{:?}", self.names[*i], t.shape),
                None => self.names[*i].clone(),
            },
        };
        self.nodes
            .iter()
            .map(|n| {
                let ins: Vec<String> = n.inputs.iter().map(val).collect();
                let outs: Vec<String> = n.outputs.iter().map(val).collect();
                format!(
                    "{} {:?} ({}) -> ({})",
                    n.op.name(),
                    n.name,
                    ins.join(", "),
                    outs.join(", ")
                )
            })
            .collect()
    }

    /// Nodes left to run after folding and fusion, and the graph's node count before.
    pub fn node_counts(&self) -> (usize, usize) {
        (self.nodes.len(), self.original_nodes)
    }

    /// Bytes held by constants (weights and folded values).
    pub fn constant_bytes(&self) -> usize {
        self.consts
            .iter()
            .flatten()
            .map(|t| t.len() * t.dtype().size())
            .sum()
    }

    /// Per remaining node: its name, operator and whether it runs once per input-shape signature.
    pub fn plan_summary(&self) -> Vec<(String, &'static str, bool)> {
        self.nodes
            .iter()
            .map(|n| (n.name.clone(), n.op.name(), n.shape_only))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contraction::Rounding;

    fn shipped(name: &str) -> Vec<u8> {
        let dir = std::env::var_os("LJ_INFER_MODELS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../../../androidApp/src/main/assets/ml")
            });
        std::fs::read(dir.join(format!("{name}.onnx"))).expect("shipped model")
    }

    /// An output that leaves with a pooled buffer makes a later run allocate that buffer again: the
    /// audio model lost one of 8 MiB in every other run.
    #[test]
    fn repeated_runs_of_the_shipped_models_allocate_no_more_buffers() {
        use crate::{Options, Session, TensorView};
        let wave = vec![0.1f32; 320_000];
        let (ids, ones, zeros) = ([101i64, 2000, 2001, 102], [1i64; 4], [0i64; 4]);
        let vectors = vec![0.05f32; 2 * 384];
        let token_inputs = ["input_ids", "attention_mask", "token_type_ids"];
        let cases = [
            (
                "mnv4_audio",
                vec![("waveform", TensorView::f32(&[1, 320_000], &wave))],
            ),
            (
                "text_encoder",
                token_inputs
                    .iter()
                    .zip([&ids, &ones, &zeros])
                    .map(|(n, v)| (*n, TensorView::i64(&[1, 4], v)))
                    .collect(),
            ),
            (
                "universal_semantic_head",
                vec![("embedding", TensorView::f32(&[2, 384], &vectors))],
            ),
        ];
        for (name, inputs) in cases {
            let m = Model::from_bytes(&shipped(name)).unwrap();
            let mut s = Session::new(&m, Options { threads: 1 });
            let idle: Vec<usize> = (0..12)
                .map(|_| {
                    s.run(&inputs).unwrap();
                    s.idle_bytes()
                })
                .collect();
            // the smallest buffers still find their places in the first runs
            assert!(idle[8..].iter().all(|b| *b == idle[7]), "{name}: {idle:?}");
        }
    }

    /// (node name, sum-of-squares rounding) of every LayerNormalization.
    fn layer_norms(m: &Model) -> Vec<(String, Rounding)> {
        m.nodes
            .iter()
            .filter_map(|n| match n.op {
                Op::LayerNorm { squares, .. } => Some((n.name.clone(), squares)),
                _ => None,
            })
            .collect()
    }

    /// ORT 1.26.0 at `ORT_ENABLE_ALL` turns exactly the three feed-forward output LayerNorms of the
    /// text encoder into SkipLayerNormalization (its optimised graph has three of those and four
    /// LayerNormalization nodes); only those sum their squares separately under Clang.
    #[test]
    fn skip_layer_norms_are_the_ones_ort_fuses() {
        let bytes = shipped("text_encoder");
        let clang = Model::from_bytes_with(&bytes, Contraction::Clang).unwrap();
        let lns = layer_norms(&clang);
        assert_eq!(lns.len(), 7, "{lns:?}");
        for (name, squares) in &lns {
            let skip = name.contains("/output/LayerNorm/") && !name.contains("/attention/");
            let want = if skip {
                Rounding::Separate
            } else {
                Rounding::Fused
            };
            assert_eq!(*squares, want, "{name}");
        }
        assert_eq!(
            lns.iter().filter(|(_, s)| *s == Rounding::Separate).count(),
            3
        );
        let gcc = Model::from_bytes_with(&bytes, Contraction::Gcc).unwrap();
        assert!(layer_norms(&gcc).iter().all(|(_, s)| *s == Rounding::Fused));
        assert_eq!(gcc.contraction(), Contraction::Gcc);
        assert_eq!(clang.contraction(), Contraction::Clang);
    }

    /// The other two switch-dependent operators take the model's arithmetic.
    #[test]
    fn reduce_l2_and_matmul_integer_to_float_follow_the_model() {
        for (c, want) in [
            (Contraction::Clang, Rounding::Separate),
            (Contraction::Gcc, Rounding::Fused),
        ] {
            let head = Model::from_bytes_with(&shipped("universal_semantic_head"), c).unwrap();
            let l2: Vec<Rounding> = head
                .nodes
                .iter()
                .filter_map(|n| match n.op {
                    Op::ReduceL2 { squares, .. } => Some(squares),
                    _ => None,
                })
                .collect();
            assert_eq!(l2, [want]);
            let text = Model::from_bytes_with(&shipped("text_encoder"), c).unwrap();
            let epilogues: Vec<Rounding> = text
                .nodes
                .iter()
                .filter_map(|n| match n.op {
                    Op::MatMulIntegerToFloat { epilogue, .. } => Some(epilogue),
                    _ => None,
                })
                .collect();
            assert!(!epilogues.is_empty() && epilogues.iter().all(|e| *e == want));
        }
    }
}
