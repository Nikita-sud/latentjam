// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The only two transcendental functions the core calls: `expf` and `logf` (the perplexity
//! search, and the cost). Everything else is `+ - * /` and `sqrt`, which IEEE 754 fixes to
//! the bit, so these two are the only place where the platform can change a result.
//!
//! They go to the platform C library exactly as the C++ `std::exp(float)` / `std::log(float)`
//! do (`f32::exp` / `f32::ln` lower to calls of `expf` / `logf`). On one machine Rust and C++
//! therefore call the same function. Between machines they need not agree in the last bit:
//! glibc (Linux) and bionic (Android) both use Arm's optimized-routines code, Apple's libm is its
//! own. See the README for what a one-bit difference does to the picture.
//!
//! The `experiment-f64-expf` / `experiment-f64-logf` features replace one of them with the
//! `f64` function rounded to `f32` (what a different C library may return), to measure that
//! sensitivity. Never enable them in the app.

/// `expf` of the platform C library.
#[inline]
pub fn expf(x: f32) -> f32 {
    #[cfg(feature = "experiment-f64-expf")]
    {
        (x as f64).exp() as f32
    }
    #[cfg(not(feature = "experiment-f64-expf"))]
    {
        x.exp()
    }
}

/// `logf` of the platform C library.
#[inline]
pub fn logf(x: f32) -> f32 {
    #[cfg(feature = "experiment-f64-logf")]
    {
        (x as f64).ln() as f32
    }
    #[cfg(not(feature = "experiment-f64-logf"))]
    {
        x.ln()
    }
}
