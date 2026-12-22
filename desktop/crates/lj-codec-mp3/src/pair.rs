// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Two `f64` in one vector register, written out because the compiler takes arrays of two apart
//! into scalars (the filterbank's transform ran four times slower that way). Each lane is the
//! scalar operation (IEEE 754, rounded once), so the bits are those of plain code.
//!
//! Why the `unsafe` is sound: these intrinsics take and return values, never pointers, and all
//! they ask for is a processor with NEON or SSE2, which every aarch64 and x86-64 target of Rust
//! requires. Elsewhere a pair is a plain array.

#[cfg(target_arch = "aarch64")]
mod imp {
    use std::arch::aarch64::*;

    pub(crate) type Pair = float64x2_t;

    #[inline(always)]
    pub(crate) fn pair(a: f64, b: f64) -> Pair {
        // SAFETY: see the module.
        unsafe { vsetq_lane_f64::<1>(b, vdupq_n_f64(a)) }
    }
    #[inline(always)]
    pub(crate) fn lanes(v: Pair) -> [f64; 2] {
        // SAFETY: see the module.
        unsafe { [vgetq_lane_f64::<0>(v), vgetq_lane_f64::<1>(v)] }
    }
    #[inline(always)]
    pub(crate) fn add(a: Pair, b: Pair) -> Pair {
        // SAFETY: see the module.
        unsafe { vaddq_f64(a, b) }
    }
    #[inline(always)]
    pub(crate) fn sub(a: Pair, b: Pair) -> Pair {
        // SAFETY: see the module.
        unsafe { vsubq_f64(a, b) }
    }
    #[inline(always)]
    pub(crate) fn mul(a: Pair, b: Pair) -> Pair {
        // SAFETY: see the module.
        unsafe { vmulq_f64(a, b) }
    }
}

#[cfg(target_arch = "x86_64")]
mod imp {
    use std::arch::x86_64::*;

    pub(crate) type Pair = __m128d;

    #[inline(always)]
    pub(crate) fn pair(a: f64, b: f64) -> Pair {
        // SAFETY: see the module.
        unsafe { _mm_set_pd(b, a) }
    }
    #[inline(always)]
    pub(crate) fn lanes(v: Pair) -> [f64; 2] {
        // SAFETY: see the module.
        unsafe { [_mm_cvtsd_f64(v), _mm_cvtsd_f64(_mm_unpackhi_pd(v, v))] }
    }
    #[inline(always)]
    pub(crate) fn add(a: Pair, b: Pair) -> Pair {
        // SAFETY: see the module.
        unsafe { _mm_add_pd(a, b) }
    }
    #[inline(always)]
    pub(crate) fn sub(a: Pair, b: Pair) -> Pair {
        // SAFETY: see the module.
        unsafe { _mm_sub_pd(a, b) }
    }
    #[inline(always)]
    pub(crate) fn mul(a: Pair, b: Pair) -> Pair {
        // SAFETY: see the module.
        unsafe { _mm_mul_pd(a, b) }
    }
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
mod imp {
    pub(crate) type Pair = [f64; 2];

    #[inline(always)]
    pub(crate) fn pair(a: f64, b: f64) -> Pair {
        [a, b]
    }
    #[inline(always)]
    pub(crate) fn lanes(v: Pair) -> [f64; 2] {
        v
    }
    #[inline(always)]
    pub(crate) fn add(a: Pair, b: Pair) -> Pair {
        [a[0] + b[0], a[1] + b[1]]
    }
    #[inline(always)]
    pub(crate) fn sub(a: Pair, b: Pair) -> Pair {
        [a[0] - b[0], a[1] - b[1]]
    }
    #[inline(always)]
    pub(crate) fn mul(a: Pair, b: Pair) -> Pair {
        [a[0] * b[0], a[1] * b[1]]
    }
}

pub(crate) use imp::*;
