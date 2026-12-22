// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// `erf`, `logistic` and the softmax exponential follow ONNX Runtime's MLAS kernels (`erf.cpp`,
// `logistic.cpp`, `compute.cpp`): Copyright (c) Microsoft Corporation. All rights reserved.
// Licensed under the MIT License.
//
// `log` takes its range reduction (mantissa into [sqrt(1/2), sqrt(2)) with the exponent split
// off by bit masks) from Julien Pommier's `sse_mathfun.h` (`log_ps`), altered: the polynomial and
// the exponent recombination are replaced (see the `log` section). Its notice, kept as the zlib
// licence asks:
//
//   Copyright (C) 2007  Julien Pommier
//
//   This software is provided 'as-is', without any express or implied
//   warranty.  In no event will the authors be held liable for any damages
//   arising from the use of this software.
//
//   Permission is granted to anyone to use this software for any purpose,
//   including commercial applications, and to alter it and redistribute it
//   freely, subject to the following restrictions:
//
//   1. The origin of this software must not be misrepresented; you must not
//      claim that you wrote the original software. If you use this software
//      in a product, an acknowledgment in the product documentation would be
//      appreciated but is not required.
//   2. Altered source versions must be plainly marked as such, and must not be
//      misrepresented as being the original software.
//   3. This notice may not be removed or altered from any source distribution.
//
//   (this is the zlib license)

//! Transcendental functions with the exact operation order of ONNX Runtime 1.26 on 64-bit Arm.
//!
//! `erf`, `logistic` and the softmax exponential reproduce MLAS step by step; `log` is our own
//! rational approximation on Pommier's range reduction, matched to the runtime's results. Every
//! fused step is `f32::mul_add`, so the results are bit-identical on any machine.

#![allow(clippy::excessive_precision)] // constants are copied digit for digit from the references

#[inline(always)]
fn fma(a: f32, b: f32, c: f32) -> f32 {
    a.mul_add(b, c)
}

/// `max` with Arm `fmax` semantics for non-NaN inputs (the only ones that matter here); NaN in
/// `v` propagates like `vmaxq_f32`.
#[inline(always)]
fn vmax(a: f32, v: f32) -> f32 {
    if v.is_nan() {
        v
    } else if a > v {
        a
    } else {
        v
    }
}

#[inline(always)]
fn vmin(a: f32, v: f32) -> f32 {
    if v.is_nan() {
        v
    } else if a < v {
        a
    } else {
        v
    }
}

// ---- erf (MLAS generic kernel) ----

const ERF_SPLIT: f32 = 0.921875;
const ERF_UPPER: f32 = 3.925;
const ERF_SMALL: [f32; 6] = [
    -5.99104969e-4,
    4.99339588e-3,
    -2.67667342e-2,
    1.12818025e-1,
    -3.76124859e-1,
    1.28379151e-1,
];
const ERF_BIG: [f32; 7] = [
    1.72948930e-5,
    -3.83208680e-4,
    3.88393435e-3,
    -2.42545605e-2,
    1.06777847e-1,
    6.34846687e-1,
    1.28717512e-1,
];
const EXP_LOWER: f32 = -88.376_26;
const EXP_LOG2E: f32 = std::f32::consts::LOG2_E;
const EXP_C: f32 = 1.258_291_2e7;
const EXP_LOG2_HI: f32 = -6.931_457_5e-1;
const EXP_LOG2_LO: f32 = -1.428_606_8e-6;
const ERF_EXP_P: [f32; 7] = [
    1.38319808e-3,
    8.37550033e-3,
    4.16689515e-2,
    1.66664466e-1,
    4.99999851e-1,
    1.0,
    1.0,
];

/// Error function, as `MlasComputeErf`.
#[inline(always)]
pub fn erf(x: f32) -> f32 {
    let sign = x.to_bits() & 0x8000_0000;
    let a = vmin(ERF_UPPER, f32::from_bits(x.to_bits() & 0x7fff_ffff));
    let r = if a > ERF_SPLIT {
        let mut rb = ERF_BIG[0];
        for &c in &ERF_BIG[1..] {
            rb = fma(rb, a, c);
        }
        rb = fma(rb, a, a);
        rb = vmax(EXP_LOWER, -rb);
        let r = fma(EXP_LOG2E, rb, EXP_C) - EXP_C;
        let mut fx = fma(r, EXP_LOG2_HI, rb);
        fx = fma(r, EXP_LOG2_LO, fx);
        let mut y = ERF_EXP_P[0];
        for &c in &ERF_EXP_P[1..] {
            y = fma(y, fx, c);
        }
        let pow2 = f32::from_bits(((r as i32 + 127) as u32) << 23);
        1.0 - y * pow2
    } else {
        let sq = a * a;
        let mut r = ERF_SMALL[0];
        for &c in &ERF_SMALL[1..] {
            r = fma(r, sq, c);
        }
        fma(r, a, a)
    };
    f32::from_bits(r.to_bits() | sign)
}

/// Four lanes of [`erf`] with NEON, bit-identical to it: both branches are computed and the
/// lane's branch is selected, every fused step is `vfmaq_f32`, every plain step a single vector op.
///
/// # Safety
/// The CPU must support NEON.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[inline]
pub unsafe fn erf_neon(x: std::arch::aarch64::float32x4_t) -> std::arch::aarch64::float32x4_t {
    use std::arch::aarch64::*;
    let bits = vreinterpretq_u32_f32(x);
    let sign = vandq_u32(bits, vdupq_n_u32(0x8000_0000));
    let a = vminq_f32(
        vdupq_n_f32(ERF_UPPER),
        vreinterpretq_f32_u32(vandq_u32(bits, vdupq_n_u32(0x7fff_ffff))),
    );
    // vfmaq_f32(c, a, b) = a * b + c
    let mut rb = vdupq_n_f32(ERF_BIG[0]);
    for &c in &ERF_BIG[1..] {
        rb = vfmaq_f32(vdupq_n_f32(c), rb, a);
    }
    rb = vfmaq_f32(a, rb, a);
    rb = vmaxq_f32(vdupq_n_f32(EXP_LOWER), vnegq_f32(rb));
    let r = vsubq_f32(
        vfmaq_f32(vdupq_n_f32(EXP_C), vdupq_n_f32(EXP_LOG2E), rb),
        vdupq_n_f32(EXP_C),
    );
    let mut fx = vfmaq_f32(rb, r, vdupq_n_f32(EXP_LOG2_HI));
    fx = vfmaq_f32(fx, r, vdupq_n_f32(EXP_LOG2_LO));
    let mut y = vdupq_n_f32(ERF_EXP_P[0]);
    for &c in &ERF_EXP_P[1..] {
        y = vfmaq_f32(vdupq_n_f32(c), y, fx);
    }
    let pow2 = vreinterpretq_f32_s32(vshlq_n_s32::<23>(vaddq_s32(
        vcvtq_s32_f32(r),
        vdupq_n_s32(127),
    )));
    let big = vsubq_f32(vdupq_n_f32(1.0), vmulq_f32(y, pow2));
    let sq = vmulq_f32(a, a);
    let mut rs = vdupq_n_f32(ERF_SMALL[0]);
    for &c in &ERF_SMALL[1..] {
        rs = vfmaq_f32(vdupq_n_f32(c), rs, sq);
    }
    let small = vfmaq_f32(a, rs, a);
    let pick = vcgtq_f32(a, vdupq_n_f32(ERF_SPLIT));
    let res = vbslq_f32(pick, big, small);
    vreinterpretq_f32_u32(vorrq_u32(vreinterpretq_u32_f32(res), sign))
}

