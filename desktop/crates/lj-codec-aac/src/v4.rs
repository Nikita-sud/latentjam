// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Four `f32` in one vector register, for the loops whose values have to change places (the
//! transform's), where the compiler takes arrays of four apart into scalars. Each lane is the
//! scalar operation (IEEE 754, rounded once, never fused), so the bits are those of plain code.
//!
//! Why the `unsafe` is sound: all these intrinsics ask for is a processor with NEON or SSE2,
//! which every aarch64 and x86-64 target of Rust requires. Those that take a pointer get it from
//! a reference to four `f32`, which is as many as they read or write; they ask for no alignment.
//! Elsewhere four are a plain array, and the tests hold the vectors against that.

#[cfg(target_arch = "aarch64")]
mod imp {
    use std::arch::aarch64::*;

    #[derive(Clone, Copy)]
    pub(crate) struct V4(float32x4_t);

    impl V4 {
        #[inline(always)]
        pub(crate) fn load(v: &[f32; 4]) -> Self {
            // SAFETY: see the module.
            V4(unsafe { vld1q_f32(v.as_ptr()) })
        }
        #[inline(always)]
        pub(crate) fn store(self, to: &mut [f32; 4]) {
            // SAFETY: see the module.
            unsafe { vst1q_f32(to.as_mut_ptr(), self.0) }
        }
        #[inline(always)]
        pub(crate) fn splat(x: f32) -> Self {
            // SAFETY: see the module.
            V4(unsafe { vdupq_n_f32(x) })
        }
        #[inline(always)]
        pub(crate) fn add(self, o: Self) -> Self {
            // SAFETY: see the module.
            V4(unsafe { vaddq_f32(self.0, o.0) })
        }
        #[inline(always)]
        pub(crate) fn sub(self, o: Self) -> Self {
            // SAFETY: see the module.
            V4(unsafe { vsubq_f32(self.0, o.0) })
        }
        #[inline(always)]
        pub(crate) fn mul(self, o: Self) -> Self {
            // SAFETY: see the module.
            V4(unsafe { vmulq_f32(self.0, o.0) })
        }
        /// Every lane times lane `I` of `by`.
        #[inline(always)]
        pub(crate) fn mul_lane<const I: i32>(self, by: Self) -> Self {
            // SAFETY: see the module.
            V4(unsafe { vmulq_laneq_f32::<I>(self.0, by.0) })
        }
        #[inline(always)]
        pub(crate) fn neg(self) -> Self {
            // SAFETY: see the module.
            V4(unsafe { vnegq_f32(self.0) })
        }
        /// Lanes 3, 2, 1, 0.
        #[inline(always)]
        pub(crate) fn reversed(self) -> Self {
            // SAFETY: see the module.
            unsafe {
                let v = vrev64q_f32(self.0);
                V4(vextq_f32::<2>(v, v))
            }
        }
        /// a0 b0 a1 b1 and a2 b2 a3 b3.
        #[inline(always)]
        pub(crate) fn zip(self, o: Self) -> (Self, Self) {
            // SAFETY: see the module.
            unsafe { (V4(vzip1q_f32(self.0, o.0)), V4(vzip2q_f32(self.0, o.0))) }
        }
        /// a0 a2 b0 b2 and a1 a3 b1 b3.
        #[inline(always)]
        pub(crate) fn unzip(self, o: Self) -> (Self, Self) {
            // SAFETY: see the module.
            unsafe { (V4(vuzp1q_f32(self.0, o.0)), V4(vuzp2q_f32(self.0, o.0))) }
        }
        /// The four as `f64`.
        #[inline(always)]
        pub(crate) fn widened(self) -> D4 {
            // SAFETY: see the module.
            unsafe {
                D4(
                    vcvt_f64_f32(vget_low_f32(self.0)),
                    vcvt_high_f64_f32(self.0),
                )
            }
        }
    }

    /// Four `f64`.
    #[derive(Clone, Copy)]
    pub(crate) struct D4(float64x2_t, float64x2_t);

