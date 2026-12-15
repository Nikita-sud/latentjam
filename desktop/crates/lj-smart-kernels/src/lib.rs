// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `lj-smart-kernels`: the vector kernels of SMART's hub pass, with plain twins.
//!
//! SMART (`lj-smart`) must give the phone's floats bit for bit, so a kernel here may only change
//! how many sums run at once, never how one sum runs: every dot product is one accumulator started
//! at `+0.0` that adds `row[d] · anchor[d]` for `d` ascending, the product and the addition each
//! rounded on its own (no fused multiply-add). The vector forms keep that: eight anchors (two
//! four-lane registers) are summed side by side, lane `l` holding anchor `l`'s sum only, so each
//! lane is the plain loop's float. IEEE 754 multiplication and addition give the same bits in a
//! vector lane as in a scalar register: on AArch64 both follow the same FPCR (flush-to-zero off,
//! as the systems leave it), on x86-64 both are SSE and follow the same MXCSR. The inputs SMART
//! passes are always finite (centred unit rows); a NaN's payload is the one thing not promised
//! (LLVM may swap a commutative operation's operands in the plain loop too).
//!
//! The vector code needs `unsafe` (intrinsics and raw loads), which `lj-smart` forbids; it lives
//! here, in two small modules ([`neon`] for every AArch64 target — macOS, Linux and Windows on Arm —
//! and `sse2` for x86-64), each function with its safety argument. The plain twins ([`plain`]) are
//! the reference; the tests compare every kernel with its twin bit for bit on random rows and on
//! rows built to expose a change of order (signed zeros, subnormals, magnitudes from 1e-30 to
//! 1e30), and they run on every target the CI builds. The vector code is picked at run time by
//! feature detection (NEON and SSE2 are part of their targets' base, so in practice always);
//! `LJ_SMART_NO_SIMD=1` forces the twins.
//!
//! Why a kernel at all: the release build is size-optimised and links with full LTO, whose
//! optimisation passes do not vectorise, so even plain loops written to vectorise stay scalar.

#![deny(unsafe_op_in_unsafe_fn)]
#![warn(missing_docs)]

use std::sync::OnceLock;

/// Anchors per transposed group: one group is two four-lane registers wide.
pub const LANES: usize = 8;

/// Whether the vector kernels run (detected once; `LJ_SMART_NO_SIMD` other than `0` turns them off).
pub fn vector_code() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        if std::env::var_os("LJ_SMART_NO_SIMD").is_some_and(|v| v != "0") {
            return false;
        }
        detected()
    })
}

#[cfg(target_arch = "aarch64")]
fn detected() -> bool {
    std::arch::is_aarch64_feature_detected!("neon")
}