/// One vector (8 or 16 lanes) of [`erf`] on x86 (generic over `super::wide`; FMA needed), bit-identical to it
/// for every non-NaN input: both branches are computed and the lane's branch selected. Step by
/// step against the scalar code:
/// * `|x|` and the sign by bit masks (`and_i`), exactly as the scalar `to_bits` masks;
/// * `vmin(UPPER, v)` = `min_f(UPPER, v)`: `min_f(p, q)` is `if p < q { p } else { q }`, which
///   also returns `q` when `q` is NaN, the scalar `vmin`'s NaN rule;
/// * every `fma(p, q, c)` is `fmadd_f(p, q, c)` (one rounding; the order of the two factors does
///   not change a product), every plain step one vector operation;
/// * `-rb` flips the sign bit (`xor_i`), as scalar negation does; `vmax(LOWER, v)` =
///   `max_f(LOWER, v)` by the same argument as `vmin`;
/// * `r as i32`: `r` is integral (the `+ C - C` rounding trick) and, in the lanes that take this
///   branch (`a` in (0.921875, 3.925]), small, so the truncating `cvtt_f_i32` equals the
///   saturating `as` cast; lanes that take the other branch discard the value;
/// * the branch: `pick_gt_f(a, SPLIT, big, small)` takes `big` exactly where `a > SPLIT`, which is
///   false for NaN like the scalar comparison.
///
/// For NaN inputs the result is NaN; which NaN is not guaranteed to match (see the tests).
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
pub(crate) unsafe fn erf_x86<V: super::wide::Wide>(x: V::F) -> V::F {
    // (a macro, not a closure: a closure would not inherit the CPU features)
    macro_rules! c {
        ($v:expr) => {
            V::set1_f($v)
        };
    }
    let bits = V::f_as_i(x);
    let sign = V::and_i(bits, V::set1_i32(i32::MIN));
    let a = V::min_f(
        c!(ERF_UPPER),
        V::i_as_f(V::and_i(bits, V::set1_i32(i32::MAX))),
    );
    let mut rb = c!(ERF_BIG[0]);
    for &k in &ERF_BIG[1..] {
        rb = V::fmadd_f(rb, a, c!(k));
    }
    rb = V::fmadd_f(rb, a, a);
    let neg = V::i_as_f(V::xor_i(V::f_as_i(rb), V::set1_i32(i32::MIN)));
    rb = V::max_f(c!(EXP_LOWER), neg);
    let r = V::sub_f(V::fmadd_f(c!(EXP_LOG2E), rb, c!(EXP_C)), c!(EXP_C));
    let mut fx = V::fmadd_f(r, c!(EXP_LOG2_HI), rb);
    fx = V::fmadd_f(r, c!(EXP_LOG2_LO), fx);
    let mut y = c!(ERF_EXP_P[0]);
    for &k in &ERF_EXP_P[1..] {
        y = V::fmadd_f(y, fx, c!(k));
    }
    let pow2 = V::i_as_f(V::shl23(V::add_i32(V::cvtt_f_i32(r), V::set1_i32(127))));
    let big = V::sub_f(c!(1.0), V::mul_f(y, pow2));
    let sq = V::mul_f(a, a);
    let mut rs = c!(ERF_SMALL[0]);
    for &k in &ERF_SMALL[1..] {
        rs = V::fmadd_f(rs, sq, c!(k));
    }
    let small = V::fmadd_f(rs, a, a);
    let res = V::pick_gt_f(a, c!(ERF_SPLIT), big, small);
    V::i_as_f(V::or_i(V::f_as_i(res), sign))
}

// ---- logistic (MLAS generic kernel) ----

const LOGI_A: [f32; 5] = [
    4.37031012579801e-11,
    1.15627324459942e-07,
    6.08574864600143e-05,
    8.51377133304701e-03,
    2.48287947061529e-01,
];
const LOGI_B: [f32; 6] = [
    6.10247389755681e-13,
    5.76102136993427e-09,
    6.29106785017040e-06,
    1.70198817374094e-03,
    1.16817656904453e-01,
    9.93151921023180e-01,
];

/// Logistic sigmoid, as `MlasComputeLogistic`.
#[inline(always)]
pub fn logistic(x: f32) -> f32 {
    let v = vmin(18.0, vmax(-18.0, x));
    let v2 = v * v;
    let mut p = fma(v2, LOGI_A[0], LOGI_A[1]);
    for &c in &LOGI_A[2..] {
        p = fma(p, v2, c);
    }
    p *= v;
    let mut q = fma(v2, LOGI_B[0], LOGI_B[1]);
    for &c in &LOGI_B[2..] {
        q = fma(q, v2, c);
    }
    let r = p / q + 0.5;
    // vmaxq/vminq clamp
    vmin(1.0, vmax(0.0, r))
}

#[inline(always)]
fn erf_slice_body(x: &[f32], out: &mut [f32]) {
    for (o, &v) in out.iter_mut().zip(x) {
        *o = erf(v);
    }
}

#[inline(always)]
fn logistic_slice_body(x: &[f32], out: &mut [f32]) {
    for (o, &v) in out.iter_mut().zip(x) {
        *o = logistic(v);
    }
}

super::simd::fma_compiled! {
    /// [`erf`] over a slice: `out[i] = erf(x[i])`.
    pub(crate) fn erf_slice / erf_slice_fma = erf_slice_body(x: &[f32], out: &mut [f32])
}

super::simd::fma_compiled! {
    /// [`logistic`] over a slice: `out[i] = logistic(x[i])`.
    pub(crate) fn logistic_slice / logistic_slice_fma = logistic_slice_body(
        x: &[f32],
        out: &mut [f32],
    )
}

// ---- softmax exponential (MlasComputeSumExpVector) ----

