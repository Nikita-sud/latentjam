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

/// Requantises one row.
pub(crate) fn row(acc: &[i32], p: &Requant, dst: &mut [u8]) {
    #[cfg(target_arch = "aarch64")]
    if features().neon {
        // SAFETY: NEON was detected at run time; lengths are asserted inside.
        unsafe { row_neon(acc, p, dst) };
        return;
    }
    let _ = features;
    row_plain(acc, p, dst)
}

#[cfg(test)]
mod tests {
    use super::*;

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
