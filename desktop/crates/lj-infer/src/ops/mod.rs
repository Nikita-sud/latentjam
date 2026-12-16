// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Operators: attribute parsing and validation at load time, and the kernels.

pub(crate) mod broadcast;
pub(crate) mod elementwise;
pub(crate) mod igemm;
#[cfg(test)]
mod log_bits;
pub mod mathfn;
pub(crate) mod matmul;
pub(crate) mod nn;
pub(crate) mod pool;
pub mod q4;
pub(crate) mod qconv;
pub(crate) mod quant;
pub(crate) mod region;
pub(crate) mod requant;
pub(crate) mod shape;
pub mod simd;

use std::sync::Arc;

use crate::contraction::{Contraction, Rounding};
use crate::error::{Error, Result};
use crate::proto::{AttrValue, AttributeProto, NodeProto};
use crate::tensor::{DType, Tensor};
use pool::Pool;

/// Multiply-adds (or element operations) one extra float thread must get before waking it pays
/// off (measured on the session's parked worker threads).
pub(crate) const FLOAT_WORK_PER_THREAD: usize = 1 << 19;
/// The same for int8 dot-product work, which runs about four times faster.
pub(crate) const INT_WORK_PER_THREAD: usize = 1 << 22;

/// How many threads to use for `work` multiply-adds split into `units` independent parts.
pub(crate) fn threads_for(threads: usize, units: usize, work: usize, per_thread: usize) -> usize {
    threads.min(units).min(work / per_thread.max(1)).max(1)
}

/// Per-run state handed to kernels.
pub(crate) struct Ctx<'a> {
    pub pool: &'a mut Pool,
    /// The most threads an operator may use (the caller's setting).
    pub threads: usize,
    /// The session's persistent threads.
    pub workers: &'a mut crate::workers::Workers,
}

/// Attribute access with load-time checking of names and kinds.
pub(crate) struct Attrs<'a> {
    op: String,
    list: &'a [AttributeProto],
}

impl<'a> Attrs<'a> {
    pub(crate) fn new(node: &'a NodeProto, allowed: &[&str]) -> Result<Self> {
        let op = format!(
            "{}{}",
            if node.domain.is_empty() {
                String::new()
            } else {
                format!("{}:", node.domain)
            },
            node.op_type
        );
        for a in &node.attributes {
            if !allowed.contains(&a.name.as_str()) {
                return Err(Error::Unsupported(format!(
                    "attribute {:?} of operator {op} (node {:?})",
                    a.name, node.name
                )));
            }
            if let AttrValue::Other(k) = a.value {
                return Err(Error::Unsupported(format!(
                    "attribute {:?} of operator {op} has an unsupported kind ({k})",
                    a.name
                )));
            }
        }
        Ok(Attrs {
            op,
            list: &node.attributes,
        })
    }

    fn get(&self, name: &str) -> Option<&'a AttrValue> {
        self.list.iter().find(|a| a.name == name).map(|a| &a.value)
    }

    fn kind_err<T>(&self, name: &str, want: &str) -> Result<T> {
        Err(Error::Invalid(format!(
            "attribute {name:?} of {} must be {want}",
            self.op
        )))
    }

    pub(crate) fn int(&self, name: &str, default: i64) -> Result<i64> {
        match self.get(name) {
            None => Ok(default),
            Some(AttrValue::Int(v)) => Ok(*v),
            Some(_) => self.kind_err(name, "an int"),
        }
    }

    pub(crate) fn float(&self, name: &str, default: f32) -> Result<f32> {
        match self.get(name) {
            None => Ok(default),
            Some(AttrValue::Float(v)) => Ok(*v),
            Some(_) => self.kind_err(name, "a float"),
        }
    }

    pub(crate) fn ints(&self, name: &str) -> Result<Option<Vec<i64>>> {
        match self.get(name) {
            None => Ok(None),
            Some(AttrValue::Ints(v)) => Ok(Some(v.clone())),
            Some(_) => self.kind_err(name, "a list of ints"),
        }
    }

    pub(crate) fn string(&self, name: &str, default: &str) -> Result<String> {
        match self.get(name) {
            None => Ok(default.to_string()),
            Some(AttrValue::String(v)) => Ok(String::from_utf8_lossy(v).into_owned()),
            Some(_) => self.kind_err(name, "a string"),
        }
    }

    pub(crate) fn tensor(&self, name: &str) -> Result<Option<Tensor>> {
        match self.get(name) {
            None => Ok(None),
            Some(AttrValue::Tensor(t)) => Ok(Some(Tensor::from_proto(t)?)),
            Some(_) => self.kind_err(name, "a tensor"),
        }
    }

    pub(crate) fn unsupported<T>(&self, what: String) -> Result<T> {
        Err(Error::Unsupported(format!("{} with {what}", self.op)))
    }
}

