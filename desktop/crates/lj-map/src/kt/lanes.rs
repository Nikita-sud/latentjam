// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Four `f32` side by side: NEON on 64-bit Arm, SSE2 on x86-64 (both are part of the base
//! instruction set, so nothing is chosen at run time), an array elsewhere.
//!
//! Every operation is the IEEE one on each lane alone, with no fused multiply-add and no
//! approximate reciprocal, so a lane holds exactly what the same steps on one `f32` give.

/// The intrinsics used, each made a plain function.
macro_rules! intrinsics {
    ($($name:ident($($arg:ident: $of:ty),*) -> $out:ty = $body:expr;)*) => {
        $(
            #[inline(always)]
            pub(super) fn $name($($arg: $of),*) -> $out {
                // SAFETY: these intrinsics ask only for NEON (64-bit Arm) or SSE2 (x86-64), which
                // every processor of that kind has and every Rust target of that kind has
                // switched on. Those that load read exactly the four values of the array they
                // are given, and need no alignment.
                unsafe { $body }
            }
        )*
    };
}

#[cfg(target_arch = "aarch64")]
#[allow(unsafe_code)]
mod imp {
    use std::arch::aarch64::*;

    pub(super) type F = float32x4_t;
    pub(super) type M = uint32x4_t;

    #[inline(always)]
    pub(super) fn array(v: F) -> [f32; 4] {
        [lane0(v), lane1(v), lane2(v), lane3(v)]
    }

    intrinsics! {
        floats(v: &[f32; 4]) -> F = vld1q_f32(v.as_ptr());
        int_array(v: &[u32; 4]) -> M = vld1q_u32(v.as_ptr());
        lane0(v: F) -> f32 = vgetq_lane_f32::<0>(v);
        lane1(v: F) -> f32 = vgetq_lane_f32::<1>(v);
        lane2(v: F) -> f32 = vgetq_lane_f32::<2>(v);
        lane3(v: F) -> f32 = vgetq_lane_f32::<3>(v);
        splat(v: f32) -> F = vdupq_n_f32(v);
        add(a: F, b: F) -> F = vaddq_f32(a, b);
        sub(a: F, b: F) -> F = vsubq_f32(a, b);
        mul(a: F, b: F) -> F = vmulq_f32(a, b);
        div(a: F, b: F) -> F = vdivq_f32(a, b);
        less(a: F, b: F) -> M = vcltq_f32(a, b);
        keep(a: F, m: M) -> F = vreinterpretq_f32_u32(vandq_u32(vreinterpretq_u32_f32(a), m));
        ints(v: u32) -> M = vdupq_n_u32(v);
        above(a: M, b: M) -> M = vcgtq_u32(a, b);
        equal(a: M, b: M) -> M = vceqq_u32(a, b);
        and(a: M, b: M) -> M = vandq_u32(a, b);
        or(a: M, b: M) -> M = vorrq_u32(a, b);
        without(a: M, b: M) -> M = vbicq_u32(a, b);
        any(m: M) -> bool = vmaxvq_u32(m) != 0;
    }
}

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
mod imp {
    use std::arch::x86_64::*;

    pub(super) type F = __m128;
    pub(super) type M = __m128i;

    #[inline(always)]
    pub(super) fn array(v: F) -> [f32; 4] {
        [lane0(v), lane1(v), lane2(v), lane3(v)]
    }

