// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from libopus 1.3.1, celt/celt.h, celt/modes.h, celt/modes.c,
// celt/static_modes_float.h, celt/celt_lpc.h, Copyright (c) 2007-2008 CSIRO,
// Copyright (c) 2007-2009 Xiph.Org Foundation, Copyright (c) 2008 Gregory Maxwell,
// BSD 3-Clause (see COPYING.libopus).

//! The CELT decoder of RFC 6716 (with the RFC 8251 updates), ported from the libopus 1.3.1
//! float build. Only the standard 48 kHz / 960-sample mode exists (no custom modes).
//!
//! Floating-point operations keep the reference's order exactly; Rust never contracts
//! `a * b + c` into a fused multiply-add, so the output is bit-identical to a reference built
//! with `-ffp-contract=off` and without SIMD intrinsics.

// The ported loops index several parallel arrays the way the C does; rewriting them as iterator
// chains would obscure the one-to-one correspondence with the reference.
// Float literals keep the reference's exact spelling (including the truncated sqrt(2) and pi
// values: replacing them with `std::f32::consts` would change bits), the many-argument functions
// mirror the C signatures, and explicit counters follow the C pointer walks.
#![allow(
    clippy::needless_range_loop,
    clippy::excessive_precision,
    clippy::approx_constant,
    clippy::too_many_arguments,
    clippy::explicit_counter_loop
)]

pub mod bands;
pub mod cwrs;
pub mod decoder;
pub mod kiss_fft;
pub mod lpc;
pub mod mathops;
pub mod mdct;
pub mod pitch;
pub mod quant_bands;
pub mod rate;
#[rustfmt::skip]
pub mod tables;
pub mod vq;

#[cfg(test)]
mod fast_tests;
#[cfg(test)]
mod plain;
#[cfg(test)]
mod tests;

pub use decoder::{resampling_factor, CeltDecoder, OPUS_BAD_ARG, OPUS_INTERNAL_ERROR, OPUS_OK};

/// Bands of the static mode (`nbEBands`).
pub const NB_EBANDS: usize = 21;
/// `mode->overlap`
pub const OVERLAP: usize = 120;
/// `mode->shortMdctSize`
pub const SHORT_MDCT_SIZE: usize = 120;
/// `DECODE_BUFFER_SIZE`
pub const DECODE_BUFFER_SIZE: usize = 2048;
/// `LPC_ORDER`
pub const LPC_ORDER: usize = 24;
/// `MAX_PERIOD`
pub const MAX_PERIOD: usize = 1024;
/// `COMBFILTER_MINPERIOD`
pub const COMBFILTER_MINPERIOD: i32 = 15;
/// `mode->preemph[0]`
#[allow(clippy::excessive_precision)]
pub const PREEMPH: f32 = 0.85000610;
