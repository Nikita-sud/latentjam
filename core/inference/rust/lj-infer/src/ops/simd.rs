// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! CPU feature detection, done once.
//!
//! Every kernel that has a SIMD variant also has a plain twin with the same arithmetic; the tests
//! compare the two bit for bit. `LJ_INFER_NO_SIMD=1` forces the plain twins at run time, and
//! `LJ_INFER_MAX_AVX2=1` hides everything newer than AVX2 and FMA on x86-64 (AVX-512 and both
//! forms of VNNI), so that the AVX2 kernels can be tested and measured on a newer processor.
//! `LJ_INFER_NO_VFPV4=1` hides VFPv4 on 32-bit Arm in the same way, to run as on a Cortex-A9.
//!
//! The tests skip a kernel the CPU cannot run. Where the CPU is known to have AVX2 and FMA (the
//! x86-64 machines of CI) `LJ_INFER_EXPECT_AVX2=1` turns such a silent skip into a failed test.

use std::sync::OnceLock;

/// What the running CPU offers that the kernels use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Features {
    /// Arm Advanced SIMD (always there on 64-bit Arm; off only when SIMD is turned off). On
    /// 32-bit Arm the kernels are those of `super::neon32`.
    pub neon: bool,
    /// VFPv4: the fused `vfma.f32`, together with NEON (64-bit Arm always has it).
    #[cfg(target_arch = "arm")]
    pub vfpv4: bool,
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

/// The kernel's `AT_HWCAP` word for a 32-bit process (0 where it is not known): stable Rust has no
/// run-time feature detection on this architecture. Android has `getauxval` since API 18.
#[cfg(target_arch = "arm")]
fn hwcap() -> usize {
    #[cfg(any(target_os = "android", target_os = "linux"))]
    {
        extern "C" {
            fn getauxval(kind: std::ffi::c_ulong) -> std::ffi::c_ulong;
        }
        const AT_HWCAP: std::ffi::c_ulong = 16;
        // SAFETY: getauxval only looks a number up; an unknown one gives 0.
        unsafe { getauxval(AT_HWCAP) as usize }
    }
    #[cfg(not(any(target_os = "android", target_os = "linux")))]
    0
}