    intrinsics! {
        floats(v: &[f32; 4]) -> F = _mm_loadu_ps(v.as_ptr());
        int_array(v: &[u32; 4]) -> M = _mm_loadu_si128(v.as_ptr().cast());
        lane0(v: F) -> f32 = _mm_cvtss_f32(v);
        lane1(v: F) -> f32 = _mm_cvtss_f32(_mm_shuffle_ps::<1>(v, v));
        lane2(v: F) -> f32 = _mm_cvtss_f32(_mm_shuffle_ps::<2>(v, v));
        lane3(v: F) -> f32 = _mm_cvtss_f32(_mm_shuffle_ps::<3>(v, v));
        splat(v: f32) -> F = _mm_set1_ps(v);
        add(a: F, b: F) -> F = _mm_add_ps(a, b);
        sub(a: F, b: F) -> F = _mm_sub_ps(a, b);
        mul(a: F, b: F) -> F = _mm_mul_ps(a, b);
        div(a: F, b: F) -> F = _mm_div_ps(a, b);
        less(a: F, b: F) -> M = _mm_castps_si128(_mm_cmplt_ps(a, b));
        keep(a: F, m: M) -> F = _mm_and_ps(a, _mm_castsi128_ps(m));
        ints(v: u32) -> M = _mm_set1_epi32(v as i32);
        above(a: M, b: M) -> M = _mm_cmpgt_epi32(a, b);
        equal(a: M, b: M) -> M = _mm_cmpeq_epi32(a, b);
        and(a: M, b: M) -> M = _mm_and_si128(a, b);
        or(a: M, b: M) -> M = _mm_or_si128(a, b);
        without(a: M, b: M) -> M = _mm_andnot_si128(b, a);
        any(m: M) -> bool = _mm_movemask_epi8(m) != 0;
    }
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
mod imp {
    use std::array::from_fn;

    pub(super) type F = [f32; 4];
    pub(super) type M = [u32; 4];

