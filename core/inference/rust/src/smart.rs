// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! ARM64 mobile variant of Desktop lj-smart-kernels' centre_halves and row
//! scans. Transpose four packed halves before widening, keeping each dot in
//! a separate lane. This removes the intermediate float matrix. The order
//! of operations is the same as ScaledRows and RecomputedCentredRows.
use super::{guarded, WIDTH};
use std::{arch::aarch64::*, slice};

/// # Safety
/// For the duration of the call, rows must contain count pointers to WIDTH
/// readable native-endian binary16 values each. scales holds two floats per
/// row (raw and centred), query and optional mean each hold WIDTH floats.
/// out must not alias any input and must hold count initialized, writable floats.
/// All buffers are borrowed from the JNI bridge. Nothing escapes this call.
#[no_mangle]
pub unsafe extern "C" fn lj_smart_half_dots(
    rows: *const *const u16,
    scales: *const f32,
    query: *const f32,
    mean: *const f32,
    out: *mut f32,
    count: usize,
) -> bool {
    if !(1..=256).contains(&count)
        || rows.is_null()
        || scales.is_null()
        || query.is_null()
        || out.is_null()
    {
        return false;
    }
    guarded(|| {
        // SAFETY: the bridge checked bounds, alignment and direct buffer lifetimes.
        unsafe {
            let rows = slice::from_raw_parts(rows, count);
            if rows.iter().any(|r| r.is_null()) {
                return false;
            }
            let scales = slice::from_raw_parts(scales.cast::<[f32; 2]>(), count);
            let out = slice::from_raw_parts_mut(out, count);
            if mean.is_null() {
                scan::<false>(rows, scales, query, mean, out);
            } else {
                scan::<true>(rows, scales, query, mean, out);
            }
        }
        true
    })
}

#[inline]
unsafe fn widen(bits: uint16x4_t) -> float32x4_t {
    let value;
    // Baseline ARM64 NEON conversion. No optional half-arithmetic extension required.
    unsafe {
        std::arch::asm!("fcvtl {val:v}.4s, {src:v}.4h",
            val = out(vreg) value, src = in(vreg) bits,
            options(pure, nomem, nostack, preserves_flags));
    }
    value
}

// SAFETY: as for lj_smart_half_dots. A tail repeats the last valid row in
// unused lanes and publishes only real results. No FMA or horizontal sums.
unsafe fn scan<const CENTRED: bool>(
    rows: &[*const u16],
    scales: &[[f32; 2]],
    query: *const f32,
    mean: *const f32,
    out: &mut [f32],
) {
    const { assert!(WIDTH.is_multiple_of(4)) };
    for (base, dst) in out.chunks_mut(4).enumerate() {
        let at = [0, 1, 2, 3].map(|i| (4 * base + i).min(rows.len() - 1));
        let r = at.map(|i| rows[i]);
        unsafe {
            let raw = vld1q_f32(at.map(|i| scales[i][0]).as_ptr());
            let centre = vld1q_f32(at.map(|i| scales[i][1]).as_ptr());
            let mut sum = vdupq_n_f32(0.);
            for d in (0..WIDTH).step_by(4) {
                let [a, b, c, e] = r.map(|row| vld1_u16(row.add(d)));
                let ac = vzip1_u16(a, c);
                let be = vzip1_u16(b, e);
                let ac2 = vzip2_u16(a, c);
                let be2 = vzip2_u16(b, e);
                let cols = [
                    vzip1_u16(ac, be),
                    vzip2_u16(ac, be),
                    vzip1_u16(ac2, be2),
                    vzip2_u16(ac2, be2),
                ];
                for (k, bits) in cols.into_iter().enumerate() {
                    let mut x = vmulq_f32(widen(bits), raw);
                    if CENTRED {
                        x = vmulq_f32(vsubq_f32(x, vdupq_n_f32(*mean.add(d + k))), centre);
                    }
                    sum = vaddq_f32(sum, vmulq_n_f32(x, *query.add(d + k)));
                }
            }
            let mut result = [0.; 4];
            vst1q_f32(result.as_mut_ptr(), sum);
            dst.copy_from_slice(&result[..dst.len()]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Independent scalar decode, including signed zero and subnormals.
    fn half(h: u16) -> f32 {
        let e = i32::from((h >> 10) & 31);
        let m = f32::from(h & 1023);
        let magnitude = if e == 0 {
            m * 2f32.powi(-24)
        } else {
            (m + 1024.) * 2f32.powi(e - 25)
        };
        if h & 0x8000 != 0 {
            -magnitude
        } else {
            magnitude
        }
    }

    #[test]
    fn every_finite_half_and_ragged_scans() {
        let data: Vec<u16> = (0..256 * WIDTH)
            .map(|i| {
                let bits = (i * 17113) as u16;
                if bits & 0x7c00 == 0x7c00 {
                    bits & 0x83ff
                } else {
                    bits
                }
            })
            .collect();
        let rows: Vec<_> = data
            .as_chunks::<WIDTH>()
            .0
            .iter()
            .map(|row| row.as_ptr())
            .collect();
        let scales: Vec<_> = (0..256)
            .map(|i| [1. / (i + 1) as f32, (i + 3) as f32 / 7.])
            .collect();
        let mean = std::array::from_fn::<_, WIDTH, _>(|d| (d as f32 - 130.) / 17.);
        let query = std::array::from_fn::<_, WIDTH, _>(|d| ((d * 31 % 73) as f32 - 39.) / 51.);
        for centred in [true, false] {
            for count in [1, 2, 3, 4, 5, 63, 125, 254, 255, 256] {
                let mut out = [f32::NAN; 257];
                let m = if centred {
                    mean.as_ptr()
                } else {
                    std::ptr::null()
                };
                assert!(unsafe {
                    lj_smart_half_dots(
                        rows.as_ptr(),
                        scales.as_ptr().cast(),
                        query.as_ptr(),
                        m,
                        out.as_mut_ptr(),
                        count,
                    )
                });
                assert!(out[count].is_nan());
                for i in 0..count {
                    let mut dot = 0f32;
                    for d in 0..WIDTH {
                        let mut v = half(data[i * WIDTH + d]) * scales[i][0];
                        if centred {
                            v = (v - mean[d]) * scales[i][1];
                        }
                        dot += v * query[d];
                    }
                    assert_eq!(out[i].to_bits(), dot.to_bits(), "row {i}");
                }
            }
        }
    }
}
