// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Requantisation of a row of int32 accumulators to uint8:
//! `y[j] = clamp(round_half_even((float((acc[j] + add[j]) * mul) * scale[j] + bias[j]) * inverse) + zp, 0, 255)`
//! with every float step rounded on its own (no fused multiply-add), the conversion saturating and
//! NaN going to 0, as the NEON conversion ORT and the app's C++ operator use. QLinearConv calls it
//! with `mul = 1`, `bias = 0`, `inverse = 1` (both exact no-ops); Q4Conv1x1 with KleidiAI's steps.

use super::simd::features;

/// Parameters shared by a row.
#[derive(Clone, Copy)]
pub(crate) struct Requant<'a> {
    pub add: &'a [i32],
    pub mul: i32,
    pub scale: &'a [f32],
    pub bias: &'a [f32],
    pub inverse: f32,
    pub zp: i32,
}

#[inline(always)]
pub(crate) fn one(
    acc: i32,
    add: i32,
    mul: i32,
    scale: f32,
    bias: f32,
    inverse: f32,
    zp: i32,
) -> u8 {
    let t = acc.wrapping_add(add).wrapping_mul(mul);
    let v = ((t as f32 * scale + bias) * inverse).round_ties_even() as i32;
    v.saturating_add(zp).clamp(0, 255) as u8
}