    #[inline(always)]
    pub(super) fn splat(v: f32) -> F {
        [v; 4]
    }
    #[inline(always)]
    pub(super) fn floats(v: &[f32; 4]) -> F {
        *v
    }
    #[inline(always)]
    pub(super) fn array(v: F) -> [f32; 4] {
        v
    }
    #[inline(always)]
    pub(super) fn add(a: F, b: F) -> F {
        from_fn(|l| a[l] + b[l])
    }
    #[inline(always)]
    pub(super) fn sub(a: F, b: F) -> F {
        from_fn(|l| a[l] - b[l])
    }
    #[inline(always)]
    pub(super) fn mul(a: F, b: F) -> F {
        from_fn(|l| a[l] * b[l])
    }
    #[inline(always)]
    pub(super) fn div(a: F, b: F) -> F {
        from_fn(|l| a[l] / b[l])
    }
    #[inline(always)]
    pub(super) fn less(a: F, b: F) -> M {
        from_fn(|l| u32::from(a[l] < b[l]).wrapping_neg())
    }
    #[inline(always)]
    pub(super) fn keep(a: F, m: M) -> F {
        from_fn(|l| f32::from_bits(a[l].to_bits() & m[l]))
    }
    #[inline(always)]
    pub(super) fn ints(v: u32) -> M {
        [v; 4]
    }
    #[inline(always)]
    pub(super) fn int_array(v: &[u32; 4]) -> M {
        *v
    }
    #[inline(always)]
    pub(super) fn above(a: M, b: M) -> M {
        from_fn(|l| u32::from(a[l] > b[l]).wrapping_neg())
    }
    #[inline(always)]
    pub(super) fn equal(a: M, b: M) -> M {
        from_fn(|l| u32::from(a[l] == b[l]).wrapping_neg())
    }
    #[inline(always)]
    pub(super) fn and(a: M, b: M) -> M {
        from_fn(|l| a[l] & b[l])
    }
    #[inline(always)]
    pub(super) fn or(a: M, b: M) -> M {
        from_fn(|l| a[l] | b[l])
    }
    #[inline(always)]
    pub(super) fn without(a: M, b: M) -> M {
        from_fn(|l| a[l] & !b[l])
    }
    #[inline(always)]
    pub(super) fn any(m: M) -> bool {
        m.iter().any(|&v| v != 0)
    }
}

/// Four floats.
#[derive(Clone, Copy)]
pub(crate) struct F4(imp::F);

/// Four row or cell numbers (below 2^31), or the answers of a comparison (all ones or zero).
#[derive(Clone, Copy)]
pub(crate) struct U4(imp::M);

impl F4 {
    #[inline(always)]
    pub(crate) fn splat(v: f32) -> F4 {
        F4(imp::splat(v))
    }
    #[inline(always)]
    pub(crate) fn new(v: [f32; 4]) -> F4 {
        F4(imp::floats(&v))
    }
    #[inline(always)]
    pub(crate) fn array(self) -> [f32; 4] {
        imp::array(self.0)
    }
    #[inline(always)]
    pub(crate) fn less(self, other: F4) -> U4 {
        U4(imp::less(self.0, other.0))
    }
    /// The lanes `mask` answers yes for, `+0.0` in the others.
    #[inline(always)]
    pub(crate) fn keep(self, mask: U4) -> F4 {
        F4(imp::keep(self.0, mask.0))
    }
}

macro_rules! op {
    ($op:ident, $name:ident) => {
        impl std::ops::$op for F4 {
            type Output = F4;
            #[inline(always)]
            fn $name(self, other: F4) -> F4 {
                F4(imp::$name(self.0, other.0))
            }
        }
    };
}
op!(Add, add);
op!(Sub, sub);
op!(Mul, mul);
op!(Div, div);

impl U4 {
    #[inline(always)]
    pub(crate) fn splat(v: u32) -> U4 {
        U4(imp::ints(v))
    }
    #[inline(always)]
    pub(crate) fn new(v: [u32; 4]) -> U4 {
        U4(imp::int_array(&v))
    }
    /// Lane by lane `self > other`.
    #[inline(always)]
    pub(crate) fn above(self, other: U4) -> U4 {
        U4(imp::above(self.0, other.0))
    }
    #[inline(always)]
    pub(crate) fn equal(self, other: U4) -> U4 {
        U4(imp::equal(self.0, other.0))
    }
    #[inline(always)]
    pub(crate) fn and(self, other: U4) -> U4 {
        U4(imp::and(self.0, other.0))
    }
    #[inline(always)]
    pub(crate) fn or(self, other: U4) -> U4 {
        U4(imp::or(self.0, other.0))
    }
    /// `self & !other`.
    #[inline(always)]
    pub(crate) fn without(self, other: U4) -> U4 {
        U4(imp::without(self.0, other.0))
    }
    #[inline(always)]
    pub(crate) fn any(self) -> bool {
        imp::any(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lane_is_the_scalar_operation() {
        let samples = [
            0.0f32,
            -0.0,
            1.0,
            -3.7,
            0.1,
            1e-30,
            1e-42,
            3e38,
            f32::INFINITY,
            f32::NAN,
        ];
        let same = |a: f32, b: f32| a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan());
        for a in samples {
            for b in samples {
                let (x, y) = ([a, b, 2.0, a], [b, a, 3.0, 1.0]);
                let (u, v) = (F4::new(x), F4::new(y));
                let less = F4::splat(1.0).keep(u.less(v)).array();
                for l in 0..4 {
                    assert!(same((u + v).array()[l], x[l] + y[l]));
                    assert!(same((u - v).array()[l], x[l] - y[l]));
                    assert!(same((u * v).array()[l], x[l] * y[l]));
                    assert!(same((u / v).array()[l], x[l] / y[l]));
                    assert_eq!(less[l], if x[l] < y[l] { 1.0 } else { 0.0 });
                }
            }
        }
    }

    #[test]
    fn masks_answer_lane_by_lane() {
        let read = |m: U4| F4::splat(1.0).keep(m).array();
        let (a, b) = (U4::new([1, 5, 9, 9]), U4::splat(5));
        assert_eq!(read(a.above(b)), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(read(a.equal(b)), [0.0, 1.0, 0.0, 0.0]);
        assert_eq!(read(a.above(b).or(a.equal(b))), [0.0, 1.0, 1.0, 1.0]);
        assert_eq!(read(a.above(b).without(a.above(b))), [0.0; 4]);
        assert!(a.equal(b).any());
        assert!(!a.equal(b).and(a.above(b)).any());
    }
}