/// Element-wise binary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Equal,
    And,
    GreaterOrEqual,
}

/// Element-wise unary operators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnOp {
    Relu,
    Erf,
    Log,
    Sigmoid,
}

/// Padding modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PadMode {
    Constant,
    Reflect,
    Edge,
}

/// One operator with its parsed attributes. Weights prepared at load time live inside.
#[derive(Debug, Clone)]
pub(crate) enum Op {
    Binary(BinOp),
    Unary(UnOp),
    Where,
    Cast {
        to: DType,
    },
    Clip,
    Shape {
        start: i64,
        end: Option<i64>,
    },
    Gather {
        axis: i64,
    },
    Unsqueeze {
        axes: Option<Vec<i64>>,
    },
    Concat {
        axis: i64,
    },
    Slice,
    Reshape {
        allowzero: bool,
    },
    Transpose {
        perm: Option<Vec<i64>>,
    },
    Expand,
    Flatten {
        axis: i64,
    },
    Range,
    ConstantOfShape {
        value: Tensor,
    },
    Pad {
        mode: PadMode,
    },
    Split {
        axis: i64,
        num_outputs: Option<i64>,
    },
    Identity,
    /// `MatMul`; also com.microsoft `FusedMatMul` (alpha, transposes), and `MatMul` followed by a
    /// scalar `Mul` that ORT folds into alpha.
    MatMul {
        alpha: f32,
        trans_a: bool,
        trans_b: bool,
        packed_b: bool,
        /// A constant 2-D B packed at load time.
        prepared: Option<Arc<matmul::FloatB>>,
    },
    /// `MatMul` with a constant 2-D B followed by `Add` of a 1-D bias, which ORT turns into `Gemm`:
    /// the bias is accumulated first, then every K block.
    MatMulBias {
        prepared: Option<Arc<matmul::FloatB>>,
    },
    /// A split followed by float element-wise operators, fused into one pass (same arithmetic).
    Region(Box<region::Region>),
    Softmax {
        axis: i64,
    },
    /// `LayerNormalization`; `squares` is how the sum of squares rounds, decided at load: fused,
    /// except under [`Contraction::Clang`](crate::Contraction) for a node ONNX Runtime runs as
    /// `SkipLayerNormalization` (see `Model::mark_skip_layer_norms`).
    LayerNorm {
        axis: i64,
        epsilon: f32,
        squares: Rounding,
    },
    /// `ReduceL2`; `squares` follows the model's [`Contraction`](crate::Contraction).
    ReduceL2 {
        axes: Option<Vec<i64>>,
        keepdims: bool,
        noop_with_empty_axes: bool,
        squares: Rounding,
    },
    GlobalAveragePool,
    /// com.microsoft `Gelu` (the erf form), which ORT builds from Div-Erf-Add-Mul-Mul.
    Gelu,
    QuantizeLinear {
        axis: i64,
    },
    DequantizeLinear {
        axis: i64,
    },
    DynamicQuantizeLinear,
    MatMulInteger {
        prepared: Option<Arc<matmul::IntB>>,
    },
    /// `MatMulInteger` + `Cast` + `Mul` by a scale (+ `Add` of a bias), which ORT fuses into
    /// `MatMulIntegerToFloat`. `epilogue` follows the model's [`Contraction`](crate::Contraction):
    /// `float(acc) * scale + bias` with two roundings (Clang, the phone; the same bits as the
    /// unfused nodes) or one, `fma(float(acc), scale, bias)` (GCC).
    MatMulIntegerToFloat {
        has_bias: bool,
        prepared: Option<Arc<matmul::IntB>>,
        epilogue: Rounding,
    },
    GatherBlockQuantized {
        bits: i64,
        block_size: i64,
        gather_axis: i64,
        quantize_axis: i64,
    },
    QLinearAdd,
    QLinearConv(Box<qconv::ConvAttrs>, Option<Arc<qconv::Prepared>>),
    Q4Conv1x1 {
        n: i64,
        block: i64,
        prepared: Option<Arc<q4::Prepared>>,
    },
}