const SUMEXP_LOWER: f32 = -88.376_26;
const ROUND_BIAS: f32 = 12_582_912.0;
const SUMEXP_POLY: [f32; 7] = [
    f32::from_bits(0x3ab4_a000), // 0x1.694000p-10
    f32::from_bits(0x3c09_2f6e), // 0x1.125edcp-7
    f32::from_bits(0x3d2a_adad), // 0x1.555b5ap-5
    f32::from_bits(0x3e2a_aa28), // 0x1.555450p-3
    f32::from_bits(0x3eff_fffb), // 0x1.fffff6p-2
    1.0,
    1.0,
];

/// `exp(x + neg_max)` as the softmax kernel computes it.
#[inline(always)]
pub fn sum_exp(x: f32, neg_max: f32) -> f32 {
    let v = vmax(SUMEXP_LOWER, x + neg_max);
    let biased = fma(v, EXP_LOG2E, ROUND_BIAS);
    let m = biased - ROUND_BIAS;
    let mut v = fma(m, EXP_LOG2_HI, v);
    v = fma(m, EXP_LOG2_LO, v);
    let normal = (biased.to_bits() << 23).wrapping_add(0x3F80_0000);
    let mut p = SUMEXP_POLY[0];
    for &c in &SUMEXP_POLY[1..] {
        p = fma(p, v, c);
    }
    p * f32::from_bits(normal)
}

/// One softmax row in place, as `MlasComputeSoftmax` (non-log) does it.
/// The row maximum as the sequential `vmax` scan gives it. Without NaN the maximum does not depend
/// on the order (only the sign of a zero maximum can, and `x - max` is then the same for every
/// `x`), so eight independent lanes are scanned; with a NaN the sequential scan runs.
fn row_max(row: &[f32]) -> f32 {
    if row.iter().fold(false, |acc, v| acc | v.is_nan()) {
        let mut mx = f32::MIN;
        for &v in row {
            mx = vmax(mx, v);
        }
        return mx;
    }
    let mut m = [f32::MIN; 8];
    let (chunks, rest) = row.as_chunks::<8>();
    for ch in chunks {
        for l in 0..8 {
            m[l] = vmax(m[l], ch[l]);
        }
    }
    for (l, &v) in rest.iter().enumerate() {
        m[l] = vmax(m[l], v);
    }
    m.iter().fold(f32::MIN, |a, &v| vmax(a, v))
}

pub fn softmax_row(row: &mut [f32]) {
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        // SAFETY: NEON was detected at run time; every access stays inside `row`.
        unsafe { softmax_row_neon(row) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx2_fma {
        // SAFETY: AVX2 and FMA were detected at run time; every access stays inside `row`.
        unsafe { softmax_row_avx2(row) };
        return;
    }
    softmax_row_plain(row)
}

/// Eight lanes of [`sum_exp`] on x86 (FMA needed), bit-identical to it: `vmax(LOWER, v)` is
/// `max_f(LOWER, v)` (see [`erf_x86`]), every `fma` one `fmadd_f`, `biased.to_bits() << 23` a
/// logical shift of the same bits (`slli_i32`) and the wrapping add `add_i32`.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn sum_exp_x86<V: super::x86::Simd>(x: V::F, nm: V::F) -> V::F {
    // (a macro, not a closure: a closure would not inherit the CPU features)
    macro_rules! c {
        ($v:expr) => {
            V::set1_f($v)
        };
    }
    let v = V::max_f(c!(SUMEXP_LOWER), V::add_f(x, nm));
    let biased = V::fmadd_f(v, c!(EXP_LOG2E), c!(ROUND_BIAS));
    let m = V::sub_f(biased, c!(ROUND_BIAS));
    let mut v = V::fmadd_f(m, c!(EXP_LOG2_HI), v);
    v = V::fmadd_f(m, c!(EXP_LOG2_LO), v);
    let normal = V::add_i32(
        V::slli_i32::<23>(V::f_as_i(biased)),
        V::set1_i32(0x3F80_0000),
    );
    let mut p = c!(SUMEXP_POLY[0]);
    for &k in &SUMEXP_POLY[1..] {
        p = V::fmadd_f(p, v, c!(k));
    }
    V::mul_f(p, V::i_as_f(normal))
}

/// x86 twin of [`row_max`], 16 lanes: `max_f(m, x)` is `vmax(m, x)` when neither is NaN, and with a
/// NaN in the row (`cmpunord_f`) the plain function runs. As there, only the sign of a zero maximum
/// can depend on the number of lanes, and the softmax does not.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn row_max_x86<V: super::x86::Simd>(row: &[f32]) -> f32 {
    let (chunks, rest) = row.as_chunks::<16>();
    let mut m = [V::set1_f(f32::MIN); 2];
    let mut nan = V::f_as_i(V::zero_f());
    for ch in chunks {
        let (a, b) = (V::loadu_f(ch.as_ptr()), V::loadu_f(ch.as_ptr().add(8)));
        m = [V::max_f(m[0], a), V::max_f(m[1], b)];
        nan = V::or_i(nan, V::f_as_i(V::cmpunord_f(a, b)));
    }
    let (mut lanes, mut bad) = ([0.0f32; 8], [0u32; 8]);
    V::storeu_f(lanes.as_mut_ptr(), V::max_f(m[0], m[1]));
    V::storeu_i(bad.as_mut_ptr().cast(), nan);
    if bad != [0; 8] || rest.iter().any(|v| v.is_nan()) {
        return row_max(row);
    }
    lanes.iter().chain(rest).fold(f32::MIN, |a, &v| vmax(a, v))
}

