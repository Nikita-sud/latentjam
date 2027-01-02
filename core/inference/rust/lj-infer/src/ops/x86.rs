// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The x86-64 vector operations the x86 kernels use, behind one interface ([`Simd`]) with two
//! implementations:
//!
//! * [`Avx2`]: every method is exactly one intrinsic of `core::arch::x86_64` (named in its
//!   comment), compiled with the CPU feature that intrinsic needs (AVX, AVX2 or FMA);
//! * [`Emu`]: the same operation on plain arrays, lane by lane, written from the semantics stated
//!   in the trait's comments.
//!
//! Each x86 kernel is written once, generic over `Simd`, and entered through a
//! `#[target_feature]` function that instantiates it with `Avx2`. The tests run every kernel on
//! `Emu` against its plain twin on any machine (so the lane bookkeeping, tiling and tails are
//! checked on Arm too), on `Avx2` against the plain twin on x86-64, and compare every `Avx2`
//! method with its `Emu` model on random and edge inputs, which checks the semantics written here
//! against the hardware.
//!
//! Sources for the semantics: the documentation and the portable definitions in Rust's
//! `core::arch::x86_64` (stdarch; read from the local Rust documentation, no network), which link
//! Intel's Intrinsics Guide for each name; where stdarch defers to an LLVM intrinsic (`vmaxps`,
//! `vcvtps2dq`, `pmaddwd`, `phaddd`, `packusdw`, `packuswb`) the statement follows Intel's
//! instruction reference as remembered and is the part the hardware comparison exists for.
//!
//! The float methods assume the default MXCSR (round to nearest even, no flush-to-zero, no
//! denormals-are-zero), as all Rust code does; nothing in this crate changes it.

#![allow(clippy::missing_safety_doc)]

/// The vector operations of the x86 kernels. All methods are `unsafe`: loads and stores read or
/// write through raw pointers (unaligned access is allowed), and on [`Avx2`] the CPU must have the
/// feature named in the comment.
#[allow(dead_code)] // not every kernel exists on every build (some are test-only off x86)
pub(crate) trait Simd {
    /// 256 bits of integers (bytes, 16- or 32-bit lanes; lane 0 at the lowest address).
    type I: Copy;
    /// 128 bits of integers.
    type H: Copy;
    /// Eight f32.
    type F: Copy;
    /// Four f32.
    type Q: Copy;

    // ---- 256-bit integer ----
    /// All zero. `_mm256_setzero_si256` (AVX).
    unsafe fn zero_i() -> Self::I;
    /// Every 32-bit lane `x`. `_mm256_set1_epi32` (AVX).
    unsafe fn set1_i32(x: i32) -> Self::I;
    /// 32 bytes from `p`. `_mm256_loadu_si256` (AVX).
    unsafe fn loadu_i(p: *const u8) -> Self::I;
    /// 32 bytes to `p`. `_mm256_storeu_si256` (AVX).
    unsafe fn storeu_i(p: *mut u8, a: Self::I);
    /// `a[l] + b[l]`, 32-bit lanes, modulo 2^32. `_mm256_add_epi32` (AVX2).
    unsafe fn add_i32(a: Self::I, b: Self::I) -> Self::I;
    /// `a[l] - b[l]`, 32-bit lanes, modulo 2^32. `_mm256_sub_epi32` (AVX2).
    unsafe fn sub_i32(a: Self::I, b: Self::I) -> Self::I;
    /// The low 32 bits of `a[l] * b[l]`, 32-bit lanes (the wrapping product). `_mm256_mullo_epi32`
    /// (AVX2).
    unsafe fn mullo_i32(a: Self::I, b: Self::I) -> Self::I;
    /// Signed 16-bit lanes in, 32-bit lanes out: `r[j] = a[2j] * b[2j] + a[2j + 1] * b[2j + 1]`,
    /// products and sum exact, the sum stored modulo 2^32 (it leaves the i32 range only when all
    /// four inputs are -32768). No saturation. `_mm256_madd_epi16` (AVX2, `vpmaddwd`).
    unsafe fn madd_i16(a: Self::I, b: Self::I) -> Self::I;
    /// Unsigned bytes of `a` times signed bytes of `b`, 16-bit lanes out:
    /// `r[j] = sat(a[2j] * b[2j] + a[2j + 1] * b[2j + 1])`, `sat` clamping to the i16 range.
    /// `_mm256_maddubs_epi16` (AVX2, `vpmaddubsw`).
    unsafe fn maddubs(a: Self::I, b: Self::I) -> Self::I;
    /// Per 128-bit half `h` (32-bit lanes `4h .. 4h + 3`): `[a0 + a1, a2 + a3, b0 + b1, b2 + b3]`,
    /// modulo 2^32. `_mm256_hadd_epi32` (AVX2, `vphaddd`).
    unsafe fn hadd_i32(a: Self::I, b: Self::I) -> Self::I;
    /// 64-bit lane `i` of the result is lane `(IMM >> 2i) & 3` of `a`. `_mm256_permute4x64_epi64`
    /// (AVX2).
    unsafe fn permute4x64<const IMM: i32>(a: Self::I) -> Self::I;
    /// 16 signed bytes widened to 16-bit lanes (sign extension). `_mm256_cvtepi8_epi16` (AVX2).
    unsafe fn cvt_i8_i16(a: Self::H) -> Self::I;
    /// 16 unsigned bytes widened to 16-bit lanes (zero extension). `_mm256_cvtepu8_epi16` (AVX2).
    unsafe fn cvt_u8_i16(a: Self::H) -> Self::I;
    /// Eight signed 16-bit lanes widened to 32 bits. `_mm256_cvtepi16_epi32` (AVX2).
    unsafe fn cvt_i16_i32(a: Self::H) -> Self::I;
    /// `a[l] + b[l]`, 16-bit lanes, modulo 2^16. `_mm256_add_epi16` (AVX2).
    unsafe fn add_i16(a: Self::I, b: Self::I) -> Self::I;
    /// `a[l] - b[l]`, 16-bit lanes, modulo 2^16. `_mm256_sub_epi16` (AVX2).
    unsafe fn sub_i16(a: Self::I, b: Self::I) -> Self::I;
    /// Every 16-bit lane `x`. `_mm256_set1_epi16` (AVX).
    unsafe fn set1_i16(x: i16) -> Self::I;
    /// Per 128-bit half (16-bit lanes `8h .. 8h + 7`): `[a0, b0, a1, b1, a2, b2, a3, b3]` of that
    /// half. `_mm256_unpacklo_epi16` (AVX2).
    unsafe fn unpacklo_i16(a: Self::I, b: Self::I) -> Self::I;
    /// As [`Simd::unpacklo_i16`] with lanes 4..7 of each half. `_mm256_unpackhi_epi16` (AVX2).
    unsafe fn unpackhi_i16(a: Self::I, b: Self::I) -> Self::I;
    /// Result half 0 = half `IMM & 3` and half 1 = half `(IMM >> 4) & 3` of the concatenation
    /// `[a.half0, a.half1, b.half0, b.half1]` (we use no zeroing bits). `_mm256_permute2x128_si256`
    /// (AVX2).
    unsafe fn permute2x128<const IMM: i32>(a: Self::I, b: Self::I) -> Self::I;
    /// Signed minimum, 32-bit lanes. `_mm256_min_epi32` (AVX2).
    unsafe fn min_i32(a: Self::I, b: Self::I) -> Self::I;
    /// Signed maximum, 32-bit lanes. `_mm256_max_epi32` (AVX2).
    unsafe fn max_i32(a: Self::I, b: Self::I) -> Self::I;
    /// Per 128-bit half `h`: the unsigned 16-bit lanes `[sat(a_h0) .. sat(a_h3), sat(b_h0) ..
    /// sat(b_h3)]`, `sat` clamping a signed 32-bit value to [0, 65535]. `_mm256_packus_epi32`
    /// (AVX2, `vpackusdw`; works per half).
    unsafe fn packus_i32(a: Self::I, b: Self::I) -> Self::I;
    /// Arithmetic shift right of each signed 32-bit lane of `a` by the count in the same lane of
    /// `c` (a count above 31 gives 0 or -1, the sign). `_mm256_srav_epi32` (AVX2).
    unsafe fn srav_i32(a: Self::I, c: Self::I) -> Self::I;
    /// Arithmetic shift right of each signed 32-bit lane by `IMM` (0..=31). `_mm256_srai_epi32`
    /// (AVX2).
    unsafe fn srai_i32<const IMM: i32>(a: Self::I) -> Self::I;
    /// Logical shift left of each 32-bit lane by `IMM` (0..=31). `_mm256_slli_epi32` (AVX2).
    unsafe fn slli_i32<const IMM: i32>(a: Self::I) -> Self::I;
    /// Logical shift right of each 32-bit lane by `IMM` (0..=31). `_mm256_srli_epi32` (AVX2).
    unsafe fn srli_i32<const IMM: i32>(a: Self::I) -> Self::I;
    /// Bitwise and. `_mm256_and_si256` (AVX2).
    unsafe fn and_i(a: Self::I, b: Self::I) -> Self::I;
    /// Bitwise or. `_mm256_or_si256` (AVX2).
    unsafe fn or_i(a: Self::I, b: Self::I) -> Self::I;
    /// Bitwise exclusive or. `_mm256_xor_si256` (AVX2).
    unsafe fn xor_i(a: Self::I, b: Self::I) -> Self::I;
    /// `(!a) & b`, bitwise. `_mm256_andnot_si256` (AVX2).
    unsafe fn andnot_i(a: Self::I, b: Self::I) -> Self::I;
    /// 32-bit lanes: all ones where `a[l] > b[l]` (signed), else 0. `_mm256_cmpgt_epi32` (AVX2).
    unsafe fn cmpgt_i32(a: Self::I, b: Self::I) -> Self::I;
    /// The low 128 bits. `_mm256_castsi256_si128` (AVX).
    unsafe fn lo_i(a: Self::I) -> Self::H;
    /// The high 128 bits. `_mm256_extracti128_si256::<1>` (AVX2).
    unsafe fn hi_i(a: Self::I) -> Self::H;

