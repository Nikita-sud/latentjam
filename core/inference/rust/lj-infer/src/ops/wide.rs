// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Lane-wise x86-64 vector operations whose meaning does not depend on the vector's width, so
//! that one kernel serves 256 and 512 bits:
//!
//! * [`Wide`]: loads, stores, arithmetic, conversions; [`Wide::W`] lanes of 32 bits. Every
//!   [`Simd`] type (AVX2, and its lane model) is a `Wide` of 8 lanes; [`Avx512`] has 16.
//! * [`Dot`]: `vpdpbusd`, the int8 dot product (AVX512-VNNI on [`Avx512`], AVX-VNNI on `Avx2`).
//! * [`Zmm`]: what only the 512-bit kernels use: partial loads and stores, narrowing to bytes.
//!
//! As in `super::x86`, each hardware method is one intrinsic (named in its comment) and has a lane
//! model ([`Emu16`]) written from its documented meaning; the tests run the kernels on the models
//! on any machine and compare hardware and model where the CPU has the instructions. Signatures and
//! meanings are those of Rust's `core::arch::x86_64` documentation.
//!
//! A kernel whose elements do not depend on each other gives the same bits at every width: each
//! lane goes through the same IEEE operations in the same order, fused where the plain code is
//! fused. AVX-512 changes neither rounding nor subnormals (no embedded rounding is used, MXCSR is
//! the default one).

#![allow(clippy::missing_safety_doc)]

use super::x86::Simd;

/// `W` lanes of 32 bits, as integers (`I`) and floats (`F`). All methods are `unsafe`: loads and
/// stores go through raw pointers (any alignment), and the CPU must have the type's features.
pub(crate) trait Wide {
    const W: usize;
    type I: Copy;
    type F: Copy;

    /// Every lane `x`.
    unsafe fn set1_i32(x: i32) -> Self::I;
    /// `4 W` bytes from `p`.
    unsafe fn loadu_i(p: *const u8) -> Self::I;
    /// `4 W` bytes to `p`.
    unsafe fn storeu_i(p: *mut u8, a: Self::I);
    /// `a + b` modulo 2^32.
    unsafe fn add_i32(a: Self::I, b: Self::I) -> Self::I;
    /// `a * b` modulo 2^32.
    unsafe fn mullo_i32(a: Self::I, b: Self::I) -> Self::I;
    unsafe fn and_i(a: Self::I, b: Self::I) -> Self::I;
    unsafe fn or_i(a: Self::I, b: Self::I) -> Self::I;
    unsafe fn xor_i(a: Self::I, b: Self::I) -> Self::I;
    /// Logical shift left by 23, the position of a float's exponent.
    unsafe fn shl23(a: Self::I) -> Self::I;

    unsafe fn zero_f() -> Self::F;
    unsafe fn set1_f(x: f32) -> Self::F;
    unsafe fn loadu_f(p: *const f32) -> Self::F;
    unsafe fn storeu_f(p: *mut f32, a: Self::F);
    unsafe fn add_f(a: Self::F, b: Self::F) -> Self::F;
    unsafe fn sub_f(a: Self::F, b: Self::F) -> Self::F;
    unsafe fn mul_f(a: Self::F, b: Self::F) -> Self::F;
    unsafe fn div_f(a: Self::F, b: Self::F) -> Self::F;
    /// `a * b + c`, one rounding.
    unsafe fn fmadd_f(a: Self::F, b: Self::F, c: Self::F) -> Self::F;
    /// `if a > b { a } else { b }` (`b` for a NaN or two zeros).
    unsafe fn max_f(a: Self::F, b: Self::F) -> Self::F;
    /// `if a < b { a } else { b }`.
    unsafe fn min_f(a: Self::F, b: Self::F) -> Self::F;
    /// `if a > b { x } else { y }` (`y` for a NaN).
    unsafe fn pick_gt_f(a: Self::F, b: Self::F, x: Self::F, y: Self::F) -> Self::F;
    /// `i32 as f32`, to nearest even.
    unsafe fn cvt_i32_f(a: Self::I) -> Self::F;
    /// To nearest even; `i32::MIN` for NaN and out of range.
    unsafe fn cvt_f_i32(a: Self::F) -> Self::I;
    /// Toward zero; `i32::MIN` for NaN and out of range.
    unsafe fn cvtt_f_i32(a: Self::F) -> Self::I;
    unsafe fn f_as_i(a: Self::F) -> Self::I;
    unsafe fn i_as_f(a: Self::I) -> Self::F;
}

