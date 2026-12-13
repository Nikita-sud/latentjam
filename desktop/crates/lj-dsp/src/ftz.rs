// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Flush-to-zero at the `f32` boundaries, in software.
//!
//! The C++ equalizer renders with the FPU's flush-to-zero mode on (`ScopedDenormals`: FPCR.FZ on
//! AArch64, FTZ|DAZ on x86). Safe Rust cannot set that mode, so the port applies it where it can
//! change an audible value: wherever an `f32` enters or leaves the `f64` processing. Inside the
//! `f64` filters a flushed or kept subnormal (below 2.2e-308) cannot change any `f32` result, which
//! is rounded from a value at least 1.2e-38 or flushed itself.

/// `f32` to `f64` as the C++ does under FZ/DAZ: a subnormal input reads as a zero of its sign.
#[inline(always)]
pub(crate) fn widen(x: f32) -> f64 {
    if x.is_subnormal() {
        if x.is_sign_negative() {
            -0.0
        } else {
            0.0
        }
    } else {
        x as f64
    }
}

/// `f64` to `f32` as the C++ does under FZ: a result that is tiny before rounding becomes a zero of
/// its sign (AArch64 `FPRound` with FPCR.FZ set tests the exponent of the unrounded value).
#[inline(always)]
pub(crate) fn narrow(x: f64) -> f32 {
    if x.abs() < f32::MIN_POSITIVE as f64 {
        if x.is_sign_negative() {
            -0.0
        } else {
            0.0
        }
    } else {
        x as f32
    }
}

/// An `f64` result under FZ: subnormal becomes a zero of its sign. Used on filter state only,
/// where it keeps the C++'s cost profile (no subnormal arithmetic on long decays).
#[inline(always)]
pub(crate) fn flush64(x: f64) -> f64 {
    if x.abs() < f64::MIN_POSITIVE {
        x * 0.0
    } else {
        x
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widen_flushes_subnormals_with_sign() {
        let tiny = f32::from_bits(1);
        assert_eq!(widen(tiny).to_bits(), 0.0f64.to_bits());
        assert_eq!(widen(-tiny).to_bits(), (-0.0f64).to_bits());
        assert_eq!(widen(f32::MIN_POSITIVE), f32::MIN_POSITIVE as f64);
        assert_eq!(widen(0.5), 0.5);
        assert!(widen(f32::NAN).is_nan());
        assert_eq!(widen(f32::INFINITY), f64::INFINITY);
    }

    #[test]
    fn narrow_flushes_before_rounding() {
        // Rounds up to FLT_MIN when not flushed, but is tiny before rounding: flushed.
        let below = f32::MIN_POSITIVE as f64 * (1.0 - 1e-12);
        assert_eq!((below as f32), f32::MIN_POSITIVE);
        assert_eq!(narrow(below).to_bits(), 0);
        assert_eq!(narrow(-below).to_bits(), (-0.0f32).to_bits());
        assert_eq!(narrow(f32::MIN_POSITIVE as f64), f32::MIN_POSITIVE);
        assert_eq!(narrow(1e-40).to_bits(), 0);
        assert_eq!(narrow(0.1), 0.1f32);
        assert!(narrow(f64::NAN).is_nan());
        assert_eq!(narrow(1e300), f32::INFINITY);
    }

    #[test]
    fn flush64_keeps_sign() {
        assert_eq!(flush64(1e-310).to_bits(), 0);
        assert_eq!(flush64(-1e-310).to_bits(), (-0.0f64).to_bits());
        assert_eq!(flush64(1e-300), 1e-300);
    }
}