/// x86 twin of [`softmax_row_plain`]: the same four partial sums in the same order. The plain
/// loop adds elements `i + l` and then `i + 4 + l` into partial sum `l` per step of eight; here
/// the eight exponentials are one vector, and its low four lanes then its high four lanes are
/// added into the four partial sums (`add_q` of `lo_f`, then of `hi_f`): the same additions in the
/// same order. A remaining block of four and the tail go through the scalar code on the same
/// partial sums; the final sum, the reciprocal and the scaling (`mul_f`, a product per element)
/// are the plain ones.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn softmax_row_x86<V: super::x86::Simd>(row: &mut [f32]) {
    let nm = -row_max_x86::<V>(row);
    let vnm = V::set1_f(nm);
    let n = row.len();
    let p = row.as_mut_ptr();
    let mut i = 0;
    let mut acc = 0.0f32;
    if n >= 4 {
        let mut lanes = V::zero_q();
        while n - i >= 8 {
            let e = sum_exp_x86::<V>(V::loadu_f(p.add(i)), vnm);
            lanes = V::add_q(V::add_q(lanes, V::lo_f(e)), V::hi_f(e));
            V::storeu_f(p.add(i), e);
            i += 8;
        }
        let mut l = [0.0f32; 4];
        V::storeu_q(l.as_mut_ptr(), lanes);
        while n - i >= 4 {
            for (k, lk) in l.iter_mut().enumerate() {
                let e = sum_exp(row[i + k], nm);
                *lk += e;
                row[i + k] = e;
            }
            i += 4;
        }
        acc = (l[0] + l[1]) + (l[2] + l[3]);
    }
    while i < n {
        let e = sum_exp(row[i], nm);
        acc += e;
        row[i] = e;
        i += 1;
    }
    let scale = 1.0f32 / acc;
    let vs = V::set1_f(scale);
    let mut j = 0;
    while j + 8 <= n {
        V::storeu_f(p.add(j), V::mul_f(V::loadu_f(p.add(j)), vs));
        j += 8;
    }
    for v in row[j..].iter_mut() {
        *v *= scale;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn softmax_row_avx2(row: &mut [f32]) {
    softmax_row_x86::<super::x86::Avx2>(row)
}

/// Four lanes of [`sum_exp`], bit-identical to it.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn sum_exp_neon(
    x: std::arch::aarch64::float32x4_t,
    nm: std::arch::aarch64::float32x4_t,
) -> std::arch::aarch64::float32x4_t {
    use std::arch::aarch64::*;
    let v = vmaxq_f32(vdupq_n_f32(SUMEXP_LOWER), vaddq_f32(x, nm));
    let biased = vfmaq_f32(vdupq_n_f32(ROUND_BIAS), v, vdupq_n_f32(EXP_LOG2E));
    let m = vsubq_f32(biased, vdupq_n_f32(ROUND_BIAS));
    let mut v = vfmaq_f32(v, m, vdupq_n_f32(EXP_LOG2_HI));
    v = vfmaq_f32(v, m, vdupq_n_f32(EXP_LOG2_LO));
    let normal = vaddq_u32(
        vshlq_n_u32::<23>(vreinterpretq_u32_f32(biased)),
        vdupq_n_u32(0x3F80_0000),
    );
    let mut p = vdupq_n_f32(SUMEXP_POLY[0]);
    for &c in &SUMEXP_POLY[1..] {
        p = vfmaq_f32(vdupq_n_f32(c), p, v);
    }
    vmulq_f32(p, vreinterpretq_f32_u32(normal))
}

/// NEON twin of [`softmax_row_plain`]: the same lanes, the same order of additions.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn softmax_row_neon(row: &mut [f32]) {
    use std::arch::aarch64::*;
    let nm = -row_max(row);
    let vnm = vdupq_n_f32(nm);
    let n = row.len();
    let p = row.as_mut_ptr();
    let mut i = 0;
    let mut acc = 0.0f32;
    if n >= 4 {
        let mut lanes = vdupq_n_f32(0.0);
        while n - i >= 8 {
            let v0 = sum_exp_neon(vld1q_f32(p.add(i)), vnm);
            let v1 = sum_exp_neon(vld1q_f32(p.add(i + 4)), vnm);
            lanes = vaddq_f32(lanes, v0);
            lanes = vaddq_f32(lanes, v1);
            vst1q_f32(p.add(i), v0);
            vst1q_f32(p.add(i + 4), v1);
            i += 8;
        }
        while n - i >= 4 {
            let e = sum_exp_neon(vld1q_f32(p.add(i)), vnm);
            lanes = vaddq_f32(lanes, e);
            vst1q_f32(p.add(i), e);
            i += 4;
        }
        let l = [
            vgetq_lane_f32::<0>(lanes),
            vgetq_lane_f32::<1>(lanes),
            vgetq_lane_f32::<2>(lanes),
            vgetq_lane_f32::<3>(lanes),
        ];
        acc = (l[0] + l[1]) + (l[2] + l[3]);
    }
    while i < n {
        let e = sum_exp(row[i], nm);
        acc += e;
        row[i] = e;
        i += 1;
    }
    let scale = 1.0f32 / acc;
    let vs = vdupq_n_f32(scale);
    let mut j = 0;
    while j + 4 <= n {
        vst1q_f32(p.add(j), vmulq_f32(vld1q_f32(p.add(j)), vs));
        j += 4;
    }
    for v in row[j..].iter_mut() {
        *v *= scale;
    }
}

/// The portable twin of [`softmax_row`].
pub fn softmax_row_plain(row: &mut [f32]) {
    let nm = -row_max(row);
    let n = row.len();
    let mut i = 0;
    let mut acc = 0.0f32;
    if n >= 4 {
        let mut lanes = [0.0f32; 4];
        while n - i >= 8 {
            let mut v0 = [0.0f32; 4];
            let mut v1 = [0.0f32; 4];
            for l in 0..4 {
                v0[l] = sum_exp(row[i + l], nm);
                v1[l] = sum_exp(row[i + 4 + l], nm);
            }
            for l in 0..4 {
                lanes[l] += v0[l];
                lanes[l] += v1[l];
                row[i + l] = v0[l];
                row[i + 4 + l] = v1[l];
            }
            i += 8;
        }
        while n - i >= 4 {
            for l in 0..4 {
                let e = sum_exp(row[i + l], nm);
                lanes[l] += e;
                row[i + l] = e;
            }
            i += 4;
        }
        acc = (lanes[0] + lanes[1]) + (lanes[2] + lanes[3]);
    }
    while i < n {
        let e = sum_exp(row[i], nm);
        acc += e;
        row[i] = e;
        i += 1;
    }
    let scale = 1.0f32 / acc;
    for v in row.iter_mut() {
        *v *= scale;
    }
}

// ---- log ----
//
// x = 2^e * m with m in [sqrt(1/2), sqrt(2)), then log(x) = e * ln 2 + log(1 + t), t = m - 1.
//
// Range reduction (from `sse_mathfun.h`, zlib): the mantissa bits are given the exponent of 0.5,
// so m0 is in [0.5, 1) and e is the stored exponent - 126; when m0 < sqrt(1/2) the mantissa is
// doubled (t = 2 m0 - 1) and e lowered by one. Every step is exact.
//
// log(1 + t) = t P(t) / Q(t) with P = 1 + t + P2 t^2 and Q = 1 + 3/2 t + Q2 t^2 + Q3 t^3: the
// shape of the Padé [3/3] approximant of log(1 + t) (P2 = 11/60, Q2 = 3/5, Q3 = 1/20 there),
// with P2, Q2, Q3 moved off the Padé values; the largest relative error of the exact rational
// on the reduced range is 3.8e-8. The three constants are our own: a least-squares fit of this
// shape to the outputs, on [sqrt(1/2), sqrt(2)), of the implementation this one replaced (which
// matched ONNX Runtime), then a search over neighbouring f32 values until they agreed bit for
// bit. P and Q are evaluated by Horner with fused steps, t * P is rounded, then divided by Q; the
// exponent joins in one fused step, fma(e, ln 2, .), with ln 2 rounded to f32.
//
// With this operation order the results equal the replaced implementation's on all 2^32 inputs
// (and so ONNX Runtime 1.26's in the models; `log_bits.rs` pins a sample of them). Subnormal
// inputs are first scaled by 2^23 (exact); 0 gives -inf, +inf gives +inf, negative numbers and
// NaN give the default NaN (0x7fc00000). Only basic IEEE operations and fused multiply-adds are
// used, so every machine gives the same bits.

