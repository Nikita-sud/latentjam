// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! CPU feature detection, done once.
//!
//! Every kernel that has a SIMD variant also has a plain twin with the same arithmetic; the tests
//! compare the two bit for bit. `LJ_INFER_NO_SIMD=1` forces the plain twins at run time.

use std::sync::OnceLock;

/// What the running CPU offers that the kernels use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Features {
    /// Arm Advanced SIMD (always there on 64-bit Arm; off only when SIMD is turned off).
    pub neon: bool,
    /// Arm `SDOT`/`UDOT` (FEAT_DotProd).
    pub dotprod: bool,
    /// Arm `SMMLA` (FEAT_I8MM), used through `asm!` (its intrinsics are not stable yet).
    pub i8mm: bool,
    /// x86-64 AVX2 (256-bit integer vectors): the integer kernels and the float kernels without a
    /// fused multiply-add.
    pub avx2: bool,
    /// x86-64 AVX2 together with FMA3: the float kernels with a fused multiply-add (where the plain
    /// code computes `mul_add`).
    pub avx2_fma: bool,
}

static FEATURES: OnceLock<Features> = OnceLock::new();

fn detect() -> Features {
    if std::env::var_os("LJ_INFER_NO_SIMD").is_some_and(|v| v != "0") {
        return Features::default();
    }
    #[allow(unused_mut)]
    let mut f = Features::default();
    #[cfg(target_arch = "aarch64")]
    {
        f.neon = std::arch::is_aarch64_feature_detected!("neon");
        f.dotprod = std::arch::is_aarch64_feature_detected!("dotprod");
        f.i8mm = f.neon && std::arch::is_aarch64_feature_detected!("i8mm");
    }
    #[cfg(target_arch = "x86_64")]
    {
        // `is_x86_feature_detected!` also checks that the OS saves the 256-bit registers.
        f.avx2 = std::arch::is_x86_feature_detected!("avx2");
        f.avx2_fma = f.avx2 && std::arch::is_x86_feature_detected!("fma");
    }
    f
}

/// Defines `$name`, which runs the scalar kernel `$body` compiled for the CPU at hand.
///
/// `f32::mul_add` in a function without the `fma` feature is a call of the C library's `fmaf` on
/// x86-64: the same single rounding, many times slower. `$fma` is the same source compiled with
/// AVX2 and FMA, where each `mul_add` is one `vfmadd` instruction. Nothing else changes: Rust
/// neither fuses a separate multiply and add nor reorders float operations, whatever the features,
/// so every result has the same bits (which NaN comes out of a NaN is, as for any Rust float
/// operation, not fixed). On other processors `$name` is `$body`.
///
/// `$body` must be `#[inline(always)]`, and so must every function with a `mul_add` that it calls:
/// code that is not inlined, and closures, do not take over the features.
macro_rules! fma_compiled {
    (
        $(#[$doc:meta])*
        $vis:vis fn $name:ident / $fma:ident $(<const $g:ident: bool>)? = $body:ident
        ($($a:ident: $t:ty),* $(,)?) $(-> $r:ty)?
    ) => {
        #[cfg(target_arch = "x86_64")]
        #[target_feature(enable = "avx2,fma")]
        unsafe fn $fma $(<const $g: bool>)? ($($a: $t),*) $(-> $r)? {
            $body $(::<$g>)? ($($a),*)
        }

        $(#[$doc])*
        $vis fn $name $(<const $g: bool>)? ($($a: $t),*) $(-> $r)? {
            #[cfg(target_arch = "x86_64")]
            if $crate::ops::simd::features().avx2_fma {
                // SAFETY: AVX2 and FMA were detected at run time; the body is safe code.
                return unsafe { $fma $(::<$g>)? ($($a),*) };
            }
            $body $(::<$g>)? ($($a),*)
        }
    };
}
pub(crate) use fma_compiled;

/// The features the kernels will use in this process.
pub fn features() -> Features {
    *FEATURES.get_or_init(detect)
}
