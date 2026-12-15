// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Which build of ONNX Runtime the float arithmetic follows.
//!
//! ONNX Runtime's scalar C++ loops are plain `a * b + c` code; whether the compiler turns such an
//! expression into one fused multiply-add decides the last bit. Two builds of ORT 1.26.0 on 64-bit
//! Arm disagree in exactly three places of the app's graphs:
//!
//! | step | Clang (Android) | GCC (Linux pip wheel) |
//! |---|---|---|
//! | ReduceL2: sum of squares | `acc + (x * x)`, two roundings | `fma(x, x, acc)` |
//! | MatMulIntegerToFloat: scale and bias | `float(acc) * scale + bias`, two roundings | `fma(float(acc), scale, bias)` |
//! | SkipLayerNormalization: sum of squares | `acc + (x * x)`, two roundings | `fma(x, x, acc)` |
//!
//! Plain LayerNormalization sums its squares fused in both builds, and every SIMD kernel (MLAS,
//! Eigen intrinsics) fuses or does not fuse the same way in both, so nothing else differs.
//!
//! The table is measured, not derived from ORT's source: each row was fitted against both builds
//! on real inputs (every candidate order and rounding tried; exactly one matched each build on
//! every case). The likely cause is the compilers' defaults: GCC builds with
//! `-ffp-contract=fast`, which fuses a product into a later addition across statements, Clang
//! with `-ffp-contract=on`, which fuses only inside one expression. Why Clang's plain
//! LayerNormalization still fuses its squares while SkipLayerNormalization does not was not
//! traced to the source.
//!
//! How this was established (2026-12): the phone's own analysis golden (Android arm64 emulator,
//! onnxruntime-android 1.26.0) for the audio model — 96 of 96 lossless track vectors equal with
//! `Clang`, 66 of 96 with `Gcc`. The text encoder and the semantic head have no phone golden; for
//! them the reference was the macOS arm64 pip wheel of ORT 1.26.0, which is a Clang build, run
//! with `mlas.disable_kleidiai=1` (the emulator, like most phones, has no SME, so ORT takes the
//! same MLAS kernels there). That stand-in reproduced the phone's audio vectors 96 of 96; on 260
//! realistic text inputs and 421 semantic-head rows `Clang` equals it bit for bit. Only the audio
//! model was compared with the phone itself.

/// The float arithmetic a model is evaluated with: which compiler's contraction of `a * b + c`
/// into a fused multiply-add the engine reproduces. Fixed when a model is loaded
/// ([`crate::Model::from_bytes_with`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Contraction {
    /// What Android's ONNX Runtime 1.26.0 computes (a Clang build): the app's phone. The default,
    /// and what every caller in the app uses.
    #[default]
    Clang,
    /// What the Linux pip wheel of ONNX Runtime 1.26.0 computes (a GCC build): the reference this
    /// engine was first proven against bit for bit (`desktop/tools/infer-golden`). Kept so that
    /// proof stays runnable.
    Gcc,
}

/// How one `a * b + c` step of a kernel rounds: decided per node when the model loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rounding {
    /// One rounding: `fma(a, b, c)`.
    Fused,
    /// The product rounded, then the sum rounded.
    Separate,
}

impl Contraction {
    /// The rounding of a scalar loop that ORT writes as `acc += x * x` (ReduceL2,
    /// SkipLayerNormalization), or a product and a sum in separate passes (MatMulIntegerToFloat).
    pub(crate) fn across_statements(self) -> Rounding {
        match self {
            Contraction::Clang => Rounding::Separate,
            Contraction::Gcc => Rounding::Fused,
        }
    }
}