#[cfg(target_arch = "x86_64")]
fn detected() -> bool {
    std::arch::is_x86_feature_detected!("sse2")
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
fn detected() -> bool {
    false
}

/// Lays `anchors` (each `dim` floats, end to end) out for [`anchor_dots_4`]: groups of [`LANES`]
/// anchors, each group `dim × LANES` floats with dimension `d` of the group's anchor `a` at
/// `d · LANES + a`; a last, short group is padded with zero anchors.
pub fn transpose_anchors(anchors: &[f32], dim: usize) -> Vec<f32> {
    if dim == 0 {
        return Vec::new();
    }
    let count = anchors.len() / dim;
    let groups = count.div_ceil(LANES);
    let mut out = vec![0f32; groups * dim * LANES];
    for a in 0..count {
        let group = &mut out[(a / LANES) * dim * LANES..(a / LANES + 1) * dim * LANES];
        for (d, &v) in anchors[a * dim..(a + 1) * dim].iter().enumerate() {
            group[d * LANES + a % LANES] = v;
        }
    }
    out
}

/// `out[r][a] = Σ_d rows[r][d] · anchor_a[d]` for four rows and the [`LANES`] anchors of one
/// transposed `group` ([`transpose_anchors`]): 32 sums, each from `+0.0`, `d` ascending.
///
/// # Panics
/// When a row is shorter than `dim` or the group shorter than `dim × LANES`.
pub fn anchor_dots_4(rows: [&[f32]; 4], group: &[f32], dim: usize) -> [[f32; LANES]; 4] {
    assert!(
        rows.iter().all(|r| r.len() >= dim) && group.len() >= dim * LANES,
        "a row or the anchor group is too short"
    );
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if vector_code() {
        // SAFETY: the lengths were checked above; the instructions were detected at run time.
        return unsafe { simd::anchor_dots_4(rows, group, dim) };
    }
    plain::anchor_dots_4(rows, group, dim)
}

/// [`anchor_dots_4`] for one row.
///
/// # Panics
/// When the row is shorter than `dim` or the group shorter than `dim × LANES`.
pub fn anchor_dots_1(row: &[f32], group: &[f32], dim: usize) -> [f32; LANES] {
    assert!(
        row.len() >= dim && group.len() >= dim * LANES,
        "the row or the anchor group is too short"
    );
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if vector_code() {
        // SAFETY: the lengths were checked above; the instructions were detected at run time.
        return unsafe { simd::anchor_dots_1(row, group, dim) };
    }
    plain::anchor_dots_1(row, group, dim)
}

/// The reference loops the vector kernels must equal.
pub mod plain {
    use super::LANES;

    /// [`super::anchor_dots_4`], one product and one addition at a time.
    pub fn anchor_dots_4(rows: [&[f32]; 4], group: &[f32], dim: usize) -> [[f32; LANES]; 4] {
        let mut acc = [[0f32; LANES]; 4];
        for d in 0..dim {
            for (r, row) in rows.iter().enumerate() {
                let x = row[d];
                for l in 0..LANES {
                    acc[r][l] += x * group[d * LANES + l];
                }
            }
        }
        acc
    }

    /// [`super::anchor_dots_1`], one product and one addition at a time.
    pub fn anchor_dots_1(row: &[f32], group: &[f32], dim: usize) -> [f32; LANES] {
        let mut acc = [0f32; LANES];
        for d in 0..dim {
            let x = row[d];
            for l in 0..LANES {
                acc[l] += x * group[d * LANES + l];
            }
        }
        acc
    }
}

/// NEON (every AArch64 target: macOS, Linux, Windows on Arm).
#[cfg(target_arch = "aarch64")]
mod simd {
    use super::LANES;
    use std::arch::aarch64::*;

    /// # Safety
    /// NEON must be available; every row must hold at least `dim` floats and `group` at least
    /// `dim × LANES`. Every load below reads `rows[r][d]` or `group[d · 8 .. d · 8 + 8]` for
    /// `d < dim`, inside those bounds.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn anchor_dots_4(
        rows: [&[f32]; 4],
        group: &[f32],
        dim: usize,
    ) -> [[f32; LANES]; 4] {
        let g = group.as_ptr();
        let (p0, p1, p2, p3) = (
            rows[0].as_ptr(),
            rows[1].as_ptr(),
            rows[2].as_ptr(),
            rows[3].as_ptr(),
        );
        let zero = vdupq_n_f32(0.0);
        let (mut a0, mut b0, mut a1, mut b1) = (zero, zero, zero, zero);
        let (mut a2, mut b2, mut a3, mut b3) = (zero, zero, zero, zero);
        for d in 0..dim {
            // SAFETY: d < dim, so d · 8 + 8 ≤ dim · 8 ≤ group.len(), and d < rows[r].len().
            let (lo, hi, x0, x1, x2, x3) = unsafe {
                (
                    vld1q_f32(g.add(d * LANES)),
                    vld1q_f32(g.add(d * LANES + 4)),
                    *p0.add(d),
                    *p1.add(d),
                    *p2.add(d),
                    *p3.add(d),
                )
            };
            // `acc + anchor · x`: a multiply, then an add (`vmulq_n_f32` scales each lane by the
            // row's value, the same product as `x · anchor`), never a fused FMLA.
            a0 = vaddq_f32(a0, vmulq_n_f32(lo, x0));
            b0 = vaddq_f32(b0, vmulq_n_f32(hi, x0));
            a1 = vaddq_f32(a1, vmulq_n_f32(lo, x1));
            b1 = vaddq_f32(b1, vmulq_n_f32(hi, x1));
            a2 = vaddq_f32(a2, vmulq_n_f32(lo, x2));
            b2 = vaddq_f32(b2, vmulq_n_f32(hi, x2));
            a3 = vaddq_f32(a3, vmulq_n_f32(lo, x3));
            b3 = vaddq_f32(b3, vmulq_n_f32(hi, x3));
        }
        let mut out = [[0f32; LANES]; 4];
        for (o, (a, b)) in out.iter_mut().zip([(a0, b0), (a1, b1), (a2, b2), (a3, b3)]) {
            // SAFETY: each store writes four floats into an eight-float array, at 0 and at 4.
            unsafe {
                vst1q_f32(o.as_mut_ptr(), a);
                vst1q_f32(o.as_mut_ptr().add(4), b);
            }
        }
        out
    }

    /// # Safety
    /// As [`anchor_dots_4`], for one row.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn anchor_dots_1(row: &[f32], group: &[f32], dim: usize) -> [f32; LANES] {
        let g = group.as_ptr();
        let p = row.as_ptr();
        let (mut a, mut b) = (vdupq_n_f32(0.0), vdupq_n_f32(0.0));
        for d in 0..dim {
            // SAFETY: d < dim ≤ row.len() and d · 8 + 8 ≤ group.len().
            let (lo, hi, x) = unsafe {
                (
                    vld1q_f32(g.add(d * LANES)),
                    vld1q_f32(g.add(d * LANES + 4)),
                    *p.add(d),
                )
            };
            a = vaddq_f32(a, vmulq_n_f32(lo, x));
            b = vaddq_f32(b, vmulq_n_f32(hi, x));
        }
        let mut out = [0f32; LANES];
        // SAFETY: two four-float stores into an eight-float array.
        unsafe {
            vst1q_f32(out.as_mut_ptr(), a);
            vst1q_f32(out.as_mut_ptr().add(4), b);
        }
        out
    }
}