const LOG_P2: f32 = f32::from_bits(0x3e3a_f1c9); // 0.182562962
const LOG_Q2: f32 = f32::from_bits(0x3f19_674d); // 0.599232495
const LOG_Q3: f32 = f32::from_bits(0x3d4b_3a68); // 0.0496162474
const LOG_SQRT_HALF: f32 = std::f32::consts::FRAC_1_SQRT_2; // `cephes_SQRTHF` in sse_mathfun.h

/// [`log`] over a slice: `out[i] = log(x[i])`.
pub fn log_slice(x: &[f32], out: &mut [f32]) {
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        // SAFETY: NEON was detected at run time; every access stays inside both slices.
        unsafe { log_slice_neon(x, out) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx2_fma {
        // SAFETY: AVX2 and FMA were detected at run time; every access stays inside both slices.
        unsafe { log_slice_avx2(x, out) };
        return;
    }
    log_slice_plain(x, out)
}

/// Eight lanes of [`log`] for positive normal finite inputs on x86 (FMA needed), bit-identical
/// to it. For such inputs the scalar code skips its special cases and the subnormal scaling; then:
/// * `e = (bits >> 23) - 126` (`srli_i32`, `sub_i32`), and `m` from the same bit masks;
/// * `low = cmplt_f(m, SQRT_HALF)` is the scalar `m < SQRT_HALF` (all ones = -1 as an integer),
///   so `add_i32(e, low)` is the scalar `e -= 1` on those lanes, and `blendv_f` picks
///   `(m + m) - 1` there and `m - 1` elsewhere;
/// * the two Horner chains as `fmadd_f`, `t * p` then the division, each one IEEE operation;
/// * `e as f32` is `cvt_i32_f` (exact for these small integers), then `fmadd_f(e, LN_2, r)`.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn log_x86<V: super::x86::Simd>(v: V::F) -> V::F {
    // (a macro, not a closure: a closure would not inherit the CPU features)
    macro_rules! c {
        ($v:expr) => {
            V::set1_f($v)
        };
    }
    let bits = V::f_as_i(v);
    let m = V::i_as_f(V::or_i(
        V::and_i(bits, V::set1_i32(0x007f_ffff)),
        V::set1_i32(0x3f00_0000),
    ));
    let low = V::cmplt_f(m, c!(LOG_SQRT_HALF));
    let e = V::add_i32(
        V::sub_i32(V::srli_i32::<23>(bits), V::set1_i32(126)),
        V::f_as_i(low),
    );
    let one = c!(1.0);
    let t = V::blendv_f(V::sub_f(m, one), V::sub_f(V::add_f(m, m), one), low);
    let p = V::fmadd_f(V::fmadd_f(c!(LOG_P2), t, one), t, one);
    let q = V::fmadd_f(
        V::fmadd_f(V::fmadd_f(c!(LOG_Q3), t, c!(LOG_Q2)), t, c!(1.5)),
        t,
        one,
    );
    let r = V::div_f(V::mul_f(t, p), q);
    V::fmadd_f(V::cvt_i32_f(e), c!(std::f32::consts::LN_2), r)
}

/// x86 twin of [`log_slice_plain`]: eight lanes at a time when all eight are positive normal
/// finite numbers (bits in [0x0080_0000, 0x7f80_0000)), [`log`] for the other groups and the
/// tail.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn log_slice_x86<V: super::x86::Simd>(x: &[f32], out: &mut [f32]) {
    let n = x.len().min(out.len());
    let mut i = 0;
    while i + 8 <= n {
        if x[i..i + 8]
            .iter()
            .all(|v| (0x0080_0000..0x7f80_0000).contains(&v.to_bits()))
        {
            V::storeu_f(
                out.as_mut_ptr().add(i),
                log_x86::<V>(V::loadu_f(x.as_ptr().add(i))),
            );
        } else {
            for k in i..i + 8 {
                out[k] = log(x[k]);
            }
        }
        i += 8;
    }
    for k in i..n {
        out[k] = log(x[k]);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn log_slice_avx2(x: &[f32], out: &mut [f32]) {
    log_slice_x86::<super::x86::Avx2>(x, out)
}

/// The portable twin of [`log_slice`].
pub fn log_slice_plain(x: &[f32], out: &mut [f32]) {
    for (o, &v) in out.iter_mut().zip(x) {
        *o = log(v);
    }
}

/// Natural logarithm.
#[inline(always)]
pub fn log(v: f32) -> f32 {
    if v.is_nan() || v <= 0.0 {
        return if v == 0.0 {
            f32::NEG_INFINITY
        } else {
            f32::NAN
        };
    }
    if v == f32::INFINITY {
        return v;
    }
    let (mut bits, mut e) = (v.to_bits(), -126i32);
    if bits < 0x0080_0000 {
        bits = (v * 8_388_608.0).to_bits();
        e -= 23;
    }
    e += (bits >> 23) as i32;
    let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f00_0000);
    let t = if m < LOG_SQRT_HALF {
        e -= 1;
        (m + m) - 1.0
    } else {
        m - 1.0
    };
    let p = fma(fma(LOG_P2, t, 1.0), t, 1.0);
    let q = fma(fma(fma(LOG_Q3, t, LOG_Q2), t, 1.5), t, 1.0);
    fma(e as f32, std::f32::consts::LN_2, (t * p) / q)
}