macro_rules! forward {
    ($($name:ident($($a:ident: $t:ty),*) $(-> $r:ty)?;)*) => {
        $(
            #[inline(always)]
            unsafe fn $name($($a: $t),*) $(-> $r)? {
                <S as Simd>::$name($($a),*)
            }
        )*
    };
}

impl<S: Simd> Wide for S {
    const W: usize = 8;
    type I = <S as Simd>::I;
    type F = <S as Simd>::F;

    forward! {
        set1_i32(x: i32) -> <S as Simd>::I;
        loadu_i(p: *const u8) -> <S as Simd>::I;
        storeu_i(p: *mut u8, a: <S as Simd>::I);
        add_i32(a: <S as Simd>::I, b: <S as Simd>::I) -> <S as Simd>::I;
        mullo_i32(a: <S as Simd>::I, b: <S as Simd>::I) -> <S as Simd>::I;
        and_i(a: <S as Simd>::I, b: <S as Simd>::I) -> <S as Simd>::I;
        or_i(a: <S as Simd>::I, b: <S as Simd>::I) -> <S as Simd>::I;
        xor_i(a: <S as Simd>::I, b: <S as Simd>::I) -> <S as Simd>::I;
        zero_f() -> <S as Simd>::F;
        set1_f(x: f32) -> <S as Simd>::F;
        loadu_f(p: *const f32) -> <S as Simd>::F;
        storeu_f(p: *mut f32, a: <S as Simd>::F);
        add_f(a: <S as Simd>::F, b: <S as Simd>::F) -> <S as Simd>::F;
        sub_f(a: <S as Simd>::F, b: <S as Simd>::F) -> <S as Simd>::F;
        mul_f(a: <S as Simd>::F, b: <S as Simd>::F) -> <S as Simd>::F;
        div_f(a: <S as Simd>::F, b: <S as Simd>::F) -> <S as Simd>::F;
        fmadd_f(a: <S as Simd>::F, b: <S as Simd>::F, c: <S as Simd>::F) -> <S as Simd>::F;
        max_f(a: <S as Simd>::F, b: <S as Simd>::F) -> <S as Simd>::F;
        min_f(a: <S as Simd>::F, b: <S as Simd>::F) -> <S as Simd>::F;
        cvt_i32_f(a: <S as Simd>::I) -> <S as Simd>::F;
        cvt_f_i32(a: <S as Simd>::F) -> <S as Simd>::I;
        cvtt_f_i32(a: <S as Simd>::F) -> <S as Simd>::I;
        f_as_i(a: <S as Simd>::F) -> <S as Simd>::I;
        i_as_f(a: <S as Simd>::I) -> <S as Simd>::F;
    }
    #[inline(always)]
    unsafe fn shl23(a: <S as Simd>::I) -> <S as Simd>::I {
        S::slli_i32::<23>(a)
    }
    #[inline(always)]
    unsafe fn pick_gt_f(
        a: <S as Simd>::F,
        b: <S as Simd>::F,
        x: <S as Simd>::F,
        y: <S as Simd>::F,
    ) -> <S as Simd>::F {
        S::blendv_f(y, x, S::cmpgt_f(a, b))
    }
}

/// The int8 dot product.
pub(crate) trait Dot: Wide {
    /// Per 32-bit lane `l`: `acc[l] + sum over t in 0..4 of u8(a[4l + t]) * i8(b[4l + t])`,
    /// modulo 2^32. `a`'s bytes are unsigned and `b`'s signed; the four products and their sum are
    /// exact, nothing saturates.
    unsafe fn dpbusd(acc: Self::I, a: Self::I, b: Self::I) -> Self::I;
}