/// The portable twin.
pub(crate) fn row_plain(acc: &[i32], p: &Requant, dst: &mut [u8]) {
    let n = dst.len();
    let (acc, add, scale, bias) = (&acc[..n], &p.add[..n], &p.scale[..n], &p.bias[..n]);
    for j in 0..n {
        dst[j] = one(acc[j], add[j], p.mul, scale[j], bias[j], p.inverse, p.zp);
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn row_neon(acc: &[i32], p: &Requant, dst: &mut [u8]) {
    use std::arch::aarch64::*;
    let n = dst.len();
    assert!(acc.len() >= n && p.add.len() >= n && p.scale.len() >= n && p.bias.len() >= n);
    let vm = vdupq_n_s32(p.mul);
    let vi = vdupq_n_f32(p.inverse);
    let vz = vdupq_n_s32(p.zp);
    let mut j = 0;
    while j + 8 <= n {
        let mut q = [vdupq_n_s32(0); 2];
        for (h, qh) in q.iter_mut().enumerate() {
            let o = j + 4 * h;
            let t = vmulq_s32(
                vaddq_s32(
                    vld1q_s32(acc.as_ptr().add(o)),
                    vld1q_s32(p.add.as_ptr().add(o)),
                ),
                vm,
            );
            let f = vaddq_f32(
                vmulq_f32(vcvtq_f32_s32(t), vld1q_f32(p.scale.as_ptr().add(o))),
                vld1q_f32(p.bias.as_ptr().add(o)),
            );
            *qh = vqaddq_s32(vcvtnq_s32_f32(vmulq_f32(f, vi)), vz);
        }
        let h16 = vcombine_u16(vqmovun_s32(q[0]), vqmovun_s32(q[1]));
        vst1_u8(dst.as_mut_ptr().add(j), vqmovn_u16(h16));
        j += 8;
    }
    for jj in j..n {
        dst[jj] = one(
            acc[jj],
            p.add[jj],
            p.mul,
            p.scale[jj],
            p.bias[jj],
            p.inverse,
            p.zp,
        );
    }
}

/// Whether the x86 kernels can requantise with these parameters: they need a uint8 zero point
/// (see [`x86_eight`]); any other goes to the plain code.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
pub(crate) fn x86_ok(p: &Requant) -> bool {
    (0..=255).contains(&p.zp)
}

/// The constants of [`x86_eight`] for one set of parameters.
#[cfg(any(target_arch = "x86_64", test))]
pub(crate) struct X86Consts<V: super::x86::Simd> {
    mul: V::I,
    inverse: V::F,
    zp: V::I,
    lo: V::F,
    hi: V::F,
    zero: V::F,
}

#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
pub(crate) unsafe fn x86_consts<V: super::x86::Simd>(p: &Requant) -> X86Consts<V> {
    X86Consts {
        mul: V::set1_i32(p.mul),
        inverse: V::set1_f(p.inverse),
        zp: V::set1_i32(p.zp),
        lo: V::set1_f(-512.0),
        hi: V::set1_f(512.0),
        zero: V::zero_f(),
    }
}

/// Eight lanes of [`one`] up to the final clamp, on x86. Per lane:
/// * `t = mullo_i32(add_i32(acc, add), mul)`: the wrapping `(acc + add) * mul`;
/// * `x = mul_f(add_f(mul_f(cvt_i32_f(t), scale), bias), inverse)`: `t as f32` (nearest even),
///   then three IEEE operations each rounded on its own, in the plain order;
/// * the plain code then takes `x.round_ties_even() as i32` (NaN gives 0, the ends saturate),
///   adds `zp` saturating and clamps to [0, 255]. With `0 <= zp <= 255` ([`x86_ok`]) any `x`
///   at or beyond ±512 gives the same byte as ±512 itself (0 or 255), and rounding to an integer
///   commutes with clamping to integer bounds, so the lane computes
///   `x' = min_f(max_f(x, -512), 512)` (`max_f(x, lo)` = `if x > lo { x } else { lo }`,
///   `min_f(x, hi)` = `if x < hi { x } else { hi }`) and then puts +0 in the NaN lanes
///   (`blendv_f` on `cmpunord_f(x, x)`; the clamp alone would have given -512 there): the plain
///   NaN-to-0;
/// * `cvt_f_i32(x')`: round half to even of a value in [-512, 512], no overflow; `+ zp` gives a
///   value in [-512, 767] whose clamp to [0, 255] [`x86_bytes16`] does with two saturating packs.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
pub(crate) unsafe fn x86_eight<V: super::x86::Simd>(
    acc: V::I,
    add: *const i32,
    scale: *const f32,
    bias: *const f32,
    c: &X86Consts<V>,
) -> V::I {
    let t = V::mullo_i32(V::add_i32(acc, V::loadu_i(add.cast())), c.mul);
    let f = V::add_f(
        V::mul_f(V::cvt_i32_f(t), V::loadu_f(scale)),
        V::loadu_f(bias),
    );
    let x = V::mul_f(f, c.inverse);
    let xc = V::min_f(V::max_f(x, c.lo), c.hi);
    let xc = V::blendv_f(xc, c.zero, V::cmpunord_f(x, x));
    V::add_i32(V::cvt_f_i32(xc), c.zp)
}

/// Stores 16 values in [-512, 767] (lanes 0..7 in `a`, 8..15 in `b`) as bytes clamped to
/// [0, 255]: `packus_i32` clamps to [0, 65535] per 128-bit half (giving `[a0..a3, b0..b3 |
/// a4..a7, b4..b7]`; here the values become [0, 767]), `permute4x64::<0b11_01_10_00>` restores the
/// order, `packus_i16_h` reads signed 16-bit lanes and clamps to [0, 255]. On this input range the
/// two clamps together are the clamp to [0, 255] (a value above 32767 would read as negative in
/// the second pack, which is why the range matters).
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
pub(crate) unsafe fn x86_bytes16<V: super::x86::Simd>(dst: *mut u8, a: V::I, b: V::I) {
    let w = V::permute4x64::<0b11_01_10_00>(V::packus_i32(a, b));
    V::storeu_h(dst, V::packus_i16_h(V::lo_i(w), V::hi_i(w)));
}

/// [`row_plain`] on x86, 16 values at a time with [`x86_eight`], the tail by [`one`].
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn row_x86<V: super::x86::Simd>(acc: &[i32], p: &Requant, dst: &mut [u8]) {
    let n = dst.len();
    assert!(acc.len() >= n && p.add.len() >= n && p.scale.len() >= n && p.bias.len() >= n);
    assert!(x86_ok(p));
    let c = x86_consts::<V>(p);
    let mut j = 0;
    while j + 16 <= n {
        // (a macro, not a closure: a closure would not inherit the CPU features)
        macro_rules! e {
            ($o:expr) => {
                x86_eight::<V>(
                    V::loadu_i(acc.as_ptr().add($o).cast()),
                    p.add.as_ptr().add($o),
                    p.scale.as_ptr().add($o),
                    p.bias.as_ptr().add($o),
                    &c,
                )
            };
        }
        x86_bytes16::<V>(dst.as_mut_ptr().add(j), e!(j), e!(j + 8));
        j += 16;
    }
    for jj in j..n {
        dst[jj] = one(
            acc[jj],
            p.add[jj],
            p.mul,
            p.scale[jj],
            p.bias[jj],
            p.inverse,
            p.zp,
        );
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn row_avx2(acc: &[i32], p: &Requant, dst: &mut [u8]) {
    row_x86::<super::x86::Avx2>(acc, p, dst)
}

/// Requantises one row.
pub(crate) fn row(acc: &[i32], p: &Requant, dst: &mut [u8]) {
    #[cfg(target_arch = "aarch64")]
    if features().neon {
        // SAFETY: NEON was detected at run time; lengths are asserted inside.
        unsafe { row_neon(acc, p, dst) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if features().avx2 && x86_ok(p) {
        // SAFETY: AVX2 was detected at run time; lengths are asserted inside.
        unsafe { row_avx2(acc, p, dst) };
        return;
    }
    #[cfg(target_arch = "arm")]
    if features().neon && super::neon32::requant_ok(p) {
        // SAFETY: NEON was detected at run time; lengths are asserted inside.
        unsafe { super::neon32::requant_row(acc, p, dst) };
        return;
    }
    let _ = features;
    row_plain(acc, p, dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The x86 requantisation on the lane model (every machine) and on the hardware (x86-64 with
    /// AVX2) against the plain row: wrapping sums and products at the i32 ends, scales, biases and
    /// inverses at NaN, ±inf, ±0, subnormals and huge values, results at and around ±512 and the
    /// i32 range, exact halves, zero points 0, 1, 120 and 255, and lengths with tails.
    #[test]
    fn x86_twin_matches_plain() {
        use crate::ops::x86::Emu;
        let mut s = 4242u32;
        let mut rnd = || {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            s
        };
        let n = 211;
        let fedge = [
            f32::NAN,
            -f32::NAN,
            f32::INFINITY,
            -f32::INFINITY,
            0.0,
            -0.0,
            1e-42,
            1e30,
            -1e30,
            0.5,
            -0.5,
        ];
        let iedge = [
            i32::MIN,
            i32::MAX,
            0,
            -1,
            1,
            511,
            512,
            513,
            -512,
            -513,
            255,
            256,
        ];
        for case in 0..8 {
            let acc: Vec<i32> = (0..n)
                .map(|i| {
                    if i % 5 == 0 {
                        iedge[i % iedge.len()]
                    } else {
                        (rnd() as i32) >> (case * 3)
                    }
                })
                .collect();
            let add: Vec<i32> = (0..n)
                .map(|i| {
                    if i % 7 == 0 {
                        iedge[(i / 7) % iedge.len()]
                    } else {
                        (rnd() as i32) >> 14
                    }
                })
                .collect();
            let scale: Vec<f32> = (0..n)
                .map(|i| {
                    if case >= 6 && i % 3 == 0 {
                        fedge[i % fedge.len()]
                    } else {
                        (rnd() % 1000) as f32 * 1e-5 * if case % 2 == 0 { 1.0 } else { 1e3 }
                    }
                })
                .collect();
            let bias: Vec<f32> = (0..n)
                .map(|i| {
                    if case == 7 && i % 4 == 1 {
                        fedge[(i / 4) % fedge.len()]
                    } else {
                        ((rnd() % 2001) as f32 - 1000.0) * 0.25
                    }
                })
                .collect();
            for (mul, inverse, zp) in [
                (1, 1.0f32, 0),
                (16, 0.37, 120),
                (1, 3.0, 255),
                (-3, 1.0, 1),
                (i32::MIN, 1e-9, 128),
                (1, f32::NAN, 7),
                (1, -0.0, 200),
                (1, f32::INFINITY, 9),
            ] {
                let p = Requant {
                    add: &add,
                    mul,
                    scale: &scale,
                    bias: &bias,
                    inverse,
                    zp,
                };
                for len in [0usize, 15, 16, 17, 33, n] {
                    let mut want = vec![0u8; len];
                    row_plain(&acc, &p, &mut want);
                    let mut got = vec![0u8; len];
                    // SAFETY: the lane model touches only the slices, sized as asserted inside.
                    unsafe { row_x86::<Emu>(&acc, &p, &mut got) };
                    assert_eq!(
                        want, got,
                        "model case {case} mul {mul} inv {inverse} len {len}"
                    );
                    #[cfg(target_arch = "x86_64")]
                    if features().avx2 {
                        let mut h = vec![0u8; len];
                        // SAFETY: AVX2 was detected; slices sized as asserted inside.
                        unsafe { row_avx2(&acc, &p, &mut h) };
                        assert_eq!(
                            want, h,
                            "avx2 case {case} mul {mul} inv {inverse} len {len}"
                        );
                    }
                }
            }
        }
        // values whose result is exactly at, just inside and just outside the ±512 clamp, and
        // exact halves on both sides of zero
        let xs: Vec<f32> = [
            511.5f32, 512.0, 512.5, 513.0, -511.5, -512.0, -512.5, -513.0, 0.5, 1.5, 2.5, -0.5,
            -1.5, -2.5, 254.5, 255.5,
        ]
        .to_vec();
        let ones = vec![1i32; 16];
        let zeros = vec![0i32; 16];
        let zb = vec![0.0f32; 16];
        for zp in [0, 1, 127, 254, 255] {
            let p = Requant {
                add: &zeros,
                mul: 1,
                scale: &xs,
                bias: &zb,
                inverse: 1.0,
                zp,
            };
            let mut want = [0u8; 16];
            row_plain(&ones, &p, &mut want);
            let mut got = [0u8; 16];
            // SAFETY: the lane model touches only the slices.
            unsafe { row_x86::<Emu>(&ones, &p, &mut got) };
            assert_eq!(want, got, "model zp {zp}");
            #[cfg(target_arch = "x86_64")]
            if features().avx2 {
                let mut h = [0u8; 16];
                // SAFETY: AVX2 was detected; slices sized as asserted inside.
                unsafe { row_avx2(&ones, &p, &mut h) };
                assert_eq!(want, h, "avx2 zp {zp}");
            }
        }
    }

    #[test]
    fn simd_twin_matches_plain() {
        let mut s = 99u32;
        let mut rnd = || {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            s
        };
        let n = 203;
        for case in 0..6 {
            let acc: Vec<i32> = (0..n).map(|_| (rnd() as i32) >> (case * 4)).collect();
            let add: Vec<i32> = (0..n).map(|_| (rnd() as i32) >> 12).collect();
            let mut scale: Vec<f32> = (0..n).map(|_| (rnd() % 1000) as f32 * 1e-5).collect();
            let bias: Vec<f32> = (0..n)
                .map(|_| ((rnd() % 2001) as f32 - 1000.0) * 0.01)
                .collect();
            if case == 5 {
                scale[0] = f32::NAN;
                scale[1] = f32::INFINITY;
                scale[2] = -f32::INFINITY;
                scale[3] = 1e30;
                scale[4] = -1e30;
            }
            for (mul, inverse, zp) in [(1, 1.0f32, 0), (16, 0.37, 120), (1, 3.0, 255)] {
                let p = Requant {
                    add: &add,
                    mul,
                    scale: &scale,
                    bias: &bias,
                    inverse,
                    zp,
                };
                let mut a = vec![0u8; n];
                let mut b = vec![0u8; n];
                row_plain(&acc, &p, &mut a);
                row(&acc, &p, &mut b);
                assert_eq!(a, b, "case {case} mul {mul}");
            }
        }
        // half-way values round to even
        let p = Requant {
            add: &[0; 4],
            mul: 1,
            scale: &[0.5; 4],
            bias: &[0.0; 4],
            inverse: 1.0,
            zp: 0,
        };
        let mut d = [0u8; 4];
        row_plain(&[1, 3, 5, 7], &p, &mut d);
        assert_eq!(d, [0, 2, 2, 4]);
    }
}