    // ---- 128-bit integer ----
    /// 16 bytes from `p`. `_mm_loadu_si128` (SSE2).
    unsafe fn loadu_h(p: *const u8) -> Self::H;
    /// 8 bytes from `p` into the low half, the high half zero. `_mm_loadl_epi64` (SSE2).
    unsafe fn loadl_h(p: *const u8) -> Self::H;
    /// 16 bytes to `p`. `_mm_storeu_si128` (SSE2).
    unsafe fn storeu_h(p: *mut u8, a: Self::H);
    /// The low 8 bytes to `p`. `_mm_storel_epi64` (SSE2).
    unsafe fn storel_h(p: *mut u8, a: Self::H);
    /// Every byte `x`. `_mm_set1_epi8` (SSE2).
    unsafe fn set1_h_i8(x: i8) -> Self::H;
    /// Bitwise exclusive or. `_mm_xor_si128` (SSE2).
    unsafe fn xor_h(a: Self::H, b: Self::H) -> Self::H;
    /// 32-bit lanes `[a0, b0, a1, b1]`. `_mm_unpacklo_epi32` (SSE2).
    unsafe fn unpacklo_i32_h(a: Self::H, b: Self::H) -> Self::H;
    /// 32-bit lanes `[a2, b2, a3, b3]`. `_mm_unpackhi_epi32` (SSE2).
    unsafe fn unpackhi_i32_h(a: Self::H, b: Self::H) -> Self::H;
    /// 64-bit lanes `[a0, b0]`. `_mm_unpacklo_epi64` (SSE2).
    unsafe fn unpacklo_i64_h(a: Self::H, b: Self::H) -> Self::H;
    /// 64-bit lanes `[a1, b1]`. `_mm_unpackhi_epi64` (SSE2).
    unsafe fn unpackhi_i64_h(a: Self::H, b: Self::H) -> Self::H;
    /// Unsigned bytes `[sat(a0) .. sat(a7), sat(b0) .. sat(b7)]` from signed 16-bit lanes, `sat`
    /// clamping to [0, 255]. `_mm_packus_epi16` (SSE2, `packuswb`).
    unsafe fn packus_i16_h(a: Self::H, b: Self::H) -> Self::H;