fn detect() -> Features {
    if simd_off() {
        return Features::default();
    }
    #[allow(unused_mut)]
    let mut f = Features::default();
    #[cfg(target_arch = "arm")]
    {
        const HWCAP_NEON: usize = 1 << 12;
        const HWCAP_VFPV4: usize = 1 << 16;
        let hidden = std::env::var_os("LJ_INFER_NO_VFPV4").is_some_and(|v| v != "0");
        f.neon = hwcap() & HWCAP_NEON != 0;
        f.vfpv4 = f.neon && hwcap() & HWCAP_VFPV4 != 0 && !hidden;
    }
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

/// `a * b + c` in one rounding: `f32::mul_add`, for every fused step of the kernels.
///
/// On 32-bit Arm `mul_add` is a call of the C library's `fmaf`, which computes in software. There
/// this is one `vfma.f32` where the CPU has VFPv4, else [`fma_in_f64`]; both round once, as
/// `mul_add` does elsewhere (NaN payloads aside).
#[inline(always)]
pub(crate) fn fma(a: f32, b: f32, c: f32) -> f32 {
    #[cfg(target_arch = "arm")]
    {
        if arm_fused() {
            let mut r = c;
            // SAFETY: the CPU has VFPv4; the instruction touches its three registers only.
            unsafe {
                std::arch::asm!(
                    ".fpu neon-vfpv4",
                    "vfma.f32 {r}, {a}, {b}",
                    r = inout(sreg) r,
                    a = in(sreg) a,
                    b = in(sreg) b,
                    options(pure, nomem, nostack, preserves_flags)
                );
            }
            r
        } else {
            fma_in_f64(a, b, c)
        }
    }
    #[cfg(not(target_arch = "arm"))]
    a.mul_add(b, c)
}

/// `features().vfpv4` at the price of one relaxed load, for [`fma`] inside loops.
#[cfg(target_arch = "arm")]
#[inline(always)]
fn arm_fused() -> bool {
    use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
    static FUSED: AtomicU8 = AtomicU8::new(0);
    #[cold]
    fn look() -> u8 {
        let v = 1 + u8::from(features().vfpv4);
        FUSED.store(v, Relaxed);
        v
    }
    let v = match FUSED.load(Relaxed) {
        0 => look(),
        v => v,
    };
    v == 2
}

/// `f32::mul_add` computed in f64. The product of two f32 is exact there, so the sum is rounded
/// once to 53 bits and once more to 24. The two roundings differ from a single one only when the
/// f64 sum lies exactly half way between two f32 without being the exact sum, or when the result
/// is subnormal in f32 (where the half-way points lie elsewhere). There the f64 sum is first rounded
/// to odd, which keeps on which side of a half-way point the exact sum lies. Not `mul_add`: the
/// `fmaf` of the Android NDK (r28, 32-bit Arm) rounds some of these cases the wrong way.
#[cfg(any(target_arch = "arm", test))]
#[inline(always)]
fn fma_in_f64(a: f32, b: f32, c: f32) -> f32 {
    let (p, c) = (f64::from(a) * f64::from(b), f64::from(c));
    let r = p + c;
    const HALF_WAY: u64 = 1 << 28;
    if r.to_bits() & 0x1fff_ffff == HALF_WAY || (r != 0.0 && r.abs() < 1.2e-38) {
        // the exact rounding error of the sum
        let back = r - p;
        let rest = (p - (r - back)) + (c - back);
        let bits = r.to_bits();
        if r.is_finite() && rest != 0.0 && bits & 1 == 0 {
            let odd = if (rest > 0.0) == (r > 0.0) {
                bits + 1
            } else {
                bits - 1
            };
            return f64::from_bits(odd) as f32;
        }
    }
    r as f32
}

/// The single-rounding product and sum that the kernels' tests compare with.
#[cfg(test)]
pub fn exact_fma(a: f32, b: f32, c: f32) -> f32 {
    #[cfg(target_arch = "arm")]
    return fma_in_f64(a, b, c);
    #[cfg(not(target_arch = "arm"))]
    a.mul_add(b, c)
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

    /// [`fma`] as this machine computes it and the f64 form against [`exact_fma`] (the f64 form too
    /// on 32-bit Arm, hence the results written out first): random bits of every size, sums that cancel, exact ties and near ties, subnormal results.
    #[test]
    fn fma_forms_match_mul_add() {
        let mut s = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        let check = |a: f32, b: f32, c: f32| {
            let want = exact_fma(a, b, c);
            for got in [fma(a, b, c), fma_in_f64(a, b, c)] {
                assert!(
                    want.to_bits() == got.to_bits() || (want.is_nan() && got.is_nan()),
                    "{a:e} * {b:e} + {c:e}: {want:e}, got {got:e}"
                );
            }
        };
        // Half-way products, moved off the tie by a sum too small for f64: one rounding goes the
        // way the sum points, two go to the even neighbour.
        let ulp = 2f32.powi(-23);
        for (a, b, c, want) in [
            (1.0 + ulp, 1.5, 2f32.powi(-80), 1.5 + 2.0 * ulp),
            (1.0 + ulp, 1.5, -(2f32.powi(-80)), 1.5 + ulp),
            (1.0 + 3.0 * ulp, 1.5, 2f32.powi(-80), 1.5 + 5.0 * ulp),
            (1.0 + 3.0 * ulp, 1.5, -(2f32.powi(-80)), 1.5 + 4.0 * ulp),
        ] {
            for got in [exact_fma(a, b, c), fma(a, b, c), fma_in_f64(a, b, c)] {
                assert_eq!(want.to_bits(), got.to_bits(), "{a:e} * {b:e} + {c:e}");
            }
        }
        for i in 0..400_000u32 {
            let (r, q) = (rnd(), rnd());
            let near = |bits: u64, e: u64| {
                f32::from_bits((bits as u32 & 0x807f_ffff) | (((120 + e % 16) as u32) << 23))
            };
            // any three floats, then three of similar size
            check(
                f32::from_bits(r as u32),
                f32::from_bits((r >> 32) as u32),
                f32::from_bits(q as u32),
            );
            let (a, b, c) = (near(r, r >> 40), near(r >> 32, q >> 40), near(q, q >> 50));
            check(a, b, c);
            check(a, b, -(a * b));
            // short factors: products that are ties, and c far below or above them
            let (a, b) = ((r % 4096) as f32, (q % 8192) as f32);
            check(a, b, c * f32::from_bits(((i % 90 + 60) << 23) + 1));
            check(a + 0.5, b * 2.0 + 1.0, 16_777_216.0 * (i % 7) as f32);
            // results around the smallest normal number
            check(
                c * 2f32.powi(-63),
                a * 2f32.powi(-70),
                near(r, q) * 2f32.powi(-126),
            );
        }
        // the f64 sum rounds onto a tie that the exact sum lies just beside
        let ulp = f32::from_bits(0x3380_0000); // 2^-24
        for c in [2f32.powi(-60), -(2f32.powi(-60)), 2f32.powi(-149), 0.0] {
            check(1.0 + 2.0 * ulp, 1.0 + 4096.0 * ulp, c);
            check(4097.0, 4097.0, c);
            check(8193.0, 2049.0, c);
            check(16_777_217f32, 1.0, c);
            check(3.0 * 4097.0, 1365.0 * 4097.0 / 4097.0, c);
        }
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
