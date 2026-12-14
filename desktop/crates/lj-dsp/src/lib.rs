// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// The biquad module is derived from Signalsmith DSP (Copyright (c) 2021 Geraint Luff /
// Signalsmith Audio Ltd., MIT License); the ebur128 module from libebur128 (Copyright (c) 2011
// Jan Kokemüller, MIT License). See README.md for the notices.

//! The app's own audio cores, rewritten in Rust for the desktop (no C in the build):
//!
//! * [`equalizer`]: the 10-band equalizer with bass shelf, output level, look-ahead limiter,
//!   restart fade, PCM16 dither and stream drain (port of `lj_equalizer.cpp`);
//! * [`loudness`]: integrated loudness and true peak of a track (port of `lj_loudness.cpp`) on
//!   top of [`ebur128`] (port of the libebur128 parts it uses).
//!
//! Results are meant to be the C++'s to the bit; see README.md for what is verified.

// Index loops are kept where they follow the formulas of the specification or of the reference code.
#![allow(clippy::needless_range_loop)]
#![forbid(unsafe_code)]

pub mod biquad;
pub mod ebur128;
pub mod equalizer;
mod ftz;
mod limiter;
pub mod loudness;

pub use equalizer::{frequency_response, EqControl, EqSettings, Equalizer};
pub use loudness::{Loudness, LoudnessMeter};

#[cfg(test)]
mod tests;