    impl D4 {
        #[inline(always)]
        pub(crate) fn add(self, o: Self) -> Self {
            // SAFETY: see the module.
            unsafe { D4(vaddq_f64(self.0, o.0), vaddq_f64(self.1, o.1)) }
        }
        #[inline(always)]
        pub(crate) fn store(self, to: &mut [f64; 4]) {
            let (low, high) = to.split_at_mut(2);
            // SAFETY: two values each, see the module.
            unsafe {
                vst1q_f64(low.as_mut_ptr(), self.0);
                vst1q_f64(high.as_mut_ptr(), self.1);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod imp {
    use std::arch::x86_64::*;

    #[derive(Clone, Copy)]
    pub(crate) struct V4(pub(crate) __m128);

    impl V4 {
        #[inline(always)]
        pub(crate) fn load(v: &[f32; 4]) -> Self {
            // SAFETY: see the module.
            V4(unsafe { _mm_loadu_ps(v.as_ptr()) })
        }
        #[inline(always)]
        pub(crate) fn store(self, to: &mut [f32; 4]) {
            // SAFETY: see the module.
            unsafe { _mm_storeu_ps(to.as_mut_ptr(), self.0) }
        }
        #[inline(always)]
        pub(crate) fn splat(x: f32) -> Self {
            // SAFETY: see the module.
            V4(unsafe { _mm_set1_ps(x) })
        }
        #[inline(always)]
        pub(crate) fn add(self, o: Self) -> Self {
            // SAFETY: see the module.
            V4(unsafe { _mm_add_ps(self.0, o.0) })
        }
        #[inline(always)]
        pub(crate) fn sub(self, o: Self) -> Self {
            // SAFETY: see the module.
            V4(unsafe { _mm_sub_ps(self.0, o.0) })
        }
        #[inline(always)]
        pub(crate) fn mul(self, o: Self) -> Self {
            // SAFETY: see the module.
            V4(unsafe { _mm_mul_ps(self.0, o.0) })
        }
        /// Every lane times lane `I` of `by`.
        #[inline(always)]
        pub(crate) fn mul_lane<const I: i32>(self, by: Self) -> Self {
            // SAFETY: see the module.
            let by = unsafe {
                match I {
                    0 => _mm_shuffle_ps::<0b00_00_00_00>(by.0, by.0),
                    1 => _mm_shuffle_ps::<0b01_01_01_01>(by.0, by.0),
                    2 => _mm_shuffle_ps::<0b10_10_10_10>(by.0, by.0),
                    _ => _mm_shuffle_ps::<0b11_11_11_11>(by.0, by.0),
                }
            };
            self.mul(V4(by))
        }
        #[inline(always)]
        pub(crate) fn neg(self) -> Self {
            // SAFETY: see the module.
            V4(unsafe { _mm_xor_ps(self.0, _mm_set1_ps(-0.0)) })
        }
        /// Lanes 3, 2, 1, 0.
        #[inline(always)]
        pub(crate) fn reversed(self) -> Self {
            // SAFETY: see the module.
            V4(unsafe { _mm_shuffle_ps::<0b00_01_10_11>(self.0, self.0) })
        }
        /// a0 b0 a1 b1 and a2 b2 a3 b3.
        #[inline(always)]
        pub(crate) fn zip(self, o: Self) -> (Self, Self) {
            // SAFETY: see the module.
            unsafe {
                (
                    V4(_mm_unpacklo_ps(self.0, o.0)),
                    V4(_mm_unpackhi_ps(self.0, o.0)),
                )
            }
        }
        /// a0 a2 b0 b2 and a1 a3 b1 b3.
        #[inline(always)]
        pub(crate) fn unzip(self, o: Self) -> (Self, Self) {
            // SAFETY: see the module.
            unsafe {
                (
                    V4(_mm_shuffle_ps::<0b10_00_10_00>(self.0, o.0)),
                    V4(_mm_shuffle_ps::<0b11_01_11_01>(self.0, o.0)),
                )
            }
        }
        /// The four as `f64`.
        #[inline(always)]
        pub(crate) fn widened(self) -> D4 {
            // SAFETY: see the module.
            unsafe {
                D4(
                    _mm_cvtps_pd(self.0),
                    _mm_cvtps_pd(_mm_movehl_ps(self.0, self.0)),
                )
            }
        }
    }

    /// Four `f64`.
    #[derive(Clone, Copy)]
    pub(crate) struct D4(__m128d, __m128d);

    impl D4 {
        #[inline(always)]
        pub(crate) fn add(self, o: Self) -> Self {
            // SAFETY: see the module.
            unsafe { D4(_mm_add_pd(self.0, o.0), _mm_add_pd(self.1, o.1)) }
        }
        #[inline(always)]
        pub(crate) fn store(self, to: &mut [f64; 4]) {
            let (low, high) = to.split_at_mut(2);
            // SAFETY: two values each, see the module.
            unsafe {
                _mm_storeu_pd(low.as_mut_ptr(), self.0);
                _mm_storeu_pd(high.as_mut_ptr(), self.1);
            }
        }
    }
}

#[cfg(any(test, not(any(target_arch = "aarch64", target_arch = "x86_64"))))]
mod plain {
    #[derive(Clone, Copy)]
    pub(crate) struct V4([f32; 4]);

    impl V4 {
        #[inline(always)]
        pub(crate) fn load(v: &[f32; 4]) -> Self {
            V4(*v)
        }
        #[inline(always)]
        pub(crate) fn store(self, to: &mut [f32; 4]) {
            *to = self.0;
        }
        #[inline(always)]
        pub(crate) fn splat(x: f32) -> Self {
            V4([x; 4])
        }
        #[inline(always)]
        pub(crate) fn add(self, o: Self) -> Self {
            V4(std::array::from_fn(|i| self.0[i] + o.0[i]))
        }
        #[inline(always)]
        pub(crate) fn sub(self, o: Self) -> Self {
            V4(std::array::from_fn(|i| self.0[i] - o.0[i]))
        }
        #[inline(always)]
        pub(crate) fn mul(self, o: Self) -> Self {
            V4(std::array::from_fn(|i| self.0[i] * o.0[i]))
        }
        #[inline(always)]
        pub(crate) fn mul_lane<const I: i32>(self, by: Self) -> Self {
            V4(self.0.map(|x| x * by.0[I as usize]))
        }
        #[inline(always)]
        pub(crate) fn neg(self) -> Self {
            V4(self.0.map(|x| -x))
        }
        #[inline(always)]
        pub(crate) fn reversed(self) -> Self {
            let [a, b, c, d] = self.0;
            V4([d, c, b, a])
        }
        #[inline(always)]
        pub(crate) fn zip(self, o: Self) -> (Self, Self) {
            let (a, b) = (self.0, o.0);
            (V4([a[0], b[0], a[1], b[1]]), V4([a[2], b[2], a[3], b[3]]))
        }
        #[inline(always)]
        pub(crate) fn unzip(self, o: Self) -> (Self, Self) {
            let (a, b) = (self.0, o.0);
            (V4([a[0], a[2], b[0], b[2]]), V4([a[1], a[3], b[1], b[3]]))
        }
        #[inline(always)]
        pub(crate) fn widened(self) -> D4 {
            D4(self.0.map(f64::from))
        }
    }

    #[derive(Clone, Copy)]
    pub(crate) struct D4([f64; 4]);

    impl D4 {
        #[inline(always)]
        pub(crate) fn add(self, o: Self) -> Self {
            D4(std::array::from_fn(|i| self.0[i] + o.0[i]))
        }
        #[inline(always)]
        pub(crate) fn store(self, to: &mut [f64; 4]) {
            *to = self.0;
        }
    }
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
pub(crate) use imp::{D4, V4};
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
pub(crate) use plain::{D4, V4};

impl V4 {
    /// The transposed square: vector i holds lane i of each.
    #[inline(always)]
    pub(crate) fn transposed([a, b, c, d]: [Self; 4]) -> [Self; 4] {
        let ((ac0, ac1), (bd0, bd1)) = (a.zip(c), b.zip(d));
        let ((r0, r1), (r2, r3)) = (ac0.zip(bd0), ac1.zip(bd1));
        [r0, r1, r2, r3]
    }
}

#[test]
fn a_lane_is_the_scalar_operation() {
    let some = [
        0.0f32,
        -0.0,
        1.0,
        -1.5,
        1.0e-40,
        3.0e38,
        -2.0e-20,
        7.0e19,
        f32::INFINITY,
        0.1,
        -0.3,
    ];
    let get = |v: V4| {
        let mut o = [0.0; 4];
        v.store(&mut o);
        o.map(f32::to_bits)
    };
    let of = |v: plain::V4| {
        let mut o = [0.0; 4];
        v.store(&mut o);
        o.map(f32::to_bits)
    };
    for i in 0..11 * 11 {
        let a: [f32; 4] = std::array::from_fn(|j| some[(i + 3 * j) % 11]);
        let b: [f32; 4] = std::array::from_fn(|j| some[(i / 11 + 4 * j) % 11]);
        let (x, y) = (V4::load(&a), V4::load(&b));
        let (p, q) = (plain::V4::load(&a), plain::V4::load(&b));
        assert_eq!(get(x.neg()), of(p.neg()));
        assert_eq!(get(x.reversed()), of(p.reversed()));
        assert_eq!(get(V4::splat(a[1])), of(plain::V4::splat(a[1])));
        for (v, w) in [
            (x.zip(y), p.zip(q)),
            (x.unzip(y), p.unzip(q)),
            ((x.add(y), x.sub(y)), (p.add(q), p.sub(q))),
            (
                (x.mul(y), x.mul_lane::<2>(y)),
                (p.mul(q), p.mul_lane::<2>(q)),
            ),
        ] {
            for (v, w) in [(v.0, w.0), (v.1, w.1)] {
                for (v, w) in get(v).into_iter().zip(of(w)) {
                    // Of what is not a number only that is looked at.
                    assert!(v == w || f32::from_bits(v).is_nan() && f32::from_bits(w).is_nan());
                }
            }
        }
        let (mut wide, mut want) = ([0.0; 4], [0.0; 4]);
        x.widened().add(y.widened()).store(&mut wide);
        p.widened().add(q.widened()).store(&mut want);
        for (v, w) in wide.into_iter().zip(want) {
            assert!(v.to_bits() == w.to_bits() || v.is_nan() && w.is_nan());
        }
        let t = V4::transposed([x, y, y, x]).map(get);
        for (i, row) in t.iter().enumerate() {
            assert_eq!(*row, [a[i], b[i], b[i], a[i]].map(f32::to_bits));
        }
    }
}