/// SSE2 (every x86-64 processor; `MULPS` and `ADDPS` round each lane as `MULSS` and `ADDSS`).
#[cfg(target_arch = "x86_64")]
mod simd {
    use super::LANES;
    use std::arch::x86_64::*;

    /// # Safety
    /// SSE2 must be available; every row must hold at least `dim` floats and `group` at least
    /// `dim × LANES`. Every load below reads `rows[r][d]` or `group[d · 8 .. d · 8 + 8]` for
    /// `d < dim`, inside those bounds (unaligned loads).
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn anchor_dots_4(
        rows: [&[f32]; 4],
        group: &[f32],
        dim: usize,
    ) -> [[f32; LANES]; 4] {
        let g = group.as_ptr();
        let (p0, p1, p2, p3) = (
            rows[0].as_ptr(),
            rows[1].as_ptr(),
            rows[2].as_ptr(),
            rows[3].as_ptr(),
        );
        let zero = _mm_setzero_ps();
        let (mut a0, mut b0, mut a1, mut b1) = (zero, zero, zero, zero);
        let (mut a2, mut b2, mut a3, mut b3) = (zero, zero, zero, zero);
        for d in 0..dim {
            // SAFETY: d < dim, so d · 8 + 8 ≤ dim · 8 ≤ group.len(), and d < rows[r].len().
            let (lo, hi, x0, x1, x2, x3) = unsafe {
                (
                    _mm_loadu_ps(g.add(d * LANES)),
                    _mm_loadu_ps(g.add(d * LANES + 4)),
                    _mm_set1_ps(*p0.add(d)),
                    _mm_set1_ps(*p1.add(d)),
                    _mm_set1_ps(*p2.add(d)),
                    _mm_set1_ps(*p3.add(d)),
                )
            };
            // `acc + x · anchor`: the row's value times each anchor lane, then the add.
            a0 = _mm_add_ps(a0, _mm_mul_ps(x0, lo));
            b0 = _mm_add_ps(b0, _mm_mul_ps(x0, hi));
            a1 = _mm_add_ps(a1, _mm_mul_ps(x1, lo));
            b1 = _mm_add_ps(b1, _mm_mul_ps(x1, hi));
            a2 = _mm_add_ps(a2, _mm_mul_ps(x2, lo));
            b2 = _mm_add_ps(b2, _mm_mul_ps(x2, hi));
            a3 = _mm_add_ps(a3, _mm_mul_ps(x3, lo));
            b3 = _mm_add_ps(b3, _mm_mul_ps(x3, hi));
        }
        let mut out = [[0f32; LANES]; 4];
        for (o, (a, b)) in out.iter_mut().zip([(a0, b0), (a1, b1), (a2, b2), (a3, b3)]) {
            // SAFETY: each store writes four floats into an eight-float array, at 0 and at 4.
            unsafe {
                _mm_storeu_ps(o.as_mut_ptr(), a);
                _mm_storeu_ps(o.as_mut_ptr().add(4), b);
            }
        }
        out
    }

