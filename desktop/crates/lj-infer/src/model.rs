// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Loading: parse, check every operator and attribute, fold constants, fuse what ONNX Runtime fuses,
//! prepare weights, and plan which values only depend on input shapes.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::error::{Error, Result};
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
}

/// A loaded, checked and prepared model. Immutable; any number of sessions can share it.
#[derive(Debug)]
pub struct Model {
    pub(crate) names: Vec<String>,
    pub(crate) consts: Vec<Option<Arc<Tensor>>>,
    pub(crate) nodes: Vec<Node>,
    pub(crate) inputs: Vec<(usize, ValueInfo)>,
    pub(crate) outputs: Vec<(usize, ValueInfo)>,
    /// Index of the last node reading each value; `usize::MAX` for graph outputs (never freed).
    pub(crate) last_use: Vec<usize>,
    /// Number of graph nodes before folding and fusion, for reports.
    pub(crate) original_nodes: usize,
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
    /// Reads and loads a model file.
    pub fn load(path: impl AsRef<Path>) -> Result<Model> {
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
        Model::from_bytes(&bytes)
    }

    /// Loads a model from its bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Model> {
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
            let op = Op::parse(n, opset)?;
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

        let mut m = Model {
            names,
            consts,
            nodes,
            inputs,
            outputs,
            last_use: Vec::new(),
            original_nodes,
        };
        m.fold_constants()?;
        m.fuse();
        m.remove_dead();
        m.prepare()?;
        m.plan();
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
    /// the arithmetic. Fusions that do not change a single bit (e.g. Add + LayerNormalization into
    /// SkipLayerNormalization, or a scalar Mul after a one-block MatMul into its alpha) are not needed.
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
                        },
                        name,
                        inputs: ins,
                        outputs: outs,
                        shape_only: false,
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
                        op: Op::MatMulBias,
                        name,
                        inputs: ins,
                        outputs: outs,
                        shape_only: false,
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
            for v in n.inputs.iter().flatten() {
                last[*v] = i;
            }
        }
        for (v, _) in &self.outputs {
            last[*v] = usize::MAX;
        }
        self.last_use = last;
    }

    /// The graph's inputs (initializers excluded).
    pub fn inputs(&self) -> Vec<ValueInfo> {
        self.inputs.iter().map(|(_, i)| i.clone()).collect()
    }

    /// The graph's outputs.
    pub fn outputs(&self) -> Vec<ValueInfo> {
        self.outputs.iter().map(|(_, i)| i.clone()).collect()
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
