// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! CPU feature detection, done once.
//!
//! Every kernel that has a SIMD variant also has a plain twin with the same arithmetic; the tests
//! compare the two bit for bit. `LJ_INFER_NO_SIMD=1` forces the plain twins at run time, and
//! `LJ_INFER_MAX_AVX2=1` hides everything newer than AVX2 and FMA on x86-64 (AVX-512 and both
//! forms of VNNI), so that the AVX2 kernels can be tested and measured on a newer processor.
//!
//! The tests skip a kernel the CPU cannot run. Where the CPU is known to have AVX2 and FMA (the
//! x86-64 machines of CI) `LJ_INFER_EXPECT_AVX2=1` turns such a silent skip into a failed test.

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
    /// x86-64 AVX-512 with its int8 dot product: F, BW, DQ, VL and VNNI together (and AVX2 with
    /// FMA, which the kernels' tails use). The 512-bit kernels all ask for this one set: a
    /// processor with AVX-512 but without VNNI (Skylake-X) lowers its clock most for 512-bit
    /// multiplications and has no fast integer kernel to pay for it, so it keeps AVX2.
    pub avx512_vnni: bool,
    /// x86-64 AVX-VNNI: the int8 dot product on 256-bit vectors, for processors without AVX-512.
    pub avx_vnni: bool,
}

impl Features {
    /// The int8 matrix product these features select, for the test log.
    #[cfg(test)]
    pub(crate) fn int8_kernel(&self) -> &'static str {
        if self.avx512_vnni {
            "AVX512-VNNI (512-bit vpdpbusd)"
        } else if self.avx_vnni {
            "AVX-VNNI (256-bit vpdpbusd)"
        } else if self.avx2 {
            "AVX2 (vpmaddubsw), no VNNI"
        } else if self.i8mm {
            "SMMLA"
        } else if self.dotprod {
            "SDOT"
        } else {
            "plain"
        }
    }
}

static FEATURES: OnceLock<Features> = OnceLock::new();

fn simd_off() -> bool {
    std::env::var_os("LJ_INFER_NO_SIMD").is_some_and(|v| v != "0")
}

#[cfg(any(target_arch = "x86_64", test))]
fn capped_at_avx2() -> bool {
    std::env::var_os("LJ_INFER_MAX_AVX2").is_some_and(|v| v != "0")
}

fn detect() -> Features {
    if simd_off() {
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
        if f.avx2_fma && !capped_at_avx2() {
            f.avx512_vnni = std::arch::is_x86_feature_detected!("avx512f")
                && std::arch::is_x86_feature_detected!("avx512bw")
                && std::arch::is_x86_feature_detected!("avx512dq")
                && std::arch::is_x86_feature_detected!("avx512vl")
                && std::arch::is_x86_feature_detected!("avx512vnni");
            f.avx_vnni = std::arch::is_x86_feature_detected!("avxvnni");
        }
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

/// Whether the AVX-512 half of a kernel's twin test can run here, told in the test's output.
#[cfg(test)]
#[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
pub(crate) fn test_avx512(what: &str) -> bool {
    let on = features().avx512_vnni;
    let state = if on { "run" } else { "SKIPPED, not here" };
    println!("{what}: AVX-512 kernel {state}");
    on
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether the x86 kernels were expected to run in the tests and would not.
    fn missing(expected: bool, off: bool, f: Features) -> bool {
        expected && !off && !(f.avx2 && f.avx2_fma)
    }

    /// With `LJ_INFER_EXPECT_AVX2` set (to anything but `0`), an x86-64 machine whose kernels are
    /// not the AVX2 and FMA ones fails here: every hardware block of the other tests would have
    /// been skipped without a word. `LJ_INFER_NO_SIMD` asks for that and is respected.
    #[test]
    fn expected_vector_code_is_in_use() {
        let f = features();
        println!(
            "lj-infer on {}: vector code {}{}, int8 products with {}, {f:?}",
            std::env::consts::ARCH,
            if simd_off() { "turned off" } else { "allowed" },
            if capped_at_avx2() {
                " (at most AVX2)"
            } else {
                ""
            },
            f.int8_kernel()
        );
        if cfg!(target_arch = "x86_64") {
            // `cargo test` hides what a passing test prints; CI shows this one's output
            println!(
                "tests on this hardware: AVX2 kernels {}, 512-bit kernels {}, \
                 256-bit vpdpbusd {}",
                if f.avx2_fma { "run" } else { "SKIPPED" },
                if f.avx512_vnni { "run" } else { "SKIPPED" },
                match (f.avx_vnni, f.avx512_vnni) {
                    (true, true) => "run in both encodings",
                    (true, false) => "run (VEX, the shipped form)",
                    (false, true) => "run (EVEX form only)",
                    (false, false) => "SKIPPED",
                }
            );
        }
        assert!(!(simd_off() || capped_at_avx2()) || !(f.avx512_vnni || f.avx_vnni));
        let expected = cfg!(target_arch = "x86_64")
            && std::env::var_os("LJ_INFER_EXPECT_AVX2").is_some_and(|v| v != "0");
        assert!(
            !missing(expected, simd_off(), f),
            "LJ_INFER_EXPECT_AVX2 is set, but AVX2 and FMA are not in use: {f:?}"
        );
    }

    #[test]
    fn missing_vector_code_is_told() {
        let none = Features::default();
        let avx2 = Features { avx2: true, ..none };
        let both = Features {
            avx2_fma: true,
            ..avx2
        };
        assert!(missing(true, false, none));
        assert!(missing(true, false, avx2));
        assert!(!missing(true, false, both));
        assert!(!missing(true, true, none));
        assert!(!missing(false, false, none));
    }
}
