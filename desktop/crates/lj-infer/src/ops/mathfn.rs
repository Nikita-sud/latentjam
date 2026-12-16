// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// `erf`, `logistic` and the softmax exponential follow ONNX Runtime's MLAS kernels (`erf.cpp`,
// `logistic.cpp`, `compute.cpp`): Copyright (c) Microsoft Corporation. All rights reserved.
// Licensed under the MIT License.
//
// `log` follows Eigen's `plog_impl_float` (`Eigen/src/Core/arch/Default/
// GenericPacketMathFunctions.h`): Copyright (C) 2007 Julien Pommier, Copyright (C) 2014 Pedro
// Gonnet, Copyright (C) 2009-2019 Gael Guennebaud; subject to the terms of the Mozilla Public
// License v. 2.0 (https://mozilla.org/MPL/2.0/). See PORTED-CODE.md.

//! Transcendental functions with the exact operation order of ONNX Runtime 1.26 on 64-bit Arm.
//!
//! Each function reproduces one published approximation step by step (MLAS for erf, logistic and
//! the softmax exponential; Eigen's Cephes-style `plog` for log), using `f32::mul_add` wherever
//! the reference uses a fused multiply-add, so the results are bit-identical on any machine.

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
    softmax_row_plain(row)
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

// ---- log (Eigen plog_impl_float) ----

/// [`log`] over a slice: `out[i] = log(x[i])`, four lanes at a time where NEON is present.
pub fn log_slice(x: &[f32], out: &mut [f32]) {
    let n = x.len().min(out.len());
    #[cfg_attr(not(target_arch = "aarch64"), allow(unused_mut))]
    let mut i = 0;
    #[cfg(target_arch = "aarch64")]
    if super::simd::features().neon {
        while i + 4 <= n {
            let (xs, os) = (&x[i..i + 4], &mut out[i..i + 4]);
            // SAFETY: NEON was detected at run time; four elements on each side.
            if !unsafe { log4_neon(xs, os) } {
                for (o, &v) in os.iter_mut().zip(xs) {
                    *o = log(v);
                }
            }
            i += 4;
        }
    }
    for (o, &v) in out[i..n].iter_mut().zip(&x[i..n]) {
        *o = log(v);
    }
}

/// Four lanes of [`log`] when all four are normal, positive and finite (the common case); false
/// (nothing written) otherwise, for the scalar path to handle.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn log4_neon(x: &[f32], out: &mut [f32]) -> bool {
    use std::arch::aarch64::*;
    assert!(x.len() >= 4 && out.len() >= 4);
    let v = vld1q_f32(x.as_ptr());
    let ok = vandq_u32(
        vcgeq_f32(v, vdupq_n_f32(f32::MIN_POSITIVE)),
        vcltq_f32(v, vdupq_n_f32(f32::INFINITY)),
    );
    if vminvq_u32(ok) == 0 {
        return false;
    }
    let bits = vreinterpretq_u32_f32(v);
    let mut e = vaddq_f32(
        vcvtq_f32_u32(vandq_u32(vshrq_n_u32::<23>(bits), vdupq_n_u32(0xff))),
        vdupq_n_f32(-126.0),
    );
    let mut m = vreinterpretq_f32_u32(vorrq_u32(
        vandq_u32(bits, vdupq_n_u32(!0x7f80_0000)),
        vdupq_n_u32(0.5f32.to_bits()),
    ));
    let mask = vcltq_f32(m, vdupq_n_f32(std::f32::consts::FRAC_1_SQRT_2));
    let tmp = vreinterpretq_f32_u32(vandq_u32(mask, vreinterpretq_u32_f32(m)));
    let one = vdupq_n_f32(1.0);
    m = vsubq_f32(m, one);
    e = vsubq_f32(
        e,
        vreinterpretq_f32_u32(vandq_u32(mask, vreinterpretq_u32_f32(one))),
    );
    m = vaddq_f32(m, tmp);
    let p = vfmaq_f32(one, vfmaq_f32(one, vdupq_n_f32(0.182_562_96), m), m);
    let p = vmulq_f32(m, p);
    let q = vfmaq_f32(vdupq_n_f32(0.599_232_5), vdupq_n_f32(0.049_616_247), m);
    let q = vfmaq_f32(vdupq_n_f32(1.5), q, m);
    let q = vfmaq_f32(one, q, m);
    let r = vdivq_f32(p, q);
    vst1q_f32(
        out.as_mut_ptr(),
        vfmaq_f32(r, e, vdupq_n_f32(std::f32::consts::LN_2)),
    );
    true
}

/// Natural logarithm, as Eigen's vectorised `plog` for `float`.
pub fn log(x: f32) -> f32 {
    if x == 0.0 {
        return f32::NEG_INFINITY;
    }
    if x.is_nan() || x < 0.0 {
        return f32::NAN;
    }
    if x == f32::INFINITY {
        return f32::INFINITY;
    }
    // frexp (generic): mantissa in [0.5, 1), exponent as float.
    let (norm, off) = if x < f32::MIN_POSITIVE {
        (x * 16_777_216.0, -126.0 - 24.0)
    } else {
        (x, -126.0f32)
    };
    let bits = norm.to_bits();
    let mut e = ((bits >> 23) & 0xff) as f32 + off;
    let mut m = f32::from_bits((bits & !0x7f80_0000) | 0.5f32.to_bits());
    let mask = m < std::f32::consts::FRAC_1_SQRT_2;
    let tmp = if mask { m } else { 0.0 };
    m -= 1.0;
    if mask {
        e -= 1.0;
    }
    m += tmp;
    // The Cephes coefficients 1.0000000190281063 and 1.0000000190281136 round to 1.0 in f32.
    let p = fma(fma(0.182_562_96, m, 1.0), m, 1.0);
    let p = m * p;
    let q = fma(fma(fma(0.049_616_247, m, 0.599_232_5), m, 1.5), m, 1.0);
    let r = p / q;
    fma(e, std::f32::consts::LN_2, r)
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
        assert_eq!(0.182_562_96f32, 0.18256296349849254f64 as f32);
        assert_eq!(1.0f32, 1.0000000190281063f64 as f32);
        assert_eq!(1.0f32, 1.0000000190281136f64 as f32);
        assert_eq!(1.5f32, 1.4999999999999927f64 as f32);
        assert_eq!(0.049_616_247f32, 0.049616247954120038f64 as f32);
        assert_eq!(0.599_232_5f32, 0.59923249590823520f64 as f32);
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
                assert_eq!(bits(&b), bits(&c), "n {n} case {case}");
            }
        }
    }
}

#[cfg(test)]
mod log_tests {
    use super::*;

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