/// Four lanes of [`log`] for positive normal finite inputs, bit-identical to it: the same steps
/// as single vector operations (`vfmaq_f32` for every fused step, `vdivq_f32` for the division).
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn log_neon(v: std::arch::aarch64::float32x4_t) -> std::arch::aarch64::float32x4_t {
    use std::arch::aarch64::*;
    let bits = vreinterpretq_u32_f32(v);
    let m = vreinterpretq_f32_u32(vorrq_u32(
        vandq_u32(bits, vdupq_n_u32(0x007f_ffff)),
        vdupq_n_u32(0x3f00_0000),
    ));
    let low = vcltq_f32(m, vdupq_n_f32(LOG_SQRT_HALF));
    // The exponent - 126, and one less where the mantissa is doubled (`low` is -1 there).
    let e = vaddq_s32(
        vsubq_s32(
            vreinterpretq_s32_u32(vshrq_n_u32::<23>(bits)),
            vdupq_n_s32(126),
        ),
        vreinterpretq_s32_u32(low),
    );
    let one = vdupq_n_f32(1.0);
    let t = vbslq_f32(low, vsubq_f32(vaddq_f32(m, m), one), vsubq_f32(m, one));
    // vfmaq_f32(c, a, b) = a * b + c
    let p = vfmaq_f32(one, vfmaq_f32(one, vdupq_n_f32(LOG_P2), t), t);
    let q = vfmaq_f32(
        vdupq_n_f32(1.5),
        vfmaq_f32(vdupq_n_f32(LOG_Q2), vdupq_n_f32(LOG_Q3), t),
        t,
    );
    let q = vfmaq_f32(one, q, t);
    let r = vdivq_f32(vmulq_f32(t, p), q);
    vfmaq_f32(r, vcvtq_f32_s32(e), vdupq_n_f32(std::f32::consts::LN_2))
}

/// NEON twin of [`log_slice_plain`]: four lanes at a time when all four are positive normal
/// finite numbers, [`log`] for the other groups and the tail.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn log_slice_neon(x: &[f32], out: &mut [f32]) {
    use std::arch::aarch64::*;
    let n = x.len().min(out.len());
    let mut i = 0;
    while i + 4 <= n {
        // SAFETY: i + 4 <= n, the length of both slices.
        let v = unsafe { vld1q_f32(x.as_ptr().add(i)) };
        // Positive normal finite: bits in [0x0080_0000, 0x7f80_0000).
        let off = vsubq_u32(vreinterpretq_u32_f32(v), vdupq_n_u32(0x0080_0000));
        if vmaxvq_u32(off) < 0x7f00_0000 {
            // SAFETY: as above.
            unsafe { vst1q_f32(out.as_mut_ptr().add(i), log_neon(v)) };
        } else {
            for k in i..i + 4 {
                out[k] = log(x[k]);
            }
        }
        i += 4;
    }
    for k in i..n {
        out[k] = log(x[k]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn softmax_simd_twin_matches_plain() {
        for n in [1usize, 3, 4, 7, 8, 12, 48, 49, 64, 301] {
            let base: Vec<f32> = (0..n)
                .map(|i| ((i * 7919) % 211) as f32 * 0.37 - 40.0)
                .collect();
            let mut variants = vec![base.clone()];
            let mut big = base.clone();
            big[0] = -1e30;
            variants.push(big);
            variants.push(vec![-3.4e38; n]);
            for v in variants {
                let mut a = v.clone();
                let mut b = v.clone();
                softmax_row_plain(&mut a);
                softmax_row(&mut b);
                assert_eq!(
                    a.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                    b.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                    "n {n}"
                );
            }
        }
    }

    #[test]
    #[allow(clippy::approx_constant)] // checks the decimal digits of the references on purpose
    fn constants_decode() {
        // Hex-float constants written as bit patterns.
        assert_eq!(SUMEXP_POLY[0], 1.0 / 1024.0 * (1.0 + 0x694 as f32 / 4096.0));
        assert_eq!(SUMEXP_POLY[4], 0.25 * (1.0 + 0x7ffffb as f32 / 8_388_608.0));
        assert_eq!(LOG_P2, 0.182_562_96);
        assert_eq!(LOG_Q2, 0.599_232_5);
        assert_eq!(LOG_Q3, 0.049_616_247);
        assert_eq!(
            std::f32::consts::FRAC_1_SQRT_2,
            0.707106781186547524f64 as f32
        );
        assert_eq!(EXP_LOWER, -88.3762626647949f64 as f32);
        assert_eq!(EXP_LOG2E, 1.44269504088896341f64 as f32);
    }

    #[test]
    fn close_to_libm() {
        for i in -400..400 {
            let x = i as f32 * 0.01;
            assert!((erf(x) as f64 - libm_erf(x as f64)).abs() < 2e-6, "erf {x}");
            let s = 1.0 / (1.0 + (-(x as f64)).exp());
            assert!((logistic(x) as f64 - s).abs() < 2e-6, "logistic {x}");
            assert!(
                (sum_exp(x, 0.0) as f64 - (x as f64).exp()).abs() < 2e-6 * (x as f64).exp(),
                "exp {x}"
            );
        }
        for i in 1..2000 {
            let x = i as f32 * 0.37;
            assert!(
                (log(x) as f64 - (x as f64).ln()).abs() < 1e-6 * (1.0 + (x as f64).ln().abs()),
                "log {x}"
            );
        }
        assert_eq!(log(0.0), f32::NEG_INFINITY);
        assert!(log(-1.0).is_nan());
        assert!((log(1e-40) as f64 - (1e-40f64).ln()).abs() < 1e-3);
        let mut row = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, -1.0, 0.5];
        softmax_row(&mut row);
        let s: f32 = row.iter().sum();
        assert!((s - 1.0).abs() < 1e-6);
    }

    fn libm_erf(x: f64) -> f64 {
        // Abramowitz-Stegun 7.1.26 is too coarse; use a series / continued fraction.
        let t = x.abs();
        let r = if t < 3.0 {
            let mut sum = t;
            let mut term = t;
            let mut n = 0.0;
            loop {
                n += 1.0;
                term *= -t * t / n;
                let add = term / (2.0 * n + 1.0);
                sum += add;
                if add.abs() < 1e-17 {
                    break;
                }
            }
            sum * 2.0 / std::f64::consts::PI.sqrt()
        } else {
            1.0 - (-t * t).exp() / (t * std::f64::consts::PI.sqrt())
                * (1.0 - 0.5 / (t * t) + 0.75 / (t * t * t * t))
        };
        r.copysign(x)
    }
}

/// The x86 twins of `erf`, the softmax row and `log` on the lane model (every machine) and on
/// the hardware (x86-64 with AVX2 and FMA) against the scalar code. Non-NaN results must be equal
/// bit for bit; a NaN result must be NaN on both sides (which NaN a fused multiply-add returns is
/// not fixed between the scalar `fmaf` and the vector instruction).
#[cfg(test)]
mod x86_tests {
    use super::*;
    use crate::ops::x86::{Emu, Simd};

    fn same(a: f32, b: f32) -> bool {
        a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
    }