/// The 512-bit extras.
pub(crate) trait Zmm: Wide {
    /// The first `n <= W` floats from `p`, zeros after them; reads nothing past them.
    unsafe fn load_first(p: *const f32, n: usize) -> Self::F;
    /// The first `n <= W` lanes to `p`; writes nothing past them.
    unsafe fn store_first(p: *mut f32, a: Self::F, n: usize);
    /// The low byte of each lane, `W` bytes, to `p`.
    unsafe fn store_low_bytes(p: *mut u8, a: Self::I);
}

#[cfg(target_arch = "x86_64")]
impl Dot for super::x86::Avx2 {
    /// `_mm256_dpbusd_avx_epi32(src, a: unsigned, b: signed)` (AVX-VNNI, the VEX form).
    #[inline]
    #[target_feature(enable = "avxvnni")]
    unsafe fn dpbusd(
        acc: std::arch::x86_64::__m256i,
        a: std::arch::x86_64::__m256i,
        b: std::arch::x86_64::__m256i,
    ) -> std::arch::x86_64::__m256i {
        std::arch::x86_64::_mm256_dpbusd_avx_epi32(acc, a, b)
    }
}

/// `Avx2` with the EVEX form of the 256-bit `vpdpbusd`, for the tests. Processors with AVX512-VNNI
/// but without AVX-VNNI (Ice Lake servers, Zen 4: most machines of CI) cannot run the VEX form
/// that [`Dot`] uses on `Avx2`; the EVEX form (AVX512-VNNI with VL) is the same operation on the
/// same registers, so there the 256-bit kernel runs on hardware through this type.
#[cfg(all(target_arch = "x86_64", test))]
#[derive(Clone, Copy)]
pub(crate) struct Avx2Evex;

#[cfg(all(target_arch = "x86_64", test))]
mod evex {
    use super::{super::x86::Avx2, Avx2Evex, Dot, Wide};
    use std::arch::x86_64::*;

    macro_rules! as_avx2 {
        ($($name:ident($($a:ident: $t:ty),*) $(-> $r:ty)?;)*) => {
            $(
                #[inline(always)]
                unsafe fn $name($($a: $t),*) $(-> $r)? {
                    <Avx2 as Wide>::$name($($a),*)
                }
            )*
        };
    }

    impl Wide for Avx2Evex {
        const W: usize = 8;
        type I = __m256i;
        type F = __m256;

        as_avx2! {
            set1_i32(x: i32) -> __m256i;
            loadu_i(p: *const u8) -> __m256i;
            storeu_i(p: *mut u8, a: __m256i);
            add_i32(a: __m256i, b: __m256i) -> __m256i;
            mullo_i32(a: __m256i, b: __m256i) -> __m256i;
            and_i(a: __m256i, b: __m256i) -> __m256i;
            or_i(a: __m256i, b: __m256i) -> __m256i;
            xor_i(a: __m256i, b: __m256i) -> __m256i;
            shl23(a: __m256i) -> __m256i;
            zero_f() -> __m256;
            set1_f(x: f32) -> __m256;
            loadu_f(p: *const f32) -> __m256;
            storeu_f(p: *mut f32, a: __m256);
            add_f(a: __m256, b: __m256) -> __m256;
            sub_f(a: __m256, b: __m256) -> __m256;
            mul_f(a: __m256, b: __m256) -> __m256;
            div_f(a: __m256, b: __m256) -> __m256;
            fmadd_f(a: __m256, b: __m256, c: __m256) -> __m256;
            max_f(a: __m256, b: __m256) -> __m256;
            min_f(a: __m256, b: __m256) -> __m256;
            pick_gt_f(a: __m256, b: __m256, x: __m256, y: __m256) -> __m256;
            cvt_i32_f(a: __m256i) -> __m256;
            cvt_f_i32(a: __m256) -> __m256i;
            cvtt_f_i32(a: __m256) -> __m256i;
            f_as_i(a: __m256) -> __m256i;
            i_as_f(a: __m256i) -> __m256;
        }
    }