impl Op {
    /// Parses and validates one node. `opset` is the default-domain opset version; `contraction`
    /// the model's float arithmetic (it fixes the rounding of the nodes that depend on it alone).
    pub(crate) fn parse(node: &NodeProto, opset: i64, contraction: Contraction) -> Result<Op> {
        let d = node.domain.as_str();
        let t = node.op_type.as_str();
        let unknown = || {
            Error::Unsupported(format!(
                "operator {}{t} (node {:?})",
                if d.is_empty() {
                    String::new()
                } else {
                    format!("{d}:")
                },
                node.name
            ))
        };
        let none: &[&str] = &[];
        if d.is_empty() || d == "ai.onnx" {
            Ok(match t {
                "Add" | "Sub" | "Mul" | "Div" | "Equal" | "And" | "GreaterOrEqual" => {
                    Attrs::new(node, none)?;
                    Op::Binary(match t {
                        "Add" => BinOp::Add,
                        "Sub" => BinOp::Sub,
                        "Mul" => BinOp::Mul,
                        "Div" => BinOp::Div,
                        "Equal" => BinOp::Equal,
                        "And" => BinOp::And,
                        _ => BinOp::GreaterOrEqual,
                    })
                }
                "Relu" | "Erf" | "Log" | "Sigmoid" => {
                    Attrs::new(node, none)?;
                    Op::Unary(match t {
                        "Relu" => UnOp::Relu,
                        "Erf" => UnOp::Erf,
                        "Log" => UnOp::Log,
                        _ => UnOp::Sigmoid,
                    })
                }
                "Where" => {
                    Attrs::new(node, none)?;
                    Op::Where
                }
                "Identity" => {
                    Attrs::new(node, none)?;
                    Op::Identity
                }
                "Cast" => {
                    let a = Attrs::new(node, &["to", "saturate"])?;
                    let code = a.int("to", 0)? as i32;
                    let to = DType::from_onnx(code).ok_or_else(|| {
                        Error::Unsupported(format!(
                            "Cast to {} (node {:?})",
                            DType::onnx_name(code),
                            node.name
                        ))
                    })?;
                    if to == DType::F16 {
                        return a.unsupported("to = FLOAT16".into());
                    }
                    Op::Cast { to }
                }
                "Clip" => {
                    Attrs::new(node, none)?;
                    Op::Clip
                }
                "Shape" => {
                    let a = Attrs::new(node, &["start", "end"])?;
                    let end = if node.attributes.iter().any(|x| x.name == "end") {
                        Some(a.int("end", 0)?)
                    } else {
                        None
                    };
                    Op::Shape {
                        start: a.int("start", 0)?,
                        end,
                    }
                }
                "Gather" => Op::Gather {
                    axis: Attrs::new(node, &["axis"])?.int("axis", 0)?,
                },
                "Unsqueeze" => {
                    let a = Attrs::new(node, &["axes"])?;
                    Op::Unsqueeze {
                        axes: a.ints("axes")?,
                    }
                }
                "Concat" => Op::Concat {
                    axis: Attrs::new(node, &["axis"])?.int("axis", 0)?,
                },
                "Slice" => {
                    Attrs::new(node, none)?;
                    Op::Slice
                }
                "Reshape" => Op::Reshape {
                    allowzero: Attrs::new(node, &["allowzero"])?.int("allowzero", 0)? != 0,
                },
                "Transpose" => Op::Transpose {
                    perm: Attrs::new(node, &["perm"])?.ints("perm")?,
                },
                "Expand" => {
                    Attrs::new(node, none)?;
                    Op::Expand
                }
                "Flatten" => Op::Flatten {
                    axis: Attrs::new(node, &["axis"])?.int("axis", 1)?,
                },
                "Range" => {
                    Attrs::new(node, none)?;
                    Op::Range
                }
                "ConstantOfShape" => {
                    let a = Attrs::new(node, &["value"])?;
                    let value = a
                        .tensor("value")?
                        .unwrap_or(Tensor::from_f32(vec![1], vec![0.0])?);
                    if value.len() != 1 || value.dtype() == DType::F16 {
                        return a.unsupported("a value that is not one element".into());
                    }
                    Op::ConstantOfShape { value }
                }
                "Pad" => {
                    let a = Attrs::new(node, &["mode"])?;
                    let mode = match a.string("mode", "constant")?.as_str() {
                        "constant" => PadMode::Constant,
                        "reflect" => PadMode::Reflect,
                        "edge" => PadMode::Edge,
                        m => return a.unsupported(format!("mode {m:?}")),
                    };
                    Op::Pad { mode }
                }
                "Split" => {
                    let a = Attrs::new(node, &["axis", "num_outputs"])?;
                    let num_outputs = if node.attributes.iter().any(|x| x.name == "num_outputs") {
                        Some(a.int("num_outputs", 0)?)
                    } else {
                        None
                    };
                    Op::Split {
                        axis: a.int("axis", 0)?,
                        num_outputs,
                    }
                }
                "MatMul" => {
                    Attrs::new(node, none)?;
                    Op::MatMul {
                        alpha: 1.0,
                        trans_a: false,
                        trans_b: false,
                        packed_b: false,
                        prepared: None,
                    }
                }
                "Softmax" => {
                    let a = Attrs::new(node, &["axis"])?;
                    if opset < 13 {
                        return a.unsupported(format!("opset {opset} semantics"));
                    }
                    Op::Softmax {
                        axis: a.int("axis", -1)?,
                    }
                }
                "LayerNormalization" => {
                    let a = Attrs::new(node, &["axis", "epsilon", "stash_type"])?;
                    if a.int("stash_type", 1)? != 1 {
                        return a.unsupported("stash_type other than 1".into());
                    }
                    if node.outputs.iter().skip(1).any(|o| !o.is_empty()) {
                        return a.unsupported("the optional Mean / InvStdDev outputs".into());
                    }
                    Op::LayerNorm {
                        axis: a.int("axis", -1)?,
                        epsilon: a.float("epsilon", 1e-5)?,
                        // a plain LayerNormalization fuses in both builds; the load marks the
                        // nodes ORT turns into SkipLayerNormalization
                        squares: Rounding::Fused,
                    }
                }
                "ReduceL2" => {
                    let a = Attrs::new(node, &["axes", "keepdims", "noop_with_empty_axes"])?;
                    Op::ReduceL2 {
                        axes: a.ints("axes")?,
                        keepdims: a.int("keepdims", 1)? != 0,
                        noop_with_empty_axes: a.int("noop_with_empty_axes", 0)? != 0,
                        squares: contraction.across_statements(),
                    }
                }
                "GlobalAveragePool" => {
                    Attrs::new(node, none)?;
                    Op::GlobalAveragePool
                }
                "QuantizeLinear" => {
                    let a = Attrs::new(
                        node,
                        &[
                            "axis",
                            "saturate",
                            "block_size",
                            "output_dtype",
                            "precision",
                        ],
                    )?;
                    if a.int("block_size", 0)? != 0 {
                        return a.unsupported("block_size".into());
                    }
                    if a.int("output_dtype", 0)? != 0 {
                        return a.unsupported("output_dtype".into());
                    }
                    if a.int("precision", 0)? != 0 {
                        return a.unsupported("precision".into());
                    }
                    Op::QuantizeLinear {
                        axis: a.int("axis", 1)?,
                    }
                }
                "DequantizeLinear" => {
                    let a = Attrs::new(node, &["axis", "block_size", "output_dtype"])?;
                    if a.int("block_size", 0)? != 0 {
                        return a.unsupported("block_size".into());
                    }
                    if a.int("output_dtype", 0)? != 0 {
                        return a.unsupported("output_dtype".into());
                    }
                    Op::DequantizeLinear {
                        axis: a.int("axis", 1)?,
                    }
                }
                "DynamicQuantizeLinear" => {
                    Attrs::new(node, none)?;
                    Op::DynamicQuantizeLinear
                }
                "MatMulInteger" => {
                    Attrs::new(node, none)?;
                    Op::MatMulInteger { prepared: None }
                }
                "Constant" => {
                    return Err(Error::Invalid("Constant is folded before parsing".into()))
                }
                _ => return Err(unknown()),
            })
        } else if d == "com.microsoft" {
            Ok(match t {
                "FusedMatMul" => {
                    let a = Attrs::new(
                        node,
                        &["alpha", "transA", "transB", "transBatchA", "transBatchB"],
                    )?;
                    if a.int("transBatchA", 0)? != 0 || a.int("transBatchB", 0)? != 0 {
                        return a.unsupported("transBatchA / transBatchB".into());
                    }
                    Op::MatMul {
                        alpha: a.float("alpha", 1.0)?,
                        trans_a: a.int("transA", 0)? != 0,
                        trans_b: a.int("transB", 0)? != 0,
                        packed_b: false,
                        prepared: None,
                    }
                }
                "QLinearAdd" => {
                    Attrs::new(node, none)?;
                    Op::QLinearAdd
                }
                "QLinearConv" => {
                    let a = Attrs::new(
                        node,
                        &[
                            "auto_pad",
                            "dilations",
                            "group",
                            "kernel_shape",
                            "pads",
                            "strides",
                            "channels_last",
                        ],
                    )?;
                    Op::QLinearConv(Box::new(qconv::ConvAttrs::parse(&a)?), None)
                }
                "GatherBlockQuantized" => {
                    let a = Attrs::new(
                        node,
                        &["bits", "block_size", "gather_axis", "quantize_axis"],
                    )?;
                    let bits = a.int("bits", 4)?;
                    let block_size = a.int("block_size", 128)?;
                    if bits != 4 && bits != 8 {
                        return a.unsupported(format!("bits = {bits}"));
                    }
                    if block_size < 16 || (block_size & (block_size - 1)) != 0 {
                        return a.unsupported(format!("block_size = {block_size}"));
                    }
                    Op::GatherBlockQuantized {
                        bits,
                        block_size,
                        gather_axis: a.int("gather_axis", 0)?,
                        quantize_axis: a.int("quantize_axis", 1)?,
                    }
                }
                _ => return Err(unknown()),
            })
        } else if d == "latentjam" {
            match t {
                "Q4Conv1x1" => {
                    let a = Attrs::new(node, &["n", "block"])?;
                    let n = a.int("n", 0)?;
                    let block = a.int("block", 0)?;
                    if n <= 0 {
                        return Err(Error::Invalid(format!(
                            "Q4Conv1x1 node {:?}: n must be positive",
                            node.name
                        )));
                    }
                    if block != 0 && block != 32 {
                        return Err(Error::Invalid(format!(
                            "Q4Conv1x1 node {:?}: block must be 0 or 32",
                            node.name
                        )));
                    }
                    Ok(Op::Q4Conv1x1 {
                        n,
                        block,
                        prepared: None,
                    })
                }
                _ => Err(unknown()),
            }
        } else {
            Err(Error::Unsupported(format!(
                "operator domain {d:?} (operator {t}, node {:?})",
                node.name
            )))
        }
    }

