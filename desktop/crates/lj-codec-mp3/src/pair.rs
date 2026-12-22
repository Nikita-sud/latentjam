// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `f64` side by side in one vector register: two everywhere ([`Pair`]), four on x86-64
//! processors with AVX2 ([`Quad`]). Written out because the compiler cannot be left to it: it
//! takes arrays of two apart into scalars, and in a program linked at `opt-level = "s"` with
//! link-time optimisation, as the app is, it makes no vector code of plain loops at all,
//! whatever level this crate is compiled at. Each lane is the scalar operation (IEEE 754,
//! rounded once), so the bits are those of plain code.
//!
//! Why the `unsafe` is sound. The intrinsics of a pair ask for a processor with NEON or SSE2,
//! which every aarch64 and x86-64 target of Rust requires; elsewhere a pair is a plain array.
//! Those of a [`Quad`] ask for AVX2: the type is named only in functions that are compiled for
//! AVX2 and called after a check for it. Loads and stores take their pointer from a slice just
//! cut to exactly the values they touch, and ask for no alignment; everything else takes and
//! returns values.

/// Some `f64` in one register.
pub(crate) trait Lanes: Copy {
    /// How many.
    const N: usize;
    fn splat(v: f64) -> Self;
    /// The first `N` values of `v`.
    fn read(v: &[f64]) -> Self;
    /// Into the first `N` places of `v`.
    fn write(self, v: &mut [f64]);
    /// Rounded to `f32` as `as` does, into the first `N` places of `v`.
    fn write_f32(self, v: &mut [f32]);
    fn add(self, b: Self) -> Self;
    fn sub(self, b: Self) -> Self;
    fn mul(self, b: Self) -> Self;
    /// The lanes in the opposite order.
    fn reversed(self) -> Self;
}

#[cfg(target_arch = "aarch64")]
mod imp {
    use super::Lanes;
    use std::arch::aarch64::*;

    pub(crate) type Pair = float64x2_t;

    // SAFETY of every block: see the module.
    impl Lanes for Pair {
        const N: usize = 2;
        #[inline(always)]
        fn splat(v: f64) -> Self {
            unsafe { vdupq_n_f64(v) }
        }
        #[inline(always)]
        fn read(v: &[f64]) -> Self {
            let v = &v[..2];
            unsafe { vld1q_f64(v.as_ptr()) }
        }
        #[inline(always)]
        fn write(self, v: &mut [f64]) {
            let v = &mut v[..2];
            unsafe { vst1q_f64(v.as_mut_ptr(), self) }
        }
        #[inline(always)]
        fn write_f32(self, v: &mut [f32]) {
            let v = &mut v[..2];
            unsafe { vst1_f32(v.as_mut_ptr(), vcvt_f32_f64(self)) }
        }
        #[inline(always)]
        fn add(self, b: Self) -> Self {
            unsafe { vaddq_f64(self, b) }
        }
        #[inline(always)]
        fn sub(self, b: Self) -> Self {
            unsafe { vsubq_f64(self, b) }
        }
        #[inline(always)]
        fn mul(self, b: Self) -> Self {
            unsafe { vmulq_f64(self, b) }
        }
        #[inline(always)]
        fn reversed(self) -> Self {
            unsafe { vextq_f64::<1>(self, self) }
        }
    }

    /// The first lanes of `a` and `b`, and their second lanes.
    #[inline(always)]
    pub(crate) fn zip(a: Pair, b: Pair) -> [Pair; 2] {
        // SAFETY: see the module.
        unsafe { [vzip1q_f64(a, b), vzip2q_f64(a, b)] }
    }