    // ---- eight f32 ----
    /// All +0. `_mm256_setzero_ps` (AVX).
    unsafe fn zero_f() -> Self::F;
    /// Every lane `x`. `_mm256_set1_ps` (AVX).
    unsafe fn set1_f(x: f32) -> Self::F;
    /// Eight floats from `p`. `_mm256_loadu_ps` (AVX).
    unsafe fn loadu_f(p: *const f32) -> Self::F;
    /// Eight floats to `p`. `_mm256_storeu_ps` (AVX).
    unsafe fn storeu_f(p: *mut f32, a: Self::F);
    /// IEEE `a + b` per lane. `_mm256_add_ps` (AVX).
    unsafe fn add_f(a: Self::F, b: Self::F) -> Self::F;
    /// IEEE `a - b` per lane. `_mm256_sub_ps` (AVX).
    unsafe fn sub_f(a: Self::F, b: Self::F) -> Self::F;
    /// IEEE `a * b` per lane. `_mm256_mul_ps` (AVX).
    unsafe fn mul_f(a: Self::F, b: Self::F) -> Self::F;
    /// IEEE `a / b` per lane. `_mm256_div_ps` (AVX).
    unsafe fn div_f(a: Self::F, b: Self::F) -> Self::F;
    /// `a * b + c` with one rounding (`f32::mul_add`). `_mm256_fmadd_ps` (FMA).
    unsafe fn fmadd_f(a: Self::F, b: Self::F, c: Self::F) -> Self::F;
    /// `if a > b { a } else { b }` per lane: `b` when either is NaN or both are zeros of any sign
    /// (not symmetric). `_mm256_max_ps` (AVX, `vmaxps`).
    unsafe fn max_f(a: Self::F, b: Self::F) -> Self::F;
    /// `if a < b { a } else { b }` per lane, with the same asymmetry. `_mm256_min_ps` (AVX).
    unsafe fn min_f(a: Self::F, b: Self::F) -> Self::F;
    /// All-ones lanes where `a > b` (false when either is NaN), else 0.
    /// `_mm256_cmp_ps::<_CMP_GT_OQ>` (AVX).
    unsafe fn cmpgt_f(a: Self::F, b: Self::F) -> Self::F;
    /// All-ones lanes where `a < b` (false when either is NaN). `_mm256_cmp_ps::<_CMP_LT_OQ>`.
    unsafe fn cmplt_f(a: Self::F, b: Self::F) -> Self::F;
    /// All-ones lanes where `a >= b` (false when either is NaN). `_mm256_cmp_ps::<_CMP_GE_OQ>`.
    unsafe fn cmpge_f(a: Self::F, b: Self::F) -> Self::F;
    /// All-ones lanes where `a` or `b` is NaN. `_mm256_cmp_ps::<_CMP_UNORD_Q>` (AVX).
    unsafe fn cmpunord_f(a: Self::F, b: Self::F) -> Self::F;
    /// Per lane `if sign bit of m { b } else { a }`. `_mm256_blendv_ps` (AVX).
    unsafe fn blendv_f(a: Self::F, b: Self::F, m: Self::F) -> Self::F;
    /// Converts signed 32-bit lanes to f32, rounding to nearest even (`i32 as f32`).
    /// `_mm256_cvtepi32_ps` (AVX).
    unsafe fn cvt_i32_f(a: Self::I) -> Self::F;
    /// f32 to i32 rounded to nearest even (MXCSR); NaN and values outside the i32 range give
    /// `i32::MIN` (the "integer indefinite" value). `_mm256_cvtps_epi32` (AVX, `vcvtps2dq`).
    unsafe fn cvt_f_i32(a: Self::F) -> Self::I;
    /// f32 to i32 rounded toward zero; NaN and out of range give `i32::MIN`.
    /// `_mm256_cvttps_epi32` (AVX, `vcvttps2dq`).
    unsafe fn cvtt_f_i32(a: Self::F) -> Self::I;
    /// The same 256 bits seen as integers. `_mm256_castps_si256` (AVX; no instruction).
    unsafe fn f_as_i(a: Self::F) -> Self::I;
    /// The same 256 bits seen as floats. `_mm256_castsi256_ps` (AVX; no instruction).
    unsafe fn i_as_f(a: Self::I) -> Self::F;
    /// Lanes 0..3. `_mm256_castps256_ps128` (AVX).
    unsafe fn lo_f(a: Self::F) -> Self::Q;
    /// Lanes 4..7. `_mm256_extractf128_ps::<1>` (AVX).
    unsafe fn hi_f(a: Self::F) -> Self::Q;

    // ---- four f32 ----
    /// All +0. `_mm_setzero_ps` (SSE).
    unsafe fn zero_q() -> Self::Q;
    /// Every lane `x`. `_mm_set1_ps` (SSE).
    unsafe fn set1_q(x: f32) -> Self::Q;
    /// Four floats from `p`. `_mm_loadu_ps` (SSE).
    unsafe fn loadu_q(p: *const f32) -> Self::Q;
    /// Four floats to `p`. `_mm_storeu_ps` (SSE).
    unsafe fn storeu_q(p: *mut f32, a: Self::Q);
    /// IEEE `a + b` per lane. `_mm_add_ps` (SSE).
    unsafe fn add_q(a: Self::Q, b: Self::Q) -> Self::Q;
    /// IEEE `a * b` per lane. `_mm_mul_ps` (SSE).
    unsafe fn mul_q(a: Self::Q, b: Self::Q) -> Self::Q;
    /// `a * b + c` with one rounding. `_mm_fmadd_ps` (FMA).
    unsafe fn fmadd_q(a: Self::Q, b: Self::Q, c: Self::Q) -> Self::Q;
}

/// The hardware: each method one intrinsic.
#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
pub(crate) struct Avx2;