    /// A short name for traces and timing tables.
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Op::Binary(b) => match b {
                BinOp::Add => "Add",
                BinOp::Sub => "Sub",
                BinOp::Mul => "Mul",
                BinOp::Div => "Div",
                BinOp::Equal => "Equal",
                BinOp::And => "And",
                BinOp::GreaterOrEqual => "GreaterOrEqual",
            },
            Op::Unary(u) => match u {
                UnOp::Relu => "Relu",
                UnOp::Erf => "Erf",
                UnOp::Log => "Log",
                UnOp::Sigmoid => "Sigmoid",
            },
            Op::Where => "Where",
            Op::Cast { .. } => "Cast",
            Op::Clip => "Clip",
            Op::Shape { .. } => "Shape",
            Op::Gather { .. } => "Gather",
            Op::Unsqueeze { .. } => "Unsqueeze",
            Op::Concat { .. } => "Concat",
            Op::Slice => "Slice",
            Op::Reshape { .. } => "Reshape",
            Op::Transpose { .. } => "Transpose",
            Op::Expand => "Expand",
            Op::Flatten { .. } => "Flatten",
            Op::Range => "Range",
            Op::ConstantOfShape { .. } => "ConstantOfShape",
            Op::Pad { .. } => "Pad",
            Op::Split { .. } => "Split",
            Op::Identity => "Identity",
            Op::MatMul { .. } => "MatMul",
            Op::MatMulBias { .. } => "MatMul+Add(Gemm)",
            Op::Region(_) => "Split+Elementwise(fused)",
            Op::Softmax { .. } => "Softmax",
            Op::LayerNorm { .. } => "LayerNormalization",
            Op::ReduceL2 { .. } => "ReduceL2",
            Op::GlobalAveragePool => "GlobalAveragePool",
            Op::Gelu => "Gelu(fused)",
            Op::QuantizeLinear { .. } => "QuantizeLinear",
            Op::DequantizeLinear { .. } => "DequantizeLinear",
            Op::DynamicQuantizeLinear => "DynamicQuantizeLinear",
            Op::MatMulInteger { .. } => "MatMulInteger",
            Op::MatMulIntegerToFloat { .. } => "MatMulIntegerToFloat(fused)",
            Op::GatherBlockQuantized { .. } => "GatherBlockQuantized",
            Op::QLinearAdd => "QLinearAdd",
            Op::QLinearConv(..) => "QLinearConv",
            Op::Q4Conv1x1 { .. } => "Q4Conv1x1",
        }
    }

    /// Input indices whose *values* decide the output shape (they must be known to plan shapes).
    pub(crate) fn shape_inputs(&self) -> &'static [usize] {
        match self {
            Op::Unsqueeze { axes: None } => &[1],
            Op::Slice => &[1, 2, 3, 4],
            Op::Reshape { .. } | Op::Expand | Op::ConstantOfShape { .. } => &[1],
            Op::Range => &[0, 1, 2],
            Op::Pad { .. } => &[1, 3],
            Op::Split { .. } => &[1],
            Op::ReduceL2 { axes: None, .. } => &[1],
            Op::Gather { .. } => &[],
            _ => &[],
        }
    }

    /// Prepares weights that are constant inputs (unpacking, requantisation scales).
    pub(crate) fn prepare(&mut self, consts: &[Option<&Tensor>], node_name: &str) -> Result<()> {
        match self {
            Op::Q4Conv1x1 { n, block, prepared } => {
                let Some(w) = consts.get(3).copied().flatten() else {
                    return Err(Error::Unsupported(format!(
                        "Q4Conv1x1 node {node_name:?} with non-constant weights"
                    )));
                };
                *prepared = Some(Arc::new(q4::Prepared::new(
                    w,
                    *n as usize,
                    *block as usize,
                )?));
            }
            Op::MatMulInteger { prepared } | Op::MatMulIntegerToFloat { prepared, .. } => {
                *prepared = matmul::IntB::prepare(
                    consts.get(1).copied().flatten(),
                    consts.get(3).copied().flatten(),
                    consts.len() > 3,
                )
                .map(Arc::new);
            }
            Op::MatMul {
                packed_b,
                prepared,
                trans_b,
                ..
            } => {
                let b = consts
                    .get(1)
                    .copied()
                    .flatten()
                    .filter(|b| b.shape.len() == 2);
                *packed_b = b.is_some();
                *prepared = b
                    .and_then(|b| matmul::FloatB::prepare(b, *trans_b))
                    .map(Arc::new);
            }
            Op::MatMulBias { prepared } => {
                let b = consts
                    .get(1)
                    .copied()
                    .flatten()
                    .filter(|b| b.shape.len() == 2);
                *prepared = b
                    .and_then(|b| matmul::FloatB::prepare(b, false))
                    .map(Arc::new);
            }
            Op::QLinearConv(attrs, prepared) => {
                *prepared = Some(Arc::new(qconv::Prepared::new(attrs, consts, node_name)?));
            }
            _ => {}
        }
        Ok(())
    }

    /// Runs the operator.
    pub(crate) fn exec(
        &self,
        inputs: &[Option<&Tensor>],
        nout: usize,
        ctx: &mut Ctx,
    ) -> Result<Vec<Tensor>> {
        let get = |i: usize| -> Result<&Tensor> {
            inputs.get(i).copied().flatten().ok_or_else(|| {
                Error::Runtime(format!("{}: required input {i} is missing", self.name()))
            })
        };
        let opt = |i: usize| -> Option<&Tensor> { inputs.get(i).copied().flatten() };
        let one = |t: Tensor| Ok(vec![t]);
        match self {
            Op::Binary(b) => one(elementwise::binary(*b, get(0)?, get(1)?, ctx)?),
            Op::Unary(u) => one(elementwise::unary(*u, get(0)?, ctx)?),
            Op::Where => one(elementwise::where_(get(0)?, get(1)?, get(2)?, ctx)?),
            Op::Cast { to } => one(elementwise::cast(get(0)?, *to, ctx)?),
            Op::Clip => one(elementwise::clip(get(0)?, opt(1), opt(2), ctx)?),
            Op::Shape { start, end } => one(shape::shape(get(0)?, *start, *end)?),
            Op::Gather { axis } => one(shape::gather(get(0)?, get(1)?, *axis, ctx)?),
            Op::Unsqueeze { axes } => one(shape::unsqueeze(get(0)?, axes.as_deref(), opt(1), ctx)?),
            Op::Concat { axis } => {
                let all: Vec<&Tensor> = inputs.iter().filter_map(|x| *x).collect();
                one(shape::concat(&all, *axis, ctx)?)
            }
            Op::Slice => one(shape::slice(
                get(0)?,
                get(1)?,
                get(2)?,
                opt(3),
                opt(4),
                ctx,
            )?),
            Op::Reshape { allowzero } => one(shape::reshape(get(0)?, get(1)?, *allowzero, ctx)?),
            Op::Transpose { perm } => one(shape::transpose(get(0)?, perm.as_deref(), ctx)?),
            Op::Expand => one(shape::expand(get(0)?, get(1)?, ctx)?),
            Op::Flatten { axis } => one(shape::flatten(get(0)?, *axis, ctx)?),
            Op::Range => one(shape::range(get(0)?, get(1)?, get(2)?)?),
            Op::ConstantOfShape { value } => one(shape::constant_of_shape(get(0)?, value)?),
            Op::Pad { mode } => one(shape::pad(get(0)?, get(1)?, opt(2), opt(3), *mode, ctx)?),
            Op::Split { axis, num_outputs } => {
                shape::split(get(0)?, opt(1), *axis, *num_outputs, nout, ctx)
            }
            Op::Identity => one(shape::copy(get(0)?, ctx)),
            Op::MatMul {
                alpha,
                trans_a,
                trans_b,
                packed_b,
                prepared,
            } => one(matmul::matmul(
                get(0)?,
                get(1)?,
                *alpha,
                *trans_a,
                *trans_b,
                *packed_b,
                prepared.as_deref(),
                ctx,
            )?),
            Op::MatMulBias { prepared } => one(matmul::matmul_bias(
                get(0)?,
                get(1)?,
                get(2)?,
                prepared.as_deref(),
                ctx,
            )?),
            Op::Region(r) => r.exec(inputs, nout, ctx),
            Op::Softmax { axis } => one(nn::softmax(get(0)?, *axis, ctx)?),
            Op::LayerNorm {
                axis,
                epsilon,
                squares,
            } => one(nn::layer_norm(
                get(0)?,
                get(1)?,
                opt(2),
                *axis,
                *epsilon,
                *squares,
                ctx,
            )?),
            Op::ReduceL2 {
                axes,
                keepdims,
                noop_with_empty_axes,
                squares,
            } => one(nn::reduce_l2(
                get(0)?,
                axes.as_deref(),
                opt(1),
                *keepdims,
                *noop_with_empty_axes,
                *squares,
                ctx,
            )?),
            Op::GlobalAveragePool => one(nn::global_average_pool(get(0)?, ctx)?),
            Op::Gelu => one(nn::gelu(get(0)?, ctx)?),
            Op::QuantizeLinear { axis } => one(quant::quantize_linear(
                get(0)?,
                get(1)?,
                opt(2),
                *axis,
                ctx,
            )?),
            Op::DequantizeLinear { axis } => one(quant::dequantize_linear(
                get(0)?,
                get(1)?,
                opt(2),
                *axis,
                ctx,
            )?),
            Op::DynamicQuantizeLinear => quant::dynamic_quantize_linear(get(0)?, ctx),
            Op::MatMulInteger { prepared } => one(matmul::matmul_integer(
                get(0)?,
                get(1)?,
                opt(2),
                opt(3),
                prepared.as_deref(),
                ctx,
            )?),
            Op::MatMulIntegerToFloat {
                has_bias,
                prepared,
                epilogue,
            } => one(matmul::matmul_integer_to_float(
                get(0)?,
                get(1)?,
                opt(2),
                opt(3),
                prepared.as_deref(),
                get(4)?,
                if *has_bias { Some(get(5)?) } else { None },
                *epilogue,
                ctx,
            )?),
            Op::GatherBlockQuantized {
                bits,
                block_size,
                gather_axis,
                quantize_axis,
            } => one(quant::gather_block_quantized(
                get(0)?,
                get(1)?,
                get(2)?,
                opt(3),
                *bits,
                *block_size,
                *gather_axis,
                *quantize_axis,
                ctx,
            )?),
            Op::QLinearAdd => one(quant::qlinear_add(
                [
                    get(0)?,
                    get(1)?,
                    opt(2)
                        .ok_or_else(|| Error::Runtime("QLinearAdd: A zero point missing".into()))?,
                ],
                [
                    get(3)?,
                    get(4)?,
                    opt(5)
                        .ok_or_else(|| Error::Runtime("QLinearAdd: B zero point missing".into()))?,
                ],
                get(6)?,
                opt(7),
                ctx,
            )?),
            Op::QLinearConv(attrs, prepared) => one(qconv::qlinear_conv(
                attrs,
                prepared.as_deref(),
                inputs,
                ctx,
            )?),
            Op::Q4Conv1x1 { prepared, .. } => {
                let p = prepared
                    .as_deref()
                    .ok_or_else(|| Error::Runtime("Q4Conv1x1 weights not prepared".into()))?;
                one(q4::run(
                    p,
                    get(0)?,
                    get(1)?,
                    get(2)?,
                    get(4)?,
                    get(5)?,
                    ctx,
                )?)
            }
        }
    }
}