    /// `out` = l[0], r[0], l[1], r[1], ...
    #[inline(always)]
    pub(crate) fn interleave(l: &[f32; 4], r: &[f32; 4], out: &mut [f32; 8]) {
        // SAFETY: see the module.
        unsafe {
            vst2q_f32(
                out.as_mut_ptr(),
                float32x4x2_t(vld1q_f32(l.as_ptr()), vld1q_f32(r.as_ptr())),
            )
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod imp {
    use super::Lanes;
    use std::arch::x86_64::*;

    pub(crate) type Pair = __m128d;

    // SAFETY of every block: see the module.
    impl Lanes for Pair {
        const N: usize = 2;
        #[inline(always)]
        fn splat(v: f64) -> Self {
            unsafe { _mm_set1_pd(v) }
        }
        #[inline(always)]
        fn read(v: &[f64]) -> Self {
            let v = &v[..2];
            unsafe { _mm_loadu_pd(v.as_ptr()) }
        }
        #[inline(always)]
        fn write(self, v: &mut [f64]) {
            let v = &mut v[..2];
            unsafe { _mm_storeu_pd(v.as_mut_ptr(), self) }
        }
        #[inline(always)]
        fn write_f32(self, v: &mut [f32]) {
            let v = &mut v[..2];
            // The low half of the register: two `f32`.
            unsafe { _mm_storel_epi64(v.as_mut_ptr().cast(), _mm_castps_si128(_mm_cvtpd_ps(self))) }
        }
        #[inline(always)]
        fn add(self, b: Self) -> Self {
            unsafe { _mm_add_pd(self, b) }
        }
        #[inline(always)]
        fn sub(self, b: Self) -> Self {
            unsafe { _mm_sub_pd(self, b) }
        }
        #[inline(always)]
        fn mul(self, b: Self) -> Self {
            unsafe { _mm_mul_pd(self, b) }
        }
        #[inline(always)]
        fn reversed(self) -> Self {
            unsafe { _mm_shuffle_pd::<1>(self, self) }
        }
    }

    /// Four `f64`; only for code compiled for AVX2.
    pub(crate) type Quad = __m256d;

    // SAFETY of every block: see the module.
    impl Lanes for Quad {
        const N: usize = 4;
        #[inline(always)]
        fn splat(v: f64) -> Self {
            unsafe { _mm256_set1_pd(v) }
        }
        #[inline(always)]
        fn read(v: &[f64]) -> Self {
            let v = &v[..4];
            unsafe { _mm256_loadu_pd(v.as_ptr()) }
        }
        #[inline(always)]
        fn write(self, v: &mut [f64]) {
            let v = &mut v[..4];
            unsafe { _mm256_storeu_pd(v.as_mut_ptr(), self) }
        }
        #[inline(always)]
        fn write_f32(self, v: &mut [f32]) {
            let v = &mut v[..4];
            unsafe { _mm_storeu_ps(v.as_mut_ptr(), _mm256_cvtpd_ps(self)) }
        }
        #[inline(always)]
        fn add(self, b: Self) -> Self {
            unsafe { _mm256_add_pd(self, b) }
        }
        #[inline(always)]
        fn sub(self, b: Self) -> Self {
            unsafe { _mm256_sub_pd(self, b) }
        }
        #[inline(always)]
        fn mul(self, b: Self) -> Self {
            unsafe { _mm256_mul_pd(self, b) }
        }
        #[inline(always)]
        fn reversed(self) -> Self {
            unsafe { _mm256_permute4x64_pd::<0b00_01_10_11>(self) }
        }
    }

    /// The first lanes of `a` and `b`, and their second lanes.
    #[inline(always)]
    pub(crate) fn zip(a: Pair, b: Pair) -> [Pair; 2] {
        // SAFETY: see the module.
        unsafe { [_mm_unpacklo_pd(a, b), _mm_unpackhi_pd(a, b)] }
    }

    /// `out` = l[0], r[0], l[1], r[1], ...
    #[inline(always)]
    pub(crate) fn interleave(l: &[f32; 4], r: &[f32; 4], out: &mut [f32; 8]) {
        let (low, high) = out.split_at_mut(4);
        // SAFETY: see the module.
        unsafe {
            let (l, r) = (_mm_loadu_ps(l.as_ptr()), _mm_loadu_ps(r.as_ptr()));
            _mm_storeu_ps(low.as_mut_ptr(), _mm_unpacklo_ps(l, r));
            _mm_storeu_ps(high.as_mut_ptr(), _mm_unpackhi_ps(l, r));
        }
    }
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
mod imp {
    use super::Lanes;

    pub(crate) type Pair = [f64; 2];

    impl Lanes for Pair {
        const N: usize = 2;
        #[inline(always)]
        fn splat(v: f64) -> Self {
            [v, v]
        }
        #[inline(always)]
        fn read(v: &[f64]) -> Self {
            [v[0], v[1]]
        }
        #[inline(always)]
        fn write(self, v: &mut [f64]) {
            v[..2].copy_from_slice(&self);
        }
        #[inline(always)]
        fn write_f32(self, v: &mut [f32]) {
            v[..2].copy_from_slice(&self.map(|v| v as f32));
        }
        #[inline(always)]
        fn add(self, b: Self) -> Self {
            [self[0] + b[0], self[1] + b[1]]
        }
        #[inline(always)]
        fn sub(self, b: Self) -> Self {
            [self[0] - b[0], self[1] - b[1]]
        }
        #[inline(always)]
        fn mul(self, b: Self) -> Self {
            [self[0] * b[0], self[1] * b[1]]
        }
        #[inline(always)]
        fn reversed(self) -> Self {
            [self[1], self[0]]
        }
    }

    /// The first lanes of `a` and `b`, and their second lanes.
    #[inline(always)]
    pub(crate) fn zip(a: Pair, b: Pair) -> [Pair; 2] {
        [[a[0], b[0]], [a[1], b[1]]]
    }

    /// `out` = l[0], r[0], l[1], r[1], ...
    #[inline(always)]
    pub(crate) fn interleave(l: &[f32; 4], r: &[f32; 4], out: &mut [f32; 8]) {
        for (out, (&l, &r)) in out.as_chunks_mut().0.iter_mut().zip(l.iter().zip(r)) {
            *out = [l, r];
        }
    }
}

pub(crate) use imp::*;

#[cfg(test)]
mod tests {
    use super::*;

    const V: [f64; 9] = [
        1.5,
        -0.0,
        f64::MIN_POSITIVE / 8.0,
        1e300,
        0.1,
        -7.25,
        3e-39,
        1e39,
        9.0,
    ];

    fn each_lane_is_the_scalar<L: Lanes>() {
        let n = L::N;
        let (a, b) = (L::read(&V), L::read(&V[4..]));
        let same = |got: L, want: &dyn Fn(usize) -> f64| {
            let mut v = [7.0; 5];
            got.write(&mut v);
            for (i, v) in v.iter().enumerate() {
                let want = if i < n { want(i) } else { 7.0 };
                assert_eq!(v.to_bits(), want.to_bits(), "lane {i} of {n}");
            }
        };
        same(a, &|i| V[i]);
        same(L::splat(V[4]), &|_| V[4]);
        same(a.add(b), &|i| V[i] + V[4 + i]);
        same(a.sub(b), &|i| V[i] - V[4 + i]);
        same(a.mul(b), &|i| V[i] * V[4 + i]);
        same(a.reversed(), &|i| V[n - 1 - i]);
        for from in 0..5 {
            let mut v = [7f32; 5];
            L::read(&V[from..]).write_f32(&mut v);
            for i in 0..5 {
                let want = if i < n { V[from + i] as f32 } else { 7.0 };
                assert_eq!(v[i].to_bits(), want.to_bits(), "lane {i} of {n}");
            }
        }
    }

    #[test]
    fn lanes_are_scalars_side_by_side() {
        each_lane_is_the_scalar::<Pair>();
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            #[target_feature(enable = "avx2")]
            fn quads() {
                each_lane_is_the_scalar::<Quad>();
            }
            // SAFETY: the processor has AVX2.
            unsafe { quads() };
        }
        let mut out = [0.0; 4];
        let [first, second] = zip(Pair::read(&V), Pair::read(&V[2..]));
        first.write(&mut out);
        second.write(&mut out[2..]);
        assert_eq!(out, [V[0], V[2], V[1], V[3]]);
        let mut out = [0.0; 8];
        interleave(&[1.0, 2.0, 3.0, 4.0], &[5.0, 6.0, 7.0, 8.0], &mut out);
        assert_eq!(out, [1.0, 5.0, 2.0, 6.0, 3.0, 7.0, 4.0, 8.0]);
    }
}