    impl Dot for Avx2Evex {
        /// `_mm256_dpbusd_epi32(src, a: unsigned, b: signed)` (AVX512-VNNI with VL).
        #[inline]
        #[target_feature(enable = "avx512vnni,avx512vl")]
        unsafe fn dpbusd(acc: __m256i, a: __m256i, b: __m256i) -> __m256i {
            _mm256_dpbusd_epi32(acc, a, b)
        }
    }
}

/// 512 bits: AVX-512 F, BW, DQ, VL and VNNI (`Features::avx512_vnni`).
#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
pub(crate) struct Avx512;

#[cfg(target_arch = "x86_64")]
mod hardware {
    use super::{Avx512, Dot, Wide, Zmm};
    use std::arch::x86_64::*;

    impl Wide for Avx512 {
        const W: usize = 16;
        type I = __m512i;
        type F = __m512;

        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn set1_i32(x: i32) -> __m512i {
            _mm512_set1_epi32(x)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn loadu_i(p: *const u8) -> __m512i {
            _mm512_loadu_si512(p.cast())
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn storeu_i(p: *mut u8, a: __m512i) {
            _mm512_storeu_si512(p.cast(), a)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn add_i32(a: __m512i, b: __m512i) -> __m512i {
            _mm512_add_epi32(a, b)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn mullo_i32(a: __m512i, b: __m512i) -> __m512i {
            _mm512_mullo_epi32(a, b)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn and_i(a: __m512i, b: __m512i) -> __m512i {
            _mm512_and_si512(a, b)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn or_i(a: __m512i, b: __m512i) -> __m512i {
            _mm512_or_si512(a, b)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn xor_i(a: __m512i, b: __m512i) -> __m512i {
            _mm512_xor_si512(a, b)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn shl23(a: __m512i) -> __m512i {
            _mm512_slli_epi32::<23>(a)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn zero_f() -> __m512 {
            _mm512_setzero_ps()
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn set1_f(x: f32) -> __m512 {
            _mm512_set1_ps(x)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn loadu_f(p: *const f32) -> __m512 {
            _mm512_loadu_ps(p)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn storeu_f(p: *mut f32, a: __m512) {
            _mm512_storeu_ps(p, a)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn add_f(a: __m512, b: __m512) -> __m512 {
            _mm512_add_ps(a, b)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn sub_f(a: __m512, b: __m512) -> __m512 {
            _mm512_sub_ps(a, b)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn mul_f(a: __m512, b: __m512) -> __m512 {
            _mm512_mul_ps(a, b)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn div_f(a: __m512, b: __m512) -> __m512 {
            _mm512_div_ps(a, b)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn fmadd_f(a: __m512, b: __m512, c: __m512) -> __m512 {
            _mm512_fmadd_ps(a, b, c)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn max_f(a: __m512, b: __m512) -> __m512 {
            _mm512_max_ps(a, b)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn min_f(a: __m512, b: __m512) -> __m512 {
            _mm512_min_ps(a, b)
        }
        /// `_mm512_cmp_ps_mask` (false for NaN), then `_mm512_mask_blend_ps(mask, y, x)` (`x`
        /// where the mask bit is set).
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn pick_gt_f(a: __m512, b: __m512, x: __m512, y: __m512) -> __m512 {
            _mm512_mask_blend_ps(_mm512_cmp_ps_mask::<_CMP_GT_OQ>(a, b), y, x)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn cvt_i32_f(a: __m512i) -> __m512 {
            _mm512_cvtepi32_ps(a)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn cvt_f_i32(a: __m512) -> __m512i {
            _mm512_cvtps_epi32(a)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn cvtt_f_i32(a: __m512) -> __m512i {
            _mm512_cvttps_epi32(a)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn f_as_i(a: __m512) -> __m512i {
            _mm512_castps_si512(a)
        }
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn i_as_f(a: __m512i) -> __m512 {
            _mm512_castsi512_ps(a)
        }
    }

    impl Dot for Avx512 {
        /// `_mm512_dpbusd_epi32(src, a: unsigned, b: signed)` (AVX512-VNNI).
        #[inline]
        #[target_feature(enable = "avx512vnni")]
        unsafe fn dpbusd(acc: __m512i, a: __m512i, b: __m512i) -> __m512i {
            _mm512_dpbusd_epi32(acc, a, b)
        }
    }

    impl Zmm for Avx512 {
        /// `_mm512_maskz_loadu_ps`: masked-off lanes are zero and their memory is not accessed.
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn load_first(p: *const f32, n: usize) -> __m512 {
            _mm512_maskz_loadu_ps(((1u32 << n) - 1) as __mmask16, p)
        }
        /// `_mm512_mask_storeu_ps`: the memory of masked-off lanes is not accessed.
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn store_first(p: *mut f32, a: __m512, n: usize) {
            _mm512_mask_storeu_ps(p, ((1u32 << n) - 1) as __mmask16, a)
        }
        /// `_mm512_cvtepi32_epi8` (`vpmovdb`, truncation), stored with `_mm_storeu_si128`.
        #[inline]
        #[target_feature(enable = "avx512f")]
        unsafe fn store_low_bytes(p: *mut u8, a: __m512i) {
            _mm_storeu_si128(p.cast(), _mm512_cvtepi32_epi8(a))
        }
    }
}

/// The 512-bit lane model, for tests on any machine.
#[cfg(test)]
#[derive(Clone, Copy)]
pub(crate) struct Emu16;

/// `Dot::dpbusd` for one lane.
#[cfg(test)]
fn dpbusd_lane(acc: i32, a: i32, b: i32) -> i32 {
    let (a, b) = (a.to_le_bytes(), b.to_le_bytes());
    (0..4).fold(acc, |s, t| {
        s.wrapping_add(i32::from(a[t]) * i32::from(b[t] as i8))
    })
}

#[cfg(test)]
impl Dot for super::x86::Emu {
    unsafe fn dpbusd(
        acc: super::x86::E256,
        a: super::x86::E256,
        b: super::x86::E256,
    ) -> super::x86::E256 {
        let lanes = |v: super::x86::E256| -> [i32; 8] {
            std::array::from_fn(|l| i32::from_le_bytes(v.0[4 * l..4 * l + 4].try_into().unwrap()))
        };
        let (acc, a, b) = (lanes(acc), lanes(a), lanes(b));
        let r: [i32; 8] = std::array::from_fn(|l| dpbusd_lane(acc[l], a[l], b[l]));
        <super::x86::Emu as Simd>::loadu_i(r.as_ptr().cast())
    }
}

#[cfg(test)]
impl Wide for Emu16 {
    const W: usize = 16;
    type I = [i32; 16];
    type F = [f32; 16];

    unsafe fn set1_i32(x: i32) -> [i32; 16] {
        [x; 16]
    }
    unsafe fn loadu_i(p: *const u8) -> [i32; 16] {
        std::ptr::read_unaligned(p.cast())
    }
    unsafe fn storeu_i(p: *mut u8, a: [i32; 16]) {
        std::ptr::write_unaligned(p.cast(), a)
    }
    unsafe fn add_i32(a: [i32; 16], b: [i32; 16]) -> [i32; 16] {
        std::array::from_fn(|l| a[l].wrapping_add(b[l]))
    }
    unsafe fn mullo_i32(a: [i32; 16], b: [i32; 16]) -> [i32; 16] {
        std::array::from_fn(|l| a[l].wrapping_mul(b[l]))
    }
    unsafe fn and_i(a: [i32; 16], b: [i32; 16]) -> [i32; 16] {
        std::array::from_fn(|l| a[l] & b[l])
    }
    unsafe fn or_i(a: [i32; 16], b: [i32; 16]) -> [i32; 16] {
        std::array::from_fn(|l| a[l] | b[l])
    }
    unsafe fn xor_i(a: [i32; 16], b: [i32; 16]) -> [i32; 16] {
        std::array::from_fn(|l| a[l] ^ b[l])
    }
    unsafe fn shl23(a: [i32; 16]) -> [i32; 16] {
        std::array::from_fn(|l| ((a[l] as u32) << 23) as i32)
    }
    unsafe fn zero_f() -> [f32; 16] {
        [0.0; 16]
    }
    unsafe fn set1_f(x: f32) -> [f32; 16] {
        [x; 16]
    }
    unsafe fn loadu_f(p: *const f32) -> [f32; 16] {
        std::ptr::read_unaligned(p.cast())
    }
    unsafe fn storeu_f(p: *mut f32, a: [f32; 16]) {
        std::ptr::write_unaligned(p.cast(), a)
    }
    unsafe fn add_f(a: [f32; 16], b: [f32; 16]) -> [f32; 16] {
        std::array::from_fn(|l| a[l] + b[l])
    }
    unsafe fn sub_f(a: [f32; 16], b: [f32; 16]) -> [f32; 16] {
        std::array::from_fn(|l| a[l] - b[l])
    }
    unsafe fn mul_f(a: [f32; 16], b: [f32; 16]) -> [f32; 16] {
        std::array::from_fn(|l| a[l] * b[l])
    }
    unsafe fn div_f(a: [f32; 16], b: [f32; 16]) -> [f32; 16] {
        std::array::from_fn(|l| a[l] / b[l])
    }
    unsafe fn fmadd_f(a: [f32; 16], b: [f32; 16], c: [f32; 16]) -> [f32; 16] {
        std::array::from_fn(|l| crate::ops::simd::exact_fma(a[l], b[l], c[l]))
    }
    unsafe fn max_f(a: [f32; 16], b: [f32; 16]) -> [f32; 16] {
        std::array::from_fn(|l| if a[l] > b[l] { a[l] } else { b[l] })
    }
    unsafe fn min_f(a: [f32; 16], b: [f32; 16]) -> [f32; 16] {
        std::array::from_fn(|l| if a[l] < b[l] { a[l] } else { b[l] })
    }
    unsafe fn pick_gt_f(a: [f32; 16], b: [f32; 16], x: [f32; 16], y: [f32; 16]) -> [f32; 16] {
        std::array::from_fn(|l| if a[l] > b[l] { x[l] } else { y[l] })
    }
    unsafe fn cvt_i32_f(a: [i32; 16]) -> [f32; 16] {
        std::array::from_fn(|l| a[l] as f32)
    }
    unsafe fn cvt_f_i32(a: [f32; 16]) -> [i32; 16] {
        std::array::from_fn(|l| super::x86::x86_cvt(a[l].round_ties_even()))
    }
    unsafe fn cvtt_f_i32(a: [f32; 16]) -> [i32; 16] {
        std::array::from_fn(|l| super::x86::x86_cvt(a[l].trunc()))
    }
    unsafe fn f_as_i(a: [f32; 16]) -> [i32; 16] {
        std::array::from_fn(|l| a[l].to_bits() as i32)
    }
    unsafe fn i_as_f(a: [i32; 16]) -> [f32; 16] {
        std::array::from_fn(|l| f32::from_bits(a[l] as u32))
    }
}

#[cfg(test)]
impl Dot for Emu16 {
    unsafe fn dpbusd(acc: [i32; 16], a: [i32; 16], b: [i32; 16]) -> [i32; 16] {
        std::array::from_fn(|l| dpbusd_lane(acc[l], a[l], b[l]))
    }
}

#[cfg(test)]
impl Zmm for Emu16 {
    unsafe fn load_first(p: *const f32, n: usize) -> [f32; 16] {
        std::array::from_fn(|l| if l < n { *p.add(l) } else { 0.0 })
    }
    unsafe fn store_first(p: *mut f32, a: [f32; 16], n: usize) {
        for (l, &v) in a.iter().enumerate().take(n) {
            *p.add(l) = v;
        }
    }
    unsafe fn store_low_bytes(p: *mut u8, a: [i32; 16]) {
        for (l, &v) in a.iter().enumerate() {
            *p.add(l) = v as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The model of `vpdpbusd` on cases worked out by hand: which operand is unsigned, the largest
    /// groups in both directions, no saturation at either end of i32.
    #[test]
    fn dot_model_by_hand() {
        let b = |v: [i16; 4]| i32::from_le_bytes(v.map(|x| x as u8));
        assert_eq!(dpbusd_lane(5, b([255, 0, 0, 0]), b([-1, 9, 9, 9])), 5 - 255);
        assert_eq!(dpbusd_lane(0, b([128; 4]), b([-128; 4])), -65_536);
        assert_eq!(dpbusd_lane(0, b([255; 4]), b([-128; 4])), -130_560);
        assert_eq!(dpbusd_lane(0, b([255; 4]), b([127; 4])), 129_540);
        assert_eq!(dpbusd_lane(0, b([1, 2, 3, 4]), b([10, -20, 30, -40])), -100);
        assert_eq!(
            dpbusd_lane(i32::MAX, b([1, 0, 0, 0]), b([1, 0, 0, 0])),
            i32::MIN
        );
        assert_eq!(
            dpbusd_lane(i32::MIN, b([1, 0, 0, 0]), b([-1, 0, 0, 0])),
            i32::MAX
        );
    }

    /// Every hardware method against its model on random bytes, the extremes of each lane width
    /// and the float edge values. Bits are compared, except that two NaNs count as equal where an
    /// arithmetic operation returns them.
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn hardware_methods_match_the_lane_models() {
        let f = crate::ops::simd::features();
        println!(
            "512-bit methods {0}, 256-bit vpdpbusd: VEX form {1}, EVEX form {0}",
            if f.avx512_vnni { "compared" } else { "SKIPPED" },
            if f.avx_vnni { "compared" } else { "SKIPPED" }
        );
        const EDGE: [f32; 18] = [
            0.0,
            -0.0,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
            1e-45,
            -1e-45,
            1.1754942e-38,
            2_147_483_648.0,
            -2_147_483_648.0,
            2_147_483_520.0,
            -2_147_483_904.0,
            0.5,
            1.5,
            -2.5,
            8_388_609.5,
            3e38,
            -3e38,
        ];
        let mut s = 0x1234_5678_9abc_def1u64;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 16) as u32
        };
        for _ in 0..20_000 {
            let mut ints = || -> [i32; 16] {
                std::array::from_fn(|_| {
                    let r = next();
                    let mut b = next().to_le_bytes();
                    for (t, x) in b.iter_mut().enumerate() {
                        match (r >> (3 * t)) & 7 {
                            0 => *x = 0x80,
                            1 => *x = 0x7f,
                            2 => *x = 0xff,
                            3 => *x = 0,
                            _ => {}
                        }
                    }
                    i32::from_le_bytes(b)
                })
            };
            let (a, b, c) = (ints(), ints(), ints());
            let mut floats = || -> [f32; 16] {
                std::array::from_fn(|_| match next() % 4 {
                    0 => EDGE[next() as usize % EDGE.len()],
                    1 => f32::from_bits(next()),
                    _ => (next() % 2_000_001) as f32 * 1e-3 - 1000.0,
                })
            };
            let (x, y, z, w) = (floats(), floats(), floats(), floats());
            if f.avx_vnni {
                // SAFETY: AVX2 and AVX-VNNI were detected; the arrays hold 64 bytes.
                unsafe {
                    let mut hw = [0i32; 8];
                    dot256(&a, &b, &c, &mut hw);
                    let want: [i32; 8] = std::array::from_fn(|l| dpbusd_lane(a[l], b[l], c[l]));
                    assert_eq!(hw, want);
                }
            }
            if f.avx512_vnni {
                // SAFETY: the AVX-512 set was detected; loads and stores use local arrays.
                unsafe {
                    compare512(a, b, c, x, y, z, w);
                    let mut hw = [0i32; 8];
                    dot256_evex(&a, &b, &c, &mut hw);
                    let want: [i32; 8] = std::array::from_fn(|l| dpbusd_lane(a[l], b[l], c[l]));
                    assert_eq!(hw, want, "EVEX form");
                }
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,avxvnni")]
    unsafe fn dot256(acc: &[i32; 16], a: &[i32; 16], b: &[i32; 16], out: &mut [i32; 8]) {
        use crate::ops::x86::Avx2;
        let ld = |v: &[i32; 16]| <Avx2 as Wide>::loadu_i(v.as_ptr().cast());
        let r = <Avx2 as Dot>::dpbusd(ld(acc), ld(a), ld(b));
        <Avx2 as Wide>::storeu_i(out.as_mut_ptr().cast(), r);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,avx512vl,avx512vnni")]
    unsafe fn dot256_evex(acc: &[i32; 16], a: &[i32; 16], b: &[i32; 16], out: &mut [i32; 8]) {
        let ld = |v: &[i32; 16]| <Avx2Evex as Wide>::loadu_i(v.as_ptr().cast());
        let r = <Avx2Evex as Dot>::dpbusd(ld(acc), ld(a), ld(b));
        <Avx2Evex as Wide>::storeu_i(out.as_mut_ptr().cast(), r);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx512f,avx512vnni")]
    unsafe fn compare512(
        a: [i32; 16],
        b: [i32; 16],
        c: [i32; 16],
        x: [f32; 16],
        y: [f32; 16],
        z: [f32; 16],
        w: [f32; 16],
    ) {
        type H = Avx512;
        type E = Emu16;
        let bits = |v: [f32; 16]| v.map(f32::to_bits);
        let canon = |v: [f32; 16]| v.map(|x| if x.is_nan() { u32::MAX } else { x.to_bits() });
        let oi = |v| {
            let mut o = [0i32; 16];
            H::storeu_i(o.as_mut_ptr().cast(), v);
            o
        };
        let of = |v| {
            let mut o = [0f32; 16];
            H::storeu_f(o.as_mut_ptr(), v);
            o
        };
        let [ha, hb, hc] = [a, b, c].map(|v| H::loadu_i(v.as_ptr().cast()));
        let [hx, hy, hz, hw] = [x, y, z, w].map(|v| H::loadu_f(v.as_ptr()));
        assert_eq!(oi(H::dpbusd(ha, hb, hc)), E::dpbusd(a, b, c), "dpbusd");
        macro_rules! ints {
            ($($m:ident)*) => { $(assert_eq!(oi(H::$m(ha, hb)), E::$m(a, b), stringify!($m));)* };
        }
        ints!(add_i32 mullo_i32 and_i or_i xor_i);
        macro_rules! floats {
            ($c:ident: $($m:ident)*) => {
                $(assert_eq!($c(of(H::$m(hx, hy))), $c(E::$m(x, y)), "{} {x:?} {y:?}", stringify!($m));)*
            };
        }
        floats!(canon: add_f sub_f mul_f div_f);
        floats!(bits: max_f min_f);
        assert_eq!(
            canon(of(H::fmadd_f(hx, hy, hz))),
            canon(E::fmadd_f(x, y, z))
        );
        assert_eq!(
            bits(of(H::pick_gt_f(hx, hy, hz, hw))),
            bits(E::pick_gt_f(x, y, z, w))
        );
        assert_eq!(oi(H::shl23(ha)), E::shl23(a));
        assert_eq!(bits(of(H::cvt_i32_f(ha))), bits(E::cvt_i32_f(a)));
        assert_eq!(oi(H::cvt_f_i32(hx)), E::cvt_f_i32(x), "{x:?}");
        assert_eq!(oi(H::cvtt_f_i32(hx)), E::cvtt_f_i32(x), "{x:?}");
        assert_eq!(oi(H::f_as_i(hx)), E::f_as_i(x));
        assert_eq!(bits(of(H::i_as_f(ha))), bits(E::i_as_f(a)));
        assert_eq!(oi(H::set1_i32(a[0])), [a[0]; 16]);
        assert_eq!(bits(of(H::set1_f(x[0]))), bits([x[0]; 16]));
        assert_eq!(bits(of(H::zero_f())), [0; 16]);
        let n = b[0] as u32 as usize % 17;
        assert_eq!(
            bits(of(H::load_first(x.as_ptr(), n))),
            bits(E::load_first(x.as_ptr(), n))
        );
        let (mut p, mut q) = (y, y);
        H::store_first(p.as_mut_ptr(), hx, n);
        E::store_first(q.as_mut_ptr(), x, n);
        assert_eq!(bits(p), bits(q), "store_first {n}");
        let (mut p, mut q) = ([7u8; 16], [7u8; 16]);
        H::store_low_bytes(p.as_mut_ptr(), ha);
        E::store_low_bytes(q.as_mut_ptr(), a);
        assert_eq!(p, q);
    }
}
