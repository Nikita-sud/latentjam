// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The decoder's loops written once for two widths of register: four `f32` ([`V4`]), as every
//! processor has them, and on x86-64 eight ([`V8`]) where the processor has AVX2. Every lane is
//! the scalar operation (IEEE 754, rounded once, never fused: the compiler does not make one
//! operation of two, and the one place that asks for it, [`Lanes::add_product_of_one`], has a
//! product that needs no rounding), and every sum is taken in the same order at either width, so
//! the bits do not depend on it.
//!
//! [`widest!`] makes a function of a generic one that takes the widest the processor has. The
//! wide form is compiled for FMA, and for BMI and LZCNT, which the bit reader's shifts gain from;
//! they come with AVX2 in the processors there are, and are checked for all the same.
//!
//! Why the `unsafe` is sound. The intrinsics of a [`V8`] ask for a processor with AVX2: the type
//! is named only by `widest!`, in a function that is compiled for AVX2 and called after a check
//! for it. Those that take a pointer get it from a reference to exactly as many values as they
//! read or write, and ask for no alignment; all others take and return values.

use crate::v4::{D4, V4};

/// Four `f64` side by side.
pub(crate) trait Quad: Copy {
    fn add(self, o: Self) -> Self;
    fn store(self, to: &mut [f64; 4]);
}

/// Some `f32` side by side, one at the least.
pub(crate) trait Vector: Copy {
    /// How many.
    const WIDTH: usize;

    /// Those of `v` from `k` on.
    fn at(v: &[f32], k: usize) -> Self;
    fn put(self, to: &mut [f32], k: usize);
    fn splat(x: f32) -> Self;
    fn add(self, o: Self) -> Self;
    fn sub(self, o: Self) -> Self;
    fn mul(self, o: Self) -> Self;
}

/// `every!(V, n, body(arguments))`: `body::<V>(k, arguments)` for each whole `V` of `n` places,
/// k where it begins, and for what is left with four lanes and with one.
macro_rules! every {
    ($v:ident, $n:expr, $body:ident($($arg:expr),* $(,)?)) => {{
        let n: usize = $n;
        let mut k = 0;
        while k + $v::WIDTH <= n {
            $body::<$v>(k, $($arg),*);
            k += $v::WIDTH;
        }
        while k + 4 <= n {
            $body::<$crate::v4::V4>(k, $($arg),*);
            k += 4;
        }
        while k < n {
            $body::<f32>(k, $($arg),*);
            k += 1;
        }
    }};
}
pub(crate) use every;

/// Some fours of `f32` side by side.
pub(crate) trait Lanes: Vector {
    /// How many fours.
    const FOURS: usize;
    /// As many `f32` in memory.
    type Block: Copy;
    /// Four `f64` as this processor holds them best.
    type Quad: Quad;

    /// `v` in blocks, and what is left of it.
    fn blocks(v: &[f32]) -> (&[Self::Block], &[f32]);
    fn blocks_mut(v: &mut [f32]) -> (&mut [Self::Block], &mut [f32]);
    fn load(v: &Self::Block) -> Self;
    fn store(self, to: &mut Self::Block);
    /// Four number i is `at(i)`.
    fn gather<'a>(at: impl Fn(usize) -> &'a [f32; 4]) -> Self;
    /// Its fours, the first and the last (which are one where there is one).
    fn scatter(self, first: &mut [f32; 4], last: &mut [f32; 4]);
    fn neg(self) -> Self;
    /// The lanes in the opposite order.
    fn reversed(self) -> Self;
    /// Four values to multiply by, one at a time.
    type Four: Copy;
    fn four(v: &[f32; 4]) -> Self::Four;
    /// Every lane times value `I` of the four.
    fn mul_by<const I: i32>(self, by: Self::Four) -> Self;
    /// `self + o`, the same bits, where `one` holds ones. AMD's processors multiply in two of
    /// their units and add in two others, but the first two can multiply and add at once: there
    /// `o * 1 + self` is a sum that leaves the adders free, and as the product is exact it is
    /// rounded once, like the sum it is. For loops of more additions than multiplications. The
    /// ones must be hidden from the compiler (`black_box`), which knows this too and would take
    /// the plain addition.
    fn add_product_of_one(self, o: Self, one: Self) -> Self;
    /// a0 b0 a1 b1 ...: the first half and the second.
    fn zip(self, o: Self) -> (Self, Self);
    /// The even lanes of a, then of b; and the odd ones.
    fn unzip(self, o: Self) -> (Self, Self);
    /// Four by four, each square transposed: lane i of vector j becomes lane j of vector i.
    fn transposed(v: [Self; 4]) -> [Self; 4];

    /// Four `f32` as `f64`.
    fn widened(v: V4) -> Self::Quad;
    /// The four bytes of `v`, the lowest first, as signed numbers.
    fn put_bytes(v: u32, to: &mut [i32; 4]);
    /// `powers[|q|] * gain` with the sign of `q`, for each of `band`. `most`: no bit is set in a
    /// |q| that is not in it, and it is below 8192.
    fn scale_powers(band: &[i32], most: u32, powers: &[f32; 8192], gain: f32, out: &mut [f32]);
}