#[cfg(target_arch = "x86_64")]
impl Simd for Avx2 {
    type I = std::arch::x86_64::__m256i;
    type H = std::arch::x86_64::__m128i;
    type F = std::arch::x86_64::__m256;
    type Q = std::arch::x86_64::__m128;

    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn zero_i() -> Self::I {
        std::arch::x86_64::_mm256_setzero_si256()
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn set1_i32(x: i32) -> Self::I {
        std::arch::x86_64::_mm256_set1_epi32(x)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn loadu_i(p: *const u8) -> Self::I {
        std::arch::x86_64::_mm256_loadu_si256(p.cast())
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn storeu_i(p: *mut u8, a: Self::I) {
        std::arch::x86_64::_mm256_storeu_si256(p.cast(), a)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn add_i32(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_add_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn sub_i32(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_sub_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn mullo_i32(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_mullo_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn madd_i16(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_madd_epi16(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn maddubs(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_maddubs_epi16(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn hadd_i32(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_hadd_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn permute4x64<const IMM: i32>(a: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_permute4x64_epi64::<IMM>(a)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn cvt_i8_i16(a: Self::H) -> Self::I {
        std::arch::x86_64::_mm256_cvtepi8_epi16(a)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn cvt_u8_i16(a: Self::H) -> Self::I {
        std::arch::x86_64::_mm256_cvtepu8_epi16(a)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn cvt_i16_i32(a: Self::H) -> Self::I {
        std::arch::x86_64::_mm256_cvtepi16_epi32(a)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn add_i16(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_add_epi16(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn sub_i16(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_sub_epi16(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn set1_i16(x: i16) -> Self::I {
        std::arch::x86_64::_mm256_set1_epi16(x)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn unpacklo_i16(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_unpacklo_epi16(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn unpackhi_i16(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_unpackhi_epi16(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn permute2x128<const IMM: i32>(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_permute2x128_si256::<IMM>(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn min_i32(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_min_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn max_i32(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_max_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn packus_i32(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_packus_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn srav_i32(a: Self::I, c: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_srav_epi32(a, c)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn srai_i32<const IMM: i32>(a: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_srai_epi32::<IMM>(a)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn slli_i32<const IMM: i32>(a: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_slli_epi32::<IMM>(a)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn srli_i32<const IMM: i32>(a: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_srli_epi32::<IMM>(a)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn and_i(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_and_si256(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn or_i(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_or_si256(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn xor_i(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_xor_si256(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn andnot_i(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_andnot_si256(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn cmpgt_i32(a: Self::I, b: Self::I) -> Self::I {
        std::arch::x86_64::_mm256_cmpgt_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn lo_i(a: Self::I) -> Self::H {
        std::arch::x86_64::_mm256_castsi256_si128(a)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    unsafe fn hi_i(a: Self::I) -> Self::H {
        std::arch::x86_64::_mm256_extracti128_si256::<1>(a)
    }

    #[inline]
    #[target_feature(enable = "sse2")]
    unsafe fn loadu_h(p: *const u8) -> Self::H {
        std::arch::x86_64::_mm_loadu_si128(p.cast())
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    unsafe fn loadl_h(p: *const u8) -> Self::H {
        std::arch::x86_64::_mm_loadl_epi64(p.cast())
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    unsafe fn storeu_h(p: *mut u8, a: Self::H) {
        std::arch::x86_64::_mm_storeu_si128(p.cast(), a)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    unsafe fn storel_h(p: *mut u8, a: Self::H) {
        std::arch::x86_64::_mm_storel_epi64(p.cast(), a)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    unsafe fn set1_h_i8(x: i8) -> Self::H {
        std::arch::x86_64::_mm_set1_epi8(x)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    unsafe fn xor_h(a: Self::H, b: Self::H) -> Self::H {
        std::arch::x86_64::_mm_xor_si128(a, b)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    unsafe fn unpacklo_i32_h(a: Self::H, b: Self::H) -> Self::H {
        std::arch::x86_64::_mm_unpacklo_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    unsafe fn unpackhi_i32_h(a: Self::H, b: Self::H) -> Self::H {
        std::arch::x86_64::_mm_unpackhi_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    unsafe fn unpacklo_i64_h(a: Self::H, b: Self::H) -> Self::H {
        std::arch::x86_64::_mm_unpacklo_epi64(a, b)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    unsafe fn unpackhi_i64_h(a: Self::H, b: Self::H) -> Self::H {
        std::arch::x86_64::_mm_unpackhi_epi64(a, b)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    unsafe fn packus_i16_h(a: Self::H, b: Self::H) -> Self::H {
        std::arch::x86_64::_mm_packus_epi16(a, b)
    }

    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn zero_f() -> Self::F {
        std::arch::x86_64::_mm256_setzero_ps()
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn set1_f(x: f32) -> Self::F {
        std::arch::x86_64::_mm256_set1_ps(x)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn loadu_f(p: *const f32) -> Self::F {
        std::arch::x86_64::_mm256_loadu_ps(p)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn storeu_f(p: *mut f32, a: Self::F) {
        std::arch::x86_64::_mm256_storeu_ps(p, a)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn add_f(a: Self::F, b: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_add_ps(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn sub_f(a: Self::F, b: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_sub_ps(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn mul_f(a: Self::F, b: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_mul_ps(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn div_f(a: Self::F, b: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_div_ps(a, b)
    }
    #[inline]
    #[target_feature(enable = "fma")]
    unsafe fn fmadd_f(a: Self::F, b: Self::F, c: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_fmadd_ps(a, b, c)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn max_f(a: Self::F, b: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_max_ps(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn min_f(a: Self::F, b: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_min_ps(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn cmpgt_f(a: Self::F, b: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_cmp_ps::<{ std::arch::x86_64::_CMP_GT_OQ }>(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn cmplt_f(a: Self::F, b: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_cmp_ps::<{ std::arch::x86_64::_CMP_LT_OQ }>(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn cmpge_f(a: Self::F, b: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_cmp_ps::<{ std::arch::x86_64::_CMP_GE_OQ }>(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn cmpunord_f(a: Self::F, b: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_cmp_ps::<{ std::arch::x86_64::_CMP_UNORD_Q }>(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn blendv_f(a: Self::F, b: Self::F, m: Self::F) -> Self::F {
        std::arch::x86_64::_mm256_blendv_ps(a, b, m)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn cvt_i32_f(a: Self::I) -> Self::F {
        std::arch::x86_64::_mm256_cvtepi32_ps(a)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn cvt_f_i32(a: Self::F) -> Self::I {
        std::arch::x86_64::_mm256_cvtps_epi32(a)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn cvtt_f_i32(a: Self::F) -> Self::I {
        std::arch::x86_64::_mm256_cvttps_epi32(a)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn f_as_i(a: Self::F) -> Self::I {
        std::arch::x86_64::_mm256_castps_si256(a)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn i_as_f(a: Self::I) -> Self::F {
        std::arch::x86_64::_mm256_castsi256_ps(a)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn lo_f(a: Self::F) -> Self::Q {
        std::arch::x86_64::_mm256_castps256_ps128(a)
    }
    #[inline]
    #[target_feature(enable = "avx")]
    unsafe fn hi_f(a: Self::F) -> Self::Q {
        std::arch::x86_64::_mm256_extractf128_ps::<1>(a)
    }

    #[inline]
    #[target_feature(enable = "sse")]
    unsafe fn zero_q() -> Self::Q {
        std::arch::x86_64::_mm_setzero_ps()
    }
    #[inline]
    #[target_feature(enable = "sse")]
    unsafe fn set1_q(x: f32) -> Self::Q {
        std::arch::x86_64::_mm_set1_ps(x)
    }
    #[inline]
    #[target_feature(enable = "sse")]
    unsafe fn loadu_q(p: *const f32) -> Self::Q {
        std::arch::x86_64::_mm_loadu_ps(p)
    }
    #[inline]
    #[target_feature(enable = "sse")]
    unsafe fn storeu_q(p: *mut f32, a: Self::Q) {
        std::arch::x86_64::_mm_storeu_ps(p, a)
    }
    #[inline]
    #[target_feature(enable = "sse")]
    unsafe fn add_q(a: Self::Q, b: Self::Q) -> Self::Q {
        std::arch::x86_64::_mm_add_ps(a, b)
    }
    #[inline]
    #[target_feature(enable = "sse")]
    unsafe fn mul_q(a: Self::Q, b: Self::Q) -> Self::Q {
        std::arch::x86_64::_mm_mul_ps(a, b)
    }
    #[inline]
    #[target_feature(enable = "fma")]
    unsafe fn fmadd_q(a: Self::Q, b: Self::Q, c: Self::Q) -> Self::Q {
        std::arch::x86_64::_mm_fmadd_ps(a, b, c)
    }
}

/// The lane model, for tests on any machine.
#[cfg(test)]
#[derive(Clone, Copy)]
pub(crate) struct Emu;

/// 32 bytes, lane 0 first (little-endian lanes, as on x86).
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct E256(pub [u8; 32]);

/// 16 bytes.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct E128(pub [u8; 16]);

#[cfg(test)]
macro_rules! lanes {
    ($t:ident, $n:expr) => {
        #[allow(dead_code)]
        impl $t {
            fn i16(&self, i: usize) -> i16 {
                i16::from_le_bytes([self.0[2 * i], self.0[2 * i + 1]])
            }
            fn i32(&self, i: usize) -> i32 {
                i32::from_le_bytes(self.0[4 * i..4 * i + 4].try_into().expect("4"))
            }
            fn u64(&self, i: usize) -> u64 {
                u64::from_le_bytes(self.0[8 * i..8 * i + 8].try_into().expect("8"))
            }
            fn from_i16(f: impl Fn(usize) -> i16) -> $t {
                let mut b = [0u8; $n];
                for i in 0..$n / 2 {
                    b[2 * i..2 * i + 2].copy_from_slice(&f(i).to_le_bytes());
                }
                $t(b)
            }
            fn from_i32(f: impl Fn(usize) -> i32) -> $t {
                let mut b = [0u8; $n];
                for i in 0..$n / 4 {
                    b[4 * i..4 * i + 4].copy_from_slice(&f(i).to_le_bytes());
                }
                $t(b)
            }
            fn from_u64(f: impl Fn(usize) -> u64) -> $t {
                let mut b = [0u8; $n];
                for i in 0..$n / 8 {
                    b[8 * i..8 * i + 8].copy_from_slice(&f(i).to_le_bytes());
                }
                $t(b)
            }
        }
    };
}
#[cfg(test)]
lanes!(E256, 32);
#[cfg(test)]
lanes!(E128, 16);

#[cfg(test)]
fn mask(c: bool) -> f32 {
    f32::from_bits(if c { u32::MAX } else { 0 })
}

/// f32 to i32 as the x86 conversions do it: `i32::MIN` for NaN and anything outside the range.
#[cfg(test)]
pub(crate) fn x86_cvt(r: f32) -> i32 {
    if r.is_nan() || !(-2_147_483_648.0..2_147_483_648.0).contains(&r) {
        i32::MIN
    } else {
        r as i32
    }
}

#[cfg(test)]
impl Simd for Emu {
    type I = E256;
    type H = E128;
    type F = [f32; 8];
    type Q = [f32; 4];

    unsafe fn zero_i() -> E256 {
        E256([0; 32])
    }
    unsafe fn set1_i32(x: i32) -> E256 {
        E256::from_i32(|_| x)
    }
    unsafe fn loadu_i(p: *const u8) -> E256 {
        E256(std::ptr::read_unaligned(p.cast()))
    }
    unsafe fn storeu_i(p: *mut u8, a: E256) {
        std::ptr::write_unaligned(p.cast(), a.0)
    }
    unsafe fn add_i32(a: E256, b: E256) -> E256 {
        E256::from_i32(|l| a.i32(l).wrapping_add(b.i32(l)))
    }
    unsafe fn sub_i32(a: E256, b: E256) -> E256 {
        E256::from_i32(|l| a.i32(l).wrapping_sub(b.i32(l)))
    }
    unsafe fn mullo_i32(a: E256, b: E256) -> E256 {
        E256::from_i32(|l| a.i32(l).wrapping_mul(b.i32(l)))
    }
    unsafe fn madd_i16(a: E256, b: E256) -> E256 {
        E256::from_i32(|j| {
            let p0 = i64::from(a.i16(2 * j)) * i64::from(b.i16(2 * j));
            let p1 = i64::from(a.i16(2 * j + 1)) * i64::from(b.i16(2 * j + 1));
            (p0 + p1) as i32
        })
    }
    unsafe fn maddubs(a: E256, b: E256) -> E256 {
        E256::from_i16(|j| {
            let p = |i: usize| i32::from(a.0[i]) * i32::from(b.0[i] as i8);
            (p(2 * j) + p(2 * j + 1)).clamp(-32768, 32767) as i16
        })
    }
    unsafe fn hadd_i32(a: E256, b: E256) -> E256 {
        E256::from_i32(|l| {
            let (h, p) = (l / 4, l % 4);
            let s = if p < 2 { a } else { b };
            let i = 4 * h + 2 * (p % 2);
            s.i32(i).wrapping_add(s.i32(i + 1))
        })
    }
    unsafe fn permute4x64<const IMM: i32>(a: E256) -> E256 {
        E256::from_u64(|i| a.u64(((IMM as usize) >> (2 * i)) & 3))
    }
    unsafe fn cvt_i8_i16(a: E128) -> E256 {
        E256::from_i16(|l| i16::from(a.0[l] as i8))
    }
    unsafe fn cvt_u8_i16(a: E128) -> E256 {
        E256::from_i16(|l| i16::from(a.0[l]))
    }
    unsafe fn cvt_i16_i32(a: E128) -> E256 {
        E256::from_i32(|l| i32::from(a.i16(l)))
    }
    unsafe fn add_i16(a: E256, b: E256) -> E256 {
        E256::from_i16(|l| a.i16(l).wrapping_add(b.i16(l)))
    }
    unsafe fn sub_i16(a: E256, b: E256) -> E256 {
        E256::from_i16(|l| a.i16(l).wrapping_sub(b.i16(l)))
    }
    unsafe fn set1_i16(x: i16) -> E256 {
        E256::from_i16(|_| x)
    }
    unsafe fn unpacklo_i16(a: E256, b: E256) -> E256 {
        E256::from_i16(|l| {
            let (h, p) = (l / 8, l % 8);
            let s = if p % 2 == 0 { a } else { b };
            s.i16(8 * h + p / 2)
        })
    }
    unsafe fn unpackhi_i16(a: E256, b: E256) -> E256 {
        E256::from_i16(|l| {
            let (h, p) = (l / 8, l % 8);
            let s = if p % 2 == 0 { a } else { b };
            s.i16(8 * h + 4 + p / 2)
        })
    }
    unsafe fn permute2x128<const IMM: i32>(a: E256, b: E256) -> E256 {
        let src = |sel: i32| -> [u8; 16] {
            let v = if sel & 2 == 0 { a } else { b };
            let o = (sel as usize & 1) * 16;
            v.0[o..o + 16].try_into().expect("16")
        };
        let mut r = [0u8; 32];
        r[..16].copy_from_slice(&src(IMM & 3));
        r[16..].copy_from_slice(&src((IMM >> 4) & 3));
        E256(r)
    }
    unsafe fn min_i32(a: E256, b: E256) -> E256 {
        E256::from_i32(|l| a.i32(l).min(b.i32(l)))
    }
    unsafe fn max_i32(a: E256, b: E256) -> E256 {
        E256::from_i32(|l| a.i32(l).max(b.i32(l)))
    }
    unsafe fn packus_i32(a: E256, b: E256) -> E256 {
        E256::from_i16(|l| {
            let (h, p) = (l / 8, l % 8);
            let s = if p < 4 { a } else { b };
            s.i32(4 * h + p % 4).clamp(0, 65535) as u16 as i16
        })
    }
    unsafe fn srav_i32(a: E256, c: E256) -> E256 {
        E256::from_i32(|l| a.i32(l) >> (c.i32(l) as u32).min(31))
    }
    unsafe fn srai_i32<const IMM: i32>(a: E256) -> E256 {
        E256::from_i32(|l| a.i32(l) >> IMM)
    }
    unsafe fn slli_i32<const IMM: i32>(a: E256) -> E256 {
        E256::from_i32(|l| ((a.i32(l) as u32) << IMM) as i32)
    }
    unsafe fn srli_i32<const IMM: i32>(a: E256) -> E256 {
        E256::from_i32(|l| ((a.i32(l) as u32) >> IMM) as i32)
    }
    unsafe fn and_i(a: E256, b: E256) -> E256 {
        E256(std::array::from_fn(|i| a.0[i] & b.0[i]))
    }
    unsafe fn or_i(a: E256, b: E256) -> E256 {
        E256(std::array::from_fn(|i| a.0[i] | b.0[i]))
    }
    unsafe fn xor_i(a: E256, b: E256) -> E256 {
        E256(std::array::from_fn(|i| a.0[i] ^ b.0[i]))
    }
    unsafe fn andnot_i(a: E256, b: E256) -> E256 {
        E256(std::array::from_fn(|i| !a.0[i] & b.0[i]))
    }
    unsafe fn cmpgt_i32(a: E256, b: E256) -> E256 {
        E256::from_i32(|l| if a.i32(l) > b.i32(l) { -1 } else { 0 })
    }
    unsafe fn lo_i(a: E256) -> E128 {
        E128(a.0[..16].try_into().expect("16"))
    }
    unsafe fn hi_i(a: E256) -> E128 {
        E128(a.0[16..].try_into().expect("16"))
    }

    unsafe fn loadu_h(p: *const u8) -> E128 {
        E128(std::ptr::read_unaligned(p.cast()))
    }
    unsafe fn loadl_h(p: *const u8) -> E128 {
        let lo: [u8; 8] = std::ptr::read_unaligned(p.cast());
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&lo);
        E128(b)
    }
    unsafe fn storeu_h(p: *mut u8, a: E128) {
        std::ptr::write_unaligned(p.cast(), a.0)
    }
    unsafe fn storel_h(p: *mut u8, a: E128) {
        let lo: [u8; 8] = a.0[..8].try_into().expect("8");
        std::ptr::write_unaligned(p.cast(), lo)
    }
    unsafe fn set1_h_i8(x: i8) -> E128 {
        E128([x as u8; 16])
    }
    unsafe fn xor_h(a: E128, b: E128) -> E128 {
        E128(std::array::from_fn(|i| a.0[i] ^ b.0[i]))
    }
    unsafe fn unpacklo_i32_h(a: E128, b: E128) -> E128 {
        E128::from_i32(|l| {
            if l % 2 == 0 {
                a.i32(l / 2)
            } else {
                b.i32(l / 2)
            }
        })
    }
    unsafe fn unpackhi_i32_h(a: E128, b: E128) -> E128 {
        E128::from_i32(|l| {
            if l % 2 == 0 {
                a.i32(2 + l / 2)
            } else {
                b.i32(2 + l / 2)
            }
        })
    }
    unsafe fn unpacklo_i64_h(a: E128, b: E128) -> E128 {
        E128::from_u64(|l| if l == 0 { a.u64(0) } else { b.u64(0) })
    }
    unsafe fn unpackhi_i64_h(a: E128, b: E128) -> E128 {
        E128::from_u64(|l| if l == 0 { a.u64(1) } else { b.u64(1) })
    }
    unsafe fn packus_i16_h(a: E128, b: E128) -> E128 {
        E128(std::array::from_fn(|l| {
            let s = if l < 8 { a } else { b };
            s.i16(l % 8).clamp(0, 255) as u8
        }))
    }

    unsafe fn zero_f() -> [f32; 8] {
        [0.0; 8]
    }
    unsafe fn set1_f(x: f32) -> [f32; 8] {
        [x; 8]
    }
    unsafe fn loadu_f(p: *const f32) -> [f32; 8] {
        std::ptr::read_unaligned(p.cast())
    }
    unsafe fn storeu_f(p: *mut f32, a: [f32; 8]) {
        std::ptr::write_unaligned(p.cast(), a)
    }
    unsafe fn add_f(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| a[l] + b[l])
    }
    unsafe fn sub_f(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| a[l] - b[l])
    }
    unsafe fn mul_f(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| a[l] * b[l])
    }
    unsafe fn div_f(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| a[l] / b[l])
    }
    unsafe fn fmadd_f(a: [f32; 8], b: [f32; 8], c: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| crate::ops::simd::exact_fma(a[l], b[l], c[l]))
    }
    unsafe fn max_f(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| if a[l] > b[l] { a[l] } else { b[l] })
    }
    unsafe fn min_f(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| if a[l] < b[l] { a[l] } else { b[l] })
    }
    unsafe fn cmpgt_f(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| mask(a[l] > b[l]))
    }
    unsafe fn cmplt_f(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| mask(a[l] < b[l]))
    }
    unsafe fn cmpge_f(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| mask(a[l] >= b[l]))
    }
    unsafe fn cmpunord_f(a: [f32; 8], b: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| mask(a[l].is_nan() || b[l].is_nan()))
    }
    unsafe fn blendv_f(a: [f32; 8], b: [f32; 8], m: [f32; 8]) -> [f32; 8] {
        std::array::from_fn(|l| {
            if m[l].to_bits() >> 31 == 1 {
                b[l]
            } else {
                a[l]
            }
        })
    }
    unsafe fn cvt_i32_f(a: E256) -> [f32; 8] {
        std::array::from_fn(|l| a.i32(l) as f32)
    }
    unsafe fn cvt_f_i32(a: [f32; 8]) -> E256 {
        E256::from_i32(|l| x86_cvt(a[l].round_ties_even()))
    }
    unsafe fn cvtt_f_i32(a: [f32; 8]) -> E256 {
        E256::from_i32(|l| x86_cvt(a[l].trunc()))
    }
    unsafe fn f_as_i(a: [f32; 8]) -> E256 {
        E256::from_i32(|l| a[l].to_bits() as i32)
    }
    unsafe fn i_as_f(a: E256) -> [f32; 8] {
        std::array::from_fn(|l| f32::from_bits(a.i32(l) as u32))
    }
    unsafe fn lo_f(a: [f32; 8]) -> [f32; 4] {
        std::array::from_fn(|l| a[l])
    }
    unsafe fn hi_f(a: [f32; 8]) -> [f32; 4] {
        std::array::from_fn(|l| a[4 + l])
    }

    unsafe fn zero_q() -> [f32; 4] {
        [0.0; 4]
    }
    unsafe fn set1_q(x: f32) -> [f32; 4] {
        [x; 4]
    }
    unsafe fn loadu_q(p: *const f32) -> [f32; 4] {
        std::ptr::read_unaligned(p.cast())
    }
    unsafe fn storeu_q(p: *mut f32, a: [f32; 4]) {
        std::ptr::write_unaligned(p.cast(), a)
    }
    unsafe fn add_q(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        std::array::from_fn(|l| a[l] + b[l])
    }
    unsafe fn mul_q(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        std::array::from_fn(|l| a[l] * b[l])
    }
    unsafe fn fmadd_q(a: [f32; 4], b: [f32; 4], c: [f32; 4]) -> [f32; 4] {
        std::array::from_fn(|l| crate::ops::simd::exact_fma(a[l], b[l], c[l]))
    }
}

/// Every [`Avx2`] method against its [`Emu`] model (x86-64 with AVX2 and FMA only): random bytes,
/// and floats drawn from the edge values (±0, ±inf, NaN of both signs, subnormals, the ends of the
/// i32 range, halfway values) mixed with random ones. Integer and bit-moving results must be equal
/// bit for bit; float arithmetic results too, except that two NaNs count as equal (the NaN a
/// computation returns is not specified the same way on the two sides).
#[cfg(all(test, target_arch = "x86_64"))]
mod hardware_tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 11
        }
        fn bytes<const N: usize>(&mut self) -> [u8; N] {
            std::array::from_fn(|_| self.next() as u8)
        }
        /// Bytes biased to the extremes of 8-, 16- and 32-bit lanes.
        fn edgy<const N: usize>(&mut self) -> [u8; N] {
            let mut b: [u8; N] = self.bytes();
            for x in b.iter_mut() {
                match self.next() % 6 {
                    0 => *x = 0x80,
                    1 => *x = 0x7f,
                    2 => *x = 0xff,
                    3 => *x = 0,
                    _ => {}
                }
            }
            b
        }
        fn float(&mut self) -> f32 {
            const EDGE: [f32; 22] = [
                0.0,
                -0.0,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NAN,
                -f32::NAN,
                1e-45,
                -1e-45,
                1.1754942e-38,
                -1.1754942e-38,
                2_147_483_648.0,
                -2_147_483_648.0,
                2_147_483_520.0,
                -2_147_483_904.0,
                0.5,
                1.5,
                2.5,
                -0.5,
                -2.5,
                8_388_609.5,
                3e38,
                -3e38,
            ];
            match self.next() % 4 {
                0 => EDGE[(self.next() % EDGE.len() as u64) as usize],
                1 => f32::from_bits(self.next() as u32),
                _ => (self.next() % 2_000_001) as f32 * 1e-3 - 1000.0,
            }
        }
        fn floats<const N: usize>(&mut self) -> [f32; N] {
            std::array::from_fn(|_| self.float())
        }
    }

    fn same_f(a: &[f32], b: &[f32]) -> bool {
        a.iter()
            .zip(b)
            .all(|(x, y)| x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()))
    }
    fn same_bits(a: &[f32], b: &[f32]) -> bool {
        a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
    }

    unsafe fn hi(b: [u8; 32]) -> (<Avx2 as Simd>::I, E256) {
        (Avx2::loadu_i(b.as_ptr()), E256(b))
    }
    unsafe fn hh(b: [u8; 16]) -> (<Avx2 as Simd>::H, E128) {
        (Avx2::loadu_h(b.as_ptr()), E128(b))
    }
    unsafe fn hf(v: [f32; 8]) -> (<Avx2 as Simd>::F, [f32; 8]) {
        (Avx2::loadu_f(v.as_ptr()), v)
    }
    unsafe fn hq(v: [f32; 4]) -> (<Avx2 as Simd>::Q, [f32; 4]) {
        (Avx2::loadu_q(v.as_ptr()), v)
    }
    unsafe fn out_i(a: <Avx2 as Simd>::I) -> [u8; 32] {
        let mut b = [0u8; 32];
        Avx2::storeu_i(b.as_mut_ptr(), a);
        b
    }
    unsafe fn out_h(a: <Avx2 as Simd>::H) -> [u8; 16] {
        let mut b = [0u8; 16];
        Avx2::storeu_h(b.as_mut_ptr(), a);
        b
    }
    unsafe fn out_f(a: <Avx2 as Simd>::F) -> [f32; 8] {
        let mut b = [0f32; 8];
        Avx2::storeu_f(b.as_mut_ptr(), a);
        b
    }
    unsafe fn out_q(a: <Avx2 as Simd>::Q) -> [f32; 4] {
        let mut b = [0f32; 4];
        Avx2::storeu_q(b.as_mut_ptr(), a);
        b
    }

    #[test]
    fn avx2_methods_match_the_lane_model() {
        let f = crate::ops::simd::features();
        if !f.avx2_fma {
            eprintln!("x86 lane model check skipped: the CPU lacks AVX2 or FMA");
            return;
        }
        let mut g = Rng(0x5eed);
        // SAFETY: AVX2 and FMA were detected above; all loads and stores use local arrays.
        unsafe {
            for _ in 0..20_000 {
                let (ai, ae) = hi(g.edgy());
                let (bi, be) = hi(g.edgy());
                let (_, ce) = hi(g.bytes());
                macro_rules! ii {
                    ($m:ident) => {
                        assert_eq!(out_i(Avx2::$m(ai, bi)), Emu::$m(ae, be).0, stringify!($m))
                    };
                }
                ii!(add_i32);
                ii!(sub_i32);
                ii!(mullo_i32);
                ii!(madd_i16);
                ii!(maddubs);
                ii!(hadd_i32);
                ii!(add_i16);
                ii!(sub_i16);
                ii!(unpacklo_i16);
                ii!(unpackhi_i16);
                ii!(min_i32);
                ii!(max_i32);
                ii!(packus_i32);
                ii!(and_i);
                ii!(or_i);
                ii!(xor_i);
                ii!(andnot_i);
                ii!(cmpgt_i32);
                // counts in 0..=40 (above 31 too)
                let cnt: [u8; 32] =
                    std::array::from_fn(|i| if i % 4 == 0 { ce.0[i] % 41 } else { 0 });
                let (cni, cne) = hi(cnt);
                assert_eq!(out_i(Avx2::srav_i32(ai, cni)), Emu::srav_i32(ae, cne).0);
                macro_rules! imm {
                    ($m:ident, $($k:literal),*) => {
                        $(assert_eq!(
                            out_i(Avx2::$m::<$k>(ai)),
                            Emu::$m::<$k>(ae).0,
                            "{} {}", stringify!($m), $k
                        );)*
                    };
                }
                imm!(permute4x64, 0, 0x55, 0xaa, 0xff, 0b11_01_10_00, 0x1b, 0x4e);
                imm!(srai_i32, 0, 1, 12, 23, 30, 31);
                imm!(slli_i32, 0, 1, 23, 31);
                imm!(srli_i32, 0, 1, 23, 31);
                macro_rules! p2 {
                    ($($k:literal),*) => {
                        $(assert_eq!(
                            out_i(Avx2::permute2x128::<$k>(ai, bi)),
                            Emu::permute2x128::<$k>(ae, be).0,
                            "permute2x128 {:#x}", $k
                        );)*
                    };
                }
                p2!(0x20, 0x31, 0x02, 0x13, 0x30, 0x21);
                let (hi_, he) = hh(g.edgy());
                let (hj, hje) = hh(g.edgy());
                assert_eq!(out_i(Avx2::cvt_i8_i16(hi_)), Emu::cvt_i8_i16(he).0);
                assert_eq!(out_i(Avx2::cvt_u8_i16(hi_)), Emu::cvt_u8_i16(he).0);
                assert_eq!(out_i(Avx2::cvt_i16_i32(hi_)), Emu::cvt_i16_i32(he).0);
                assert_eq!(out_h(Avx2::lo_i(ai)), Emu::lo_i(ae).0);
                assert_eq!(out_h(Avx2::hi_i(ai)), Emu::hi_i(ae).0);
                macro_rules! hh2 {
                    ($m:ident) => {
                        assert_eq!(out_h(Avx2::$m(hi_, hj)), Emu::$m(he, hje).0, stringify!($m))
                    };
                }
                hh2!(xor_h);
                hh2!(unpacklo_i32_h);
                hh2!(unpackhi_i32_h);
                hh2!(unpacklo_i64_h);
                hh2!(unpackhi_i64_h);
                hh2!(packus_i16_h);
                let src: [u8; 16] = g.bytes();
                let mut d1 = [9u8; 16];
                let mut d2 = [9u8; 16];
                Avx2::storel_h(d1.as_mut_ptr(), Avx2::loadl_h(src.as_ptr()));
                Emu::storel_h(d2.as_mut_ptr(), Emu::loadl_h(src.as_ptr()));
                assert_eq!(d1, d2);
                assert_eq!(
                    out_h(Avx2::loadl_h(src.as_ptr())),
                    Emu::loadl_h(src.as_ptr()).0
                );
                let x = g.next() as i32;
                assert_eq!(out_i(Avx2::set1_i32(x)), Emu::set1_i32(x).0);
                assert_eq!(out_i(Avx2::set1_i16(x as i16)), Emu::set1_i16(x as i16).0);
                assert_eq!(out_h(Avx2::set1_h_i8(x as i8)), Emu::set1_h_i8(x as i8).0);

                let (fa, fae) = hf(g.floats());
                let (fb, fbe) = hf(g.floats());
                let (fc, fce) = hf(g.floats());
                macro_rules! ff {
                    ($m:ident, $cmp:ident) => {
                        assert!(
                            $cmp(&out_f(Avx2::$m(fa, fb)), &Emu::$m(fae, fbe)),
                            "{} {:?} {:?}",
                            stringify!($m),
                            fae,
                            fbe
                        )
                    };
                }
                ff!(add_f, same_f);
                ff!(sub_f, same_f);
                ff!(mul_f, same_f);
                ff!(div_f, same_f);
                ff!(max_f, same_bits);
                ff!(min_f, same_bits);
                ff!(cmpgt_f, same_bits);
                ff!(cmplt_f, same_bits);
                ff!(cmpge_f, same_bits);
                ff!(cmpunord_f, same_bits);
                assert!(same_f(
                    &out_f(Avx2::fmadd_f(fa, fb, fc)),
                    &Emu::fmadd_f(fae, fbe, fce)
                ));
                assert!(same_bits(
                    &out_f(Avx2::blendv_f(fa, fb, fc)),
                    &Emu::blendv_f(fae, fbe, fce)
                ));
                assert_eq!(out_i(Avx2::cvt_f_i32(fa)), Emu::cvt_f_i32(fae).0, "{fae:?}");
                assert_eq!(
                    out_i(Avx2::cvtt_f_i32(fa)),
                    Emu::cvtt_f_i32(fae).0,
                    "{fae:?}"
                );
                assert!(same_bits(&out_f(Avx2::cvt_i32_f(ai)), &Emu::cvt_i32_f(ae)));
                assert_eq!(out_i(Avx2::f_as_i(fa)), Emu::f_as_i(fae).0);
                assert!(same_bits(&out_f(Avx2::i_as_f(ai)), &Emu::i_as_f(ae)));
                assert!(same_bits(&out_q(Avx2::lo_f(fa)), &Emu::lo_f(fae)));
                assert!(same_bits(&out_q(Avx2::hi_f(fa)), &Emu::hi_f(fae)));
                let (qa, qae) = hq(g.floats());
                let (qb, qbe) = hq(g.floats());
                let (qc, qce) = hq(g.floats());
                assert!(same_f(&out_q(Avx2::add_q(qa, qb)), &Emu::add_q(qae, qbe)));
                assert!(same_f(&out_q(Avx2::mul_q(qa, qb)), &Emu::mul_q(qae, qbe)));
                assert!(same_f(
                    &out_q(Avx2::fmadd_q(qa, qb, qc)),
                    &Emu::fmadd_q(qae, qbe, qce)
                ));
                let y = g.float();
                assert!(same_bits(&out_f(Avx2::set1_f(y)), &Emu::set1_f(y)));
                assert!(same_bits(&out_q(Avx2::set1_q(y)), &Emu::set1_q(y)));
            }
            assert!(same_bits(&out_f(Avx2::zero_f()), &Emu::zero_f()));
            assert!(same_bits(&out_q(Avx2::zero_q()), &Emu::zero_q()));
            assert_eq!(out_i(Avx2::zero_i()), Emu::zero_i().0);
        }
    }

    /// The conversions on the values where rounding and range matter most.
    #[test]
    fn conversions_at_the_edges() {
        if !crate::ops::simd::features().avx2_fma {
            return;
        }
        let vals = [
            0.5f32,
            1.5,
            2.5,
            -0.5,
            -1.5,
            -2.5,
            2_147_483_520.0,
            2_147_483_648.0,
            -2_147_483_648.0,
            -2_147_483_904.0,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            -0.0,
            8_388_608.5,
            16_777_217.0,
        ];
        for c in vals.chunks(8) {
            let mut v = [0f32; 8];
            v[..c.len()].copy_from_slice(c);
            // SAFETY: AVX2 was detected above.
            unsafe {
                let (a, e) = hf(v);
                assert_eq!(out_i(Avx2::cvt_f_i32(a)), Emu::cvt_f_i32(e).0, "{v:?}");
                assert_eq!(out_i(Avx2::cvtt_f_i32(a)), Emu::cvtt_f_i32(e).0, "{v:?}");
            }
        }
    }
}
