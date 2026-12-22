// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `lj-infer`: a small ONNX interpreter for LatentJam's three on-device models (the audio encoder,
//! the text encoder and the semantic head), written to compute what ONNX Runtime 1.26 computes with
//! the app's settings (`ORT_ENABLE_ALL`, one intra-op thread), bit for bit where that was reached.
//!
//! ```no_run
//! use lj_infer::{Model, Options, Session, TensorView};
//! let model = Model::load("universal_semantic_head.onnx")?;
//! let mut session = Session::new(&model, Options::default());
//! let x = vec![0.0f32; 960];
//! let out = session.run(&[("embedding", TensorView::f32(&[1, 960], &x))])?;
//! println!("{:?}", out[0].1.as_f32());
//! # Ok::<(), lj_infer::Error>(())
//! ```
//!
//! The float arithmetic is chosen when a model loads ([`Contraction`]): by default what Android's
//! ONNX Runtime computes (a Clang build, the phone), or what the Linux pip wheel computes (a GCC
//! build, [`Model::load_with`] with [`Contraction::Gcc`]), against which the engine was first
//! proven bit for bit. They differ in the last bit of three operators.
//!
//! Only the operators these graphs use are implemented; anything else (an operator, an attribute,
//! a data type) is rejected when the model loads, with an error that names it.

// Index loops are kept where they follow the formulas of the specification or of the reference code.
#![allow(clippy::needless_range_loop)]
mod contraction;
mod error;
#[cfg(feature = "kernel-bench")]
pub mod kernel_bench;
mod model;
pub mod ops;
mod proto;
mod session;
mod tensor;
mod workers;

pub use contraction::Contraction;
pub use error::{Error, Result};
pub use model::{Dim, Model, ValueInfo};
pub use ops::simd::{features, Features};
pub use session::{NodeEvent, Options, Outputs, Session};
pub use tensor::{f16_to_f32, DType, Data, Tensor, TensorView, ViewData};