impl Quad for D4 {
    #[inline(always)]
    fn add(self, o: Self) -> Self {
        D4::add(self, o)
    }
    #[inline(always)]
    fn store(self, to: &mut [f64; 4]) {
        D4::store(self, to);
    }
}

impl Vector for f32 {
    const WIDTH: usize = 1;

    #[inline(always)]
    fn at(v: &[f32], k: usize) -> Self {
        v[k]
    }
    #[inline(always)]
    fn put(self, to: &mut [f32], k: usize) {
        to[k] = self;
    }
    #[inline(always)]
    fn splat(x: f32) -> Self {
        x
    }
    #[inline(always)]
    fn add(self, o: Self) -> Self {
        self + o
    }
    #[inline(always)]
    fn sub(self, o: Self) -> Self {
        self - o
    }
    #[inline(always)]
    fn mul(self, o: Self) -> Self {
        self * o
    }
}

impl Vector for V4 {
    const WIDTH: usize = 4;

    #[inline(always)]
    fn at(v: &[f32], k: usize) -> Self {
        V4::load(&v[k..k + 4].as_chunks().0[0])
    }
    #[inline(always)]
    fn put(self, to: &mut [f32], k: usize) {
        V4::store(self, &mut to[k..k + 4].as_chunks_mut().0[0]);
    }
    #[inline(always)]
    fn splat(x: f32) -> Self {
        V4::splat(x)
    }
    #[inline(always)]
    fn add(self, o: Self) -> Self {
        V4::add(self, o)
    }
    #[inline(always)]
    fn sub(self, o: Self) -> Self {
        V4::sub(self, o)
    }
    #[inline(always)]
    fn mul(self, o: Self) -> Self {
        V4::mul(self, o)
    }
}

impl Lanes for V4 {
    const FOURS: usize = 1;
    type Block = [f32; 4];
    type Quad = D4;

    #[inline(always)]
    fn blocks(v: &[f32]) -> (&[[f32; 4]], &[f32]) {
        v.as_chunks()
    }
    #[inline(always)]
    fn blocks_mut(v: &mut [f32]) -> (&mut [[f32; 4]], &mut [f32]) {
        v.as_chunks_mut()
    }
    #[inline(always)]
    fn load(v: &[f32; 4]) -> Self {
        V4::load(v)
    }
    #[inline(always)]
    fn store(self, to: &mut [f32; 4]) {
        V4::store(self, to);
    }
    #[inline(always)]
    fn gather<'a>(at: impl Fn(usize) -> &'a [f32; 4]) -> Self {
        V4::load(at(0))
    }
    #[inline(always)]
    fn scatter(self, first: &mut [f32; 4], _: &mut [f32; 4]) {
        V4::store(self, first);
    }
    #[inline(always)]
    fn neg(self) -> Self {
        V4::neg(self)
    }
    #[inline(always)]
    fn reversed(self) -> Self {
        V4::reversed(self)
    }
    type Four = V4;
    #[inline(always)]
    fn four(v: &[f32; 4]) -> V4 {
        V4::load(v)
    }
    #[inline(always)]
    fn mul_by<const I: i32>(self, by: V4) -> Self {
        V4::mul_lane::<I>(self, by)
    }
    #[inline(always)]
    fn add_product_of_one(self, o: Self, _: Self) -> Self {
        V4::add(self, o)
    }
    #[inline(always)]
    fn zip(self, o: Self) -> (Self, Self) {
        V4::zip(self, o)
    }
    #[inline(always)]
    fn unzip(self, o: Self) -> (Self, Self) {
        V4::unzip(self, o)
    }
    #[inline(always)]
    fn transposed(v: [Self; 4]) -> [Self; 4] {
        V4::transposed(v)
    }
    #[inline(always)]
    fn widened(v: V4) -> D4 {
        v.widened()
    }
    #[inline(always)]
    fn put_bytes(v: u32, to: &mut [i32; 4]) {
        *to = v.to_le_bytes().map(|b| i32::from(b as i8));
    }
    #[inline(always)]
    fn scale_powers(band: &[i32], _: u32, powers: &[f32; 8192], gain: f32, out: &mut [f32]) {
        for (o, &q) in out.iter_mut().zip(band) {
            *o = scaled_power(q, powers, gain);
        }
    }
}