    fn inputs() -> Vec<f32> {
        let mut v: Vec<f32> = (0..20001).map(|i| (i as f32 - 10000.0) * 7e-4).collect();
        v.extend([
            f32::NAN,
            -f32::NAN,
            f32::INFINITY,
            -f32::INFINITY,
            0.0,
            -0.0,
            1e-30,
            -1e-30,
            1e-42,
            ERF_UPPER,
            f32::from_bits(ERF_UPPER.to_bits() + 1),
            ERF_SPLIT,
            f32::from_bits(ERF_SPLIT.to_bits() + 1),
            f32::from_bits(ERF_SPLIT.to_bits() - 1),
            -ERF_SPLIT,
            1e30,
            -88.5,
            88.7,
            std::f32::consts::FRAC_1_SQRT_2,
            f32::from_bits(std::f32::consts::FRAC_1_SQRT_2.to_bits() - 1),
            f32::MIN_POSITIVE,
            f32::MAX,
        ]);
        let mut s = 21u32;
        for _ in 0..20000 {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            v.push(f32::from_bits(s));
        }
        v
    }

    #[cfg(target_arch = "x86_64")]
    fn hw() -> bool {
        crate::ops::simd::features().avx2_fma
    }

    #[test]
    fn x86_erf_matches_scalar() {
        let v = inputs();
        for ch in v.as_chunks::<8>().0 {
            // SAFETY: the lane model reads and writes local arrays only.
            let got = unsafe {
                let mut o = [0f32; 8];
                Emu::storeu_f(o.as_mut_ptr(), erf_x86::<Emu>(Emu::loadu_f(ch.as_ptr())));
                o
            };
            for (x, g) in ch.iter().zip(got) {
                assert!(
                    same(erf(*x), g),
                    "model erf({x:e}) = {:e}, twin {g:e}",
                    erf(*x)
                );
            }
            #[cfg(target_arch = "x86_64")]
            if hw() {
                use crate::ops::x86::Avx2;
                #[target_feature(enable = "avx2,fma")]
                unsafe fn run(p: *const f32, o: *mut f32) {
                    Avx2::storeu_f(o, erf_x86::<Avx2>(Avx2::loadu_f(p)));
                }
                let mut o = [0f32; 8];
                // SAFETY: AVX2 and FMA were detected; local arrays only.
                unsafe { run(ch.as_ptr(), o.as_mut_ptr()) };
                for (x, g) in ch.iter().zip(o) {
                    assert!(
                        same(erf(*x), g),
                        "avx2 erf({x:e}) = {:e}, twin {g:e}",
                        erf(*x)
                    );
                }
            }
        }
    }

    /// The slices as the operators call them (on x86-64 compiled with FMA) against the same
    /// scalar source compiled without it, where every fused step is a call of `fmaf`.
    #[test]
    fn erf_and_logistic_slices_match_scalar() {
        type Slice = fn(&[f32], &mut [f32]);
        let v = inputs();
        for (run, one) in [
            (erf_slice as Slice, erf as fn(f32) -> f32),
            (logistic_slice, logistic),
        ] {
            for x in [&v[..], &v[..13], &v[..1], &[]] {
                let mut got = vec![9.0f32; x.len()];
                run(x, &mut got);
                for (&x, &g) in x.iter().zip(&got) {
                    assert!(same(one(x), g), "f({x:e}) = {:e}, slice {g:e}", one(x));
                }
            }
        }
    }

    #[test]
    fn x86_softmax_matches_plain() {
        let mut s = 5u32;
        for n in [1usize, 3, 4, 7, 8, 9, 12, 15, 16, 48, 49, 64, 301] {
            for case in 0..7 {
                let mut row: Vec<f32> = (0..n)
                    .map(|_| {
                        s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
                        ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 60.0
                    })
                    .collect();
                match case {
                    1 => row[0] = -1e30,
                    2 => row[n / 2] = f32::NAN,
                    3 => row[0] = f32::NEG_INFINITY,
                    4 => row[n - 1] = f32::INFINITY,
                    5 => row.iter_mut().for_each(|v| *v = -3.4e38),
                    6 => row
                        .iter_mut()
                        .for_each(|v| *v = if *v > 0.0 { 0.0 } else { -0.0 }),
                    _ => {}
                }
                let mut want = row.clone();
                softmax_row_plain(&mut want);
                let mut got = row.clone();
                // SAFETY: the lane model touches only the row.
                unsafe { softmax_row_x86::<Emu>(&mut got) };
                for (w, g) in want.iter().zip(&got) {
                    assert!(same(*w, *g), "model n {n} case {case}");
                }
                #[cfg(target_arch = "x86_64")]
                if hw() {
                    let mut h = row.clone();
                    // SAFETY: AVX2 and FMA were detected; the row only.
                    unsafe { softmax_row_avx2(&mut h) };
                    for (w, g) in want.iter().zip(&h) {
                        assert!(same(*w, *g), "avx2 n {n} case {case}");
                    }
                }
            }
        }
    }

    /// The maximum in 16 lanes against the plain one, a NaN and the maximum at every place.
    #[test]
    fn x86_row_max_matches_plain() {
        for n in 0..50usize {
            for at in 0..n.max(1) {
                for special in [2.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                    let mut row: Vec<f32> = (0..n).map(|i| (i * 7 % 11) as f32 / -9.0).collect();
                    if let Some(v) = row.get_mut(at) {
                        *v = special;
                    }
                    let want = row_max(&row);
                    // SAFETY: the lane model touches only the row.
                    let got = unsafe { row_max_x86::<Emu>(&row) };
                    // (`==` for the zeros of both signs)
                    let equal = |g: f32| g == want || (g.is_nan() && want.is_nan());
                    assert!(equal(got), "n {n} at {at} {special}: {got} {want}");
                    #[cfg(target_arch = "x86_64")]
                    if hw() {
                        // SAFETY: AVX2 was detected; the row only.
                        let got = unsafe { row_max_x86::<crate::ops::x86::Avx2>(&row) };
                        assert!(equal(got), "avx2 n {n} at {at} {special}: {got} {want}");
                    }
                }
            }
        }
    }

    /// Many rows of comparable exponentials, where any change in the order of the partial sums
    /// shows up in the rounded sum.
    #[test]
    fn x86_softmax_keeps_the_order_of_sums() {
        let mut s = 77u32;
        for r in 0..3000 {
            let n = 8 + r % 57;
            let row: Vec<f32> = (0..n)
                .map(|_| {
                    s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
                    (s >> 8) as f32 / (1u32 << 24) as f32 * 3.0
                })
                .collect();
            let mut want = row.clone();
            softmax_row_plain(&mut want);
            let mut got = row.clone();
            // SAFETY: the lane model touches only the row.
            unsafe { softmax_row_x86::<Emu>(&mut got) };
            assert_eq!(want, got, "model row {r}");
            #[cfg(target_arch = "x86_64")]
            if hw() {
                let mut h = row.clone();
                // SAFETY: AVX2 and FMA were detected; the row only.
                unsafe { softmax_row_avx2(&mut h) };
                assert_eq!(want, h, "avx2 row {r}");
            }
        }
    }