    /// # Safety
    /// As [`anchor_dots_4`], for one row.
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn anchor_dots_1(row: &[f32], group: &[f32], dim: usize) -> [f32; LANES] {
        let g = group.as_ptr();
        let p = row.as_ptr();
        let (mut a, mut b) = (_mm_setzero_ps(), _mm_setzero_ps());
        for d in 0..dim {
            // SAFETY: d < dim ≤ row.len() and d · 8 + 8 ≤ group.len().
            let (lo, hi, x) = unsafe {
                (
                    _mm_loadu_ps(g.add(d * LANES)),
                    _mm_loadu_ps(g.add(d * LANES + 4)),
                    _mm_set1_ps(*p.add(d)),
                )
            };
            a = _mm_add_ps(a, _mm_mul_ps(x, lo));
            b = _mm_add_ps(b, _mm_mul_ps(x, hi));
        }
        let mut out = [0f32; LANES];
        // SAFETY: two four-float stores into an eight-float array.
        unsafe {
            _mm_storeu_ps(out.as_mut_ptr(), a);
            _mm_storeu_ps(out.as_mut_ptr().add(4), b);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn unit(&mut self) -> f32 {
            (self.next() >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
        }

        /// Any finite magnitude from 1e-30 to 1e30, either sign; now and then a signed zero or a
        /// subnormal: sums of such values change with any change of order.
        fn wild(&mut self) -> f32 {
            match self.next() % 16 {
                0 => 0.0,
                1 => -0.0,
                2 => {
                    let s = f32::from_bits((self.next() % 0x7f_ffff) as u32 + 1);
                    if self.next().is_multiple_of(2) {
                        s
                    } else {
                        -s
                    }
                }
                _ => self.unit() * 10f32.powi((self.next() % 61) as i32 - 30),
            }
        }
    }

    fn bits(v: &[f32]) -> Vec<u32> {
        v.iter().map(|x| x.to_bits()).collect()
    }

    #[test]
    fn the_vector_kernels_give_the_plain_floats() {
        let mut rng = Rng(0x5eed_1234);
        for &dim in &[0usize, 1, 2, 3, 7, 16, 384, 960] {
            for wild in [false, true] {
                let mut value = || if wild { rng.wild() } else { rng.unit() };
                let anchors: Vec<f32> = (0..11 * dim).map(|_| value()).collect();
                let rows: Vec<f32> = (0..4 * dim + 3).map(|_| value()).collect();
                let groups = transpose_anchors(&anchors, dim);
                for g in 0..2 {
                    let group = if dim == 0 {
                        &[][..]
                    } else {
                        &groups[g * dim * LANES..(g + 1) * dim * LANES]
                    };
                    // Rows that start anywhere, not only at a multiple of four floats.
                    let quad: [&[f32]; 4] =
                        std::array::from_fn(|r| &rows[r * dim + (r % 3)..(r + 1) * dim + (r % 3)]);
                    let fast = anchor_dots_4(quad, group, dim);
                    let slow = plain::anchor_dots_4(quad, group, dim);
                    for r in 0..4 {
                        assert_eq!(bits(&fast[r]), bits(&slow[r]), "dim {dim} wild {wild}");
                    }
                    let one = &rows[1..dim + 1];
                    assert_eq!(
                        bits(&anchor_dots_1(one, group, dim)),
                        bits(&plain::anchor_dots_1(one, group, dim)),
                        "dim {dim} wild {wild}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_plain_kernel_sums_each_pair_in_dimension_order() {
        let mut rng = Rng(77);
        let dim = 33;
        let anchors: Vec<f32> = (0..8 * dim).map(|_| rng.wild()).collect();
        let row: Vec<f32> = (0..dim).map(|_| rng.wild()).collect();
        let groups = transpose_anchors(&anchors, dim);
        let got = plain::anchor_dots_1(&row, &groups, dim);
        for a in 0..8 {
            let mut sum = 0f32;
            for d in 0..dim {
                sum += row[d] * anchors[a * dim + d];
            }
            assert_eq!(sum.to_bits(), got[a].to_bits(), "anchor {a}");
        }
    }

    #[test]
    #[should_panic(expected = "too short")]
    fn a_short_group_is_refused() {
        anchor_dots_1(&[1.0; 4], &[0.0; 31], 4);
    }

    #[test]
    fn a_short_last_group_is_padded_with_zero_anchors() {
        let t = transpose_anchors(&[1.0, 2.0, 3.0, 4.0], 2);
        assert_eq!(t.len(), 2 * LANES);
        assert_eq!(&t[..2], &[1.0, 3.0]);
        assert_eq!(&t[LANES..LANES + 2], &[2.0, 4.0]);
        assert!(t[2..LANES].iter().all(|&x| x == 0.0));
    }
}