/// See [`Lanes::scale_powers`].
#[inline(always)]
fn scaled_power(q: i32, powers: &[f32; 8192], gain: f32) -> f32 {
    let value = powers[q.unsigned_abs() as usize & 8191] * gain;
    // The sign of `q` onto the value (which is not negative): `-value` below 0.
    f32::from_bits(value.to_bits() ^ (q as u32 & 0x8000_0000))
}

/// `widest!(fn name(arguments) -> R = generic)`: `generic::<V8>` compiled for AVX2 where the
/// processor has it, else `generic::<V4>`. The generic function and all it calls with its width
/// must be `#[inline(always)]`, to be compiled as part of the one for AVX2.
macro_rules! widest {
    ($(#[$doc:meta])* $see:vis fn $name:ident($($arg:ident: $kind:ty),* $(,)?) $(-> $out:ty)? = $generic:ident) => {
        $(#[$doc])*
        $see fn $name($($arg: $kind),*) $(-> $out)? {
            #[cfg(target_arch = "x86_64")]
            if $crate::wide::has_v8() {
                #[target_feature(enable = "avx2,fma,bmi1,bmi2,lzcnt")]
                fn wide($($arg: $kind),*) $(-> $out)? {
                    $generic::<$crate::wide::V8>($($arg),*)
                }
                // SAFETY: the processor has what the function is compiled for, which is all it
                // asks for.
                #[allow(unsafe_code)]
                return unsafe { wide($($arg),*) };
            }
            $generic::<$crate::v4::V4>($($arg),*)
        }
    };
}
pub(crate) use widest;

#[cfg(test)]
thread_local! {
    static NARROW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// For the tests: what `f` gives with four lanes at a time, whatever the processor has.
#[cfg(test)]
pub(crate) fn narrow<T>(f: impl FnOnce() -> T) -> T {
    NARROW.set(true);
    let given = f();
    NARROW.set(false);
    given
}

#[cfg(target_arch = "x86_64")]
pub(crate) use x86::{has_v8, V8};

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::*;
    use std::sync::OnceLock;

    use super::{scaled_power, Lanes, Quad, Vector};
    use crate::v4::V4;

    /// Whether code compiled for [`V8`] may run.
    #[inline(always)]
    pub(crate) fn has_v8() -> bool {
        // Asked for so often that four looks, one for each, would show.
        static HAS: OnceLock<bool> = OnceLock::new();
        #[cfg(test)]
        if super::NARROW.get() {
            return false;
        }
        *HAS.get_or_init(|| {
            is_x86_feature_detected!("avx2")
                && is_x86_feature_detected!("fma")
                && is_x86_feature_detected!("bmi1")
                && is_x86_feature_detected!("bmi2")
                && is_x86_feature_detected!("lzcnt")
        })
    }

    /// Eight `f32`; only for code compiled for AVX2.
    #[derive(Clone, Copy)]
    pub(crate) struct V8(__m256);

    /// Four `f64` in one register; only for code compiled for AVX2.
    #[derive(Clone, Copy)]
    pub(crate) struct Q4(__m256d);

    // SAFETY of every block: see the module.
    impl Quad for Q4 {
        #[inline(always)]
        fn add(self, o: Self) -> Self {
            Q4(unsafe { _mm256_add_pd(self.0, o.0) })
        }
        #[inline(always)]
        fn store(self, to: &mut [f64; 4]) {
            unsafe { _mm256_storeu_pd(to.as_mut_ptr(), self.0) }
        }
    }

    /// `power * gain`, negated where `q` is negative.
    #[inline(always)]
    fn signed(power: __m256, gain: __m256, q: __m256i) -> __m256 {
        // SAFETY: see the module.
        unsafe {
            let sign = _mm256_and_si256(q, _mm256_set1_epi32(i32::MIN));
            _mm256_xor_ps(_mm256_mul_ps(power, gain), _mm256_castsi256_ps(sign))
        }
    }

    /// The one of sixteen powers each |q| below 16 names.
    #[inline(always)]
    fn small_power(q: __m256i, (low, high): (__m256, __m256)) -> __m256 {
        // SAFETY: see the module.
        unsafe {
            // Of an index the permutation takes the lowest three bits; the fourth, moved to the
            // top, chooses between the registers.
            let index = _mm256_abs_epi32(q);
            _mm256_blendv_ps(
                _mm256_permutevar8x32_ps(low, index),
                _mm256_permutevar8x32_ps(high, index),
                _mm256_castsi256_ps(_mm256_slli_epi32::<28>(index)),
            )
        }
    }

    // SAFETY of every block: see the module.
    impl Vector for V8 {
        const WIDTH: usize = 8;

        #[inline(always)]
        fn at(v: &[f32], k: usize) -> Self {
            V8::load(&v[k..k + 8].as_chunks().0[0])
        }
        #[inline(always)]
        fn put(self, to: &mut [f32], k: usize) {
            V8::store(self, &mut to[k..k + 8].as_chunks_mut().0[0]);
        }
        #[inline(always)]
        fn splat(x: f32) -> Self {
            V8(unsafe { _mm256_set1_ps(x) })
        }
        #[inline(always)]
        fn add(self, o: Self) -> Self {
            V8(unsafe { _mm256_add_ps(self.0, o.0) })
        }
        #[inline(always)]
        fn sub(self, o: Self) -> Self {
            V8(unsafe { _mm256_sub_ps(self.0, o.0) })
        }
        #[inline(always)]
        fn mul(self, o: Self) -> Self {
            V8(unsafe { _mm256_mul_ps(self.0, o.0) })
        }
    }

    // SAFETY of every block: see the module.
    impl Lanes for V8 {
        const FOURS: usize = 2;
        type Block = [f32; 8];
        type Quad = Q4;

        #[inline(always)]
        fn blocks(v: &[f32]) -> (&[[f32; 8]], &[f32]) {
            v.as_chunks()
        }
        #[inline(always)]
        fn blocks_mut(v: &mut [f32]) -> (&mut [[f32; 8]], &mut [f32]) {
            v.as_chunks_mut()
        }
        #[inline(always)]
        fn load(v: &[f32; 8]) -> Self {
            V8(unsafe { _mm256_loadu_ps(v.as_ptr()) })
        }
        #[inline(always)]
        fn store(self, to: &mut [f32; 8]) {
            unsafe { _mm256_storeu_ps(to.as_mut_ptr(), self.0) }
        }
        #[inline(always)]
        fn gather<'a>(at: impl Fn(usize) -> &'a [f32; 4]) -> Self {
            let (low, high) = (at(0), at(1));
            V8(unsafe {
                _mm256_insertf128_ps::<1>(
                    _mm256_castps128_ps256(_mm_loadu_ps(low.as_ptr())),
                    _mm_loadu_ps(high.as_ptr()),
                )
            })
        }
        #[inline(always)]
        fn scatter(self, first: &mut [f32; 4], last: &mut [f32; 4]) {
            unsafe {
                _mm_storeu_ps(first.as_mut_ptr(), _mm256_castps256_ps128(self.0));
                _mm_storeu_ps(last.as_mut_ptr(), _mm256_extractf128_ps::<1>(self.0));
            }
        }
        #[inline(always)]
        fn neg(self) -> Self {
            V8(unsafe { _mm256_xor_ps(self.0, _mm256_set1_ps(-0.0)) })
        }
        #[inline(always)]
        fn reversed(self) -> Self {
            V8(unsafe {
                _mm256_permutevar8x32_ps(self.0, _mm256_setr_epi32(7, 6, 5, 4, 3, 2, 1, 0))
            })
        }
        type Four = [f32; 4];
        #[inline(always)]
        fn four(v: &[f32; 4]) -> [f32; 4] {
            *v
        }
        #[inline(always)]
        fn mul_by<const I: i32>(self, by: [f32; 4]) -> Self {
            self.mul(V8::splat(by[I as usize]))
        }
        #[inline(always)]
        fn add_product_of_one(self, o: Self, one: Self) -> Self {
            V8(unsafe { _mm256_fmadd_ps(o.0, one.0, self.0) })
        }
        #[inline(always)]
        fn zip(self, o: Self) -> (Self, Self) {
            unsafe {
                let low = _mm256_unpacklo_ps(self.0, o.0);
                let high = _mm256_unpackhi_ps(self.0, o.0);
                (
                    V8(_mm256_permute2f128_ps::<0x20>(low, high)),
                    V8(_mm256_permute2f128_ps::<0x31>(low, high)),
                )
            }
        }
        #[inline(always)]
        fn unzip(self, o: Self) -> (Self, Self) {
            unsafe {
                let even = _mm256_shuffle_ps::<0b10_00_10_00>(self.0, o.0);
                let odd = _mm256_shuffle_ps::<0b11_01_11_01>(self.0, o.0);
                let even = _mm256_permute4x64_pd::<0b11_01_10_00>(_mm256_castps_pd(even));
                let odd = _mm256_permute4x64_pd::<0b11_01_10_00>(_mm256_castps_pd(odd));
                (V8(_mm256_castpd_ps(even)), V8(_mm256_castpd_ps(odd)))
            }
        }
        #[inline(always)]
        fn transposed([a, b, c, d]: [Self; 4]) -> [Self; 4] {
            unsafe {
                let (ac0, ac1) = (_mm256_unpacklo_ps(a.0, c.0), _mm256_unpackhi_ps(a.0, c.0));
                let (bd0, bd1) = (_mm256_unpacklo_ps(b.0, d.0), _mm256_unpackhi_ps(b.0, d.0));
                [
                    V8(_mm256_unpacklo_ps(ac0, bd0)),
                    V8(_mm256_unpackhi_ps(ac0, bd0)),
                    V8(_mm256_unpacklo_ps(ac1, bd1)),
                    V8(_mm256_unpackhi_ps(ac1, bd1)),
                ]
            }
        }
        #[inline(always)]
        fn widened(v: V4) -> Q4 {
            Q4(unsafe { _mm256_cvtps_pd(v.0) })
        }
        #[inline(always)]
        fn put_bytes(v: u32, to: &mut [i32; 4]) {
            unsafe {
                let four = _mm_cvtepi8_epi32(_mm_cvtsi32_si128(v as i32));
                _mm_storeu_si128(to.as_mut_ptr().cast(), four);
            }
        }
        #[inline(always)]
        fn scale_powers(band: &[i32], most: u32, powers: &[f32; 8192], gain: f32, out: &mut [f32]) {
            let (q8, q_rest) = band.as_chunks::<8>();
            let (o8, o_rest) = out.as_chunks_mut::<8>();
            unsafe {
                let gain8 = _mm256_set1_ps(gain);
                if most < 16 {
                    let sixteen = (
                        _mm256_loadu_ps(powers.as_ptr()),
                        _mm256_loadu_ps(powers[8..16].as_ptr()),
                    );
                    for (o, q) in o8.iter_mut().zip(q8) {
                        let q = _mm256_loadu_si256(q.as_ptr().cast());
                        let v = signed(small_power(q, sixteen), gain8, q);
                        _mm256_storeu_ps(o.as_mut_ptr(), v);
                    }
                    // A band's width is a multiple of four.
                    let (q4, o4) = (q_rest.as_chunks::<4>().0, o_rest.as_chunks_mut::<4>().0);
                    for (o, q) in o4.iter_mut().zip(q4) {
                        let q = _mm256_castsi128_si256(_mm_loadu_si128(q.as_ptr().cast()));
                        let v = signed(small_power(q, sixteen), gain8, q);
                        _mm_storeu_ps(o.as_mut_ptr(), _mm256_castps256_ps128(v));
                    }
                    let done = 4 * q4.len();
                    for (o, &q) in o_rest[done..].iter_mut().zip(&q_rest[done..]) {
                        *o = scaled_power(q, powers, gain);
                    }
                    return;
                }
                for (o, q) in o8.iter_mut().zip(q8) {
                    let q = _mm256_loadu_si256(q.as_ptr().cast());
                    let mut index = [0u32; 8];
                    _mm256_storeu_si256(index.as_mut_ptr().cast(), _mm256_abs_epi32(q));
                    let mut power = [0.0f32; 8];
                    for (p, i) in power.iter_mut().zip(index) {
                        *p = powers[i as usize & 8191];
                    }
                    let power = _mm256_loadu_ps(power.as_ptr());
                    _mm256_storeu_ps(o.as_mut_ptr(), signed(power, gain8, q));
                }
            }
            for (o, &q) in o_rest.iter_mut().zip(q_rest) {
                *o = scaled_power(q, powers, gain);
            }
        }
    }
}