    #[test]
    fn x86_log_matches_scalar() {
        let mut v = inputs();
        v.extend((0..4000).map(|i| f32::from_bits(0x3f00_0000 + i * 977)));
        v.extend((0..4000).map(|i| f32::from_bits(0x0080_0000 + i * 7)));
        for start in 0..3 {
            let x = &v[start..];
            let mut want = vec![0f32; x.len()];
            log_slice_plain(x, &mut want);
            let mut got = vec![0f32; x.len()];
            // SAFETY: the lane model touches only the slices.
            unsafe { log_slice_x86::<Emu>(x, &mut got) };
            for (i, (w, g)) in want.iter().zip(&got).enumerate() {
                assert!(same(*w, *g), "model log({:e})", x[i]);
            }
            #[cfg(target_arch = "x86_64")]
            if hw() {
                let mut h = vec![0f32; x.len()];
                // SAFETY: AVX2 and FMA were detected; the slices only.
                unsafe { log_slice_avx2(x, &mut h) };
                for (i, (w, g)) in want.iter().zip(&h).enumerate() {
                    assert!(same(*w, *g), "avx2 log({:e})", x[i]);
                }
            }
        }
    }
}

#[cfg(test)]
mod row_max_tests {
    use super::*;

    /// The softmax with the plain sequential maximum it had before.
    fn softmax_sequential(row: &mut [f32]) {
        let mut mx = f32::MIN;
        for &v in row.iter() {
            mx = vmax(mx, v);
        }
        let nm = -mx;
        let n = row.len();
        let (mut i, mut acc) = (0, 0.0f32);
        if n >= 4 {
            let mut lanes = [0.0f32; 4];
            while n - i >= 4 {
                for l in 0..4 {
                    let e = sum_exp(row[i + l], nm);
                    lanes[l] += e;
                    row[i + l] = e;
                }
                i += 4;
            }
            acc = (lanes[0] + lanes[1]) + (lanes[2] + lanes[3]);
        }
        while i < n {
            let e = sum_exp(row[i], nm);
            acc += e;
            row[i] = e;
            i += 1;
        }
        let scale = 1.0f32 / acc;
        for v in row.iter_mut() {
            *v *= scale;
        }
    }

    #[test]
    fn lane_maximum_gives_the_same_softmax() {
        let mut s = 3u32;
        for n in [1usize, 3, 4, 7, 8, 13, 48, 64] {
            for case in 0..6 {
                let mut row: Vec<f32> = (0..n)
                    .map(|_| {
                        s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
                        ((s >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 20.0
                    })
                    .collect();
                match case {
                    1 => row
                        .iter_mut()
                        .for_each(|v| *v = if *v > 0.0 { 0.0 } else { -0.0 }),
                    2 => row[n / 2] = f32::NAN,
                    3 => row[0] = f32::NEG_INFINITY,
                    4 => row[n - 1] = f32::INFINITY,
                    5 => row.iter_mut().for_each(|v| *v = -v.abs()),
                    _ => {}
                }
                let mut a = row.clone();
                let mut b = row.clone();
                let mut c = row.clone();
                softmax_sequential(&mut a);
                softmax_row_plain(&mut b);
                softmax_row(&mut c);
                let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
                assert_eq!(bits(&a), bits(&b), "n {n} case {case}");
                // on x86 the vector fma and the scalar `fmaf` may return different NaNs
                let nan = |v: &[f32]| {
                    v.iter()
                        .map(|x| match x.is_nan() && cfg!(target_arch = "x86_64") {
                            true => u32::MAX,
                            false => x.to_bits(),
                        })
                        .collect::<Vec<_>>()
                };
                assert_eq!(nan(&b), nan(&c), "n {n} case {case}");
            }
        }
    }
}

#[cfg(test)]
mod log_tests {
    use super::*;

    #[test]
    fn log_matches_the_recorded_bits() {
        let mut bad = Vec::new();
        for &(x, want) in super::super::log_bits::LOG_BITS.iter() {
            let got = log(f32::from_bits(x)).to_bits();
            if got != want {
                bad.push((x, got, want));
            }
        }
        assert!(
            bad.is_empty(),
            "{} differ, first {:08x?}",
            bad.len(),
            &bad[..bad.len().min(5)]
        );
        // The slice paths at every lane position and every tail length.
        let (xs, want): (Vec<f32>, Vec<u32>) = super::super::log_bits::LOG_BITS
            .iter()
            .map(|&(x, w)| (f32::from_bits(x), w))
            .unzip();
        for start in 0..4 {
            for tail in 0..4 {
                let end = xs.len() - tail;
                let mut out = vec![0.0f32; end - start];
                log_slice(&xs[start..end], &mut out);
                let mut plain = vec![0.0f32; end - start];
                log_slice_plain(&xs[start..end], &mut plain);
                for (i, (&o, &p)) in out.iter().zip(&plain).enumerate() {
                    assert_eq!(o.to_bits(), want[start + i], "slice at {}", start + i);
                    assert_eq!(p.to_bits(), want[start + i], "plain slice at {}", start + i);
                }
            }
        }
    }

    #[test]
    fn log_slice_twin_matches_scalar() {
        let mut v: Vec<f32> = vec![
            0.0,
            -0.0,
            1.0,
            -1.0,
            f32::MIN_POSITIVE,
            f32::MIN_POSITIVE * 0.5,
            1e-45,
            f32::MAX,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
            std::f32::consts::FRAC_1_SQRT_2,
            f32::from_bits(std::f32::consts::FRAC_1_SQRT_2.to_bits() - 1),
            f32::from_bits(std::f32::consts::FRAC_1_SQRT_2.to_bits() + 1),
            2.0,
            1e-10,
        ];
        let mut s = 9u32;
        for _ in 0..200_000 {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            v.push(f32::from_bits(s & 0x7fff_ffff));
        }
        let mut got = vec![0.0f32; v.len()];
        log_slice(&v, &mut got);
        for (i, (&x, &g)) in v.iter().zip(&got).enumerate() {
            let want = log(x);
            assert!(
                want.to_bits() == g.to_bits() || (want.is_nan() && g.is_nan()),
                "at {i}: log({x:e}) = {want:e}, twin {g:e}"
            );
        }
    }
}
