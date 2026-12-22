// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `lj-smart-kernels`: the vector kernels of SMART's hub pass, centred scans and region clustering,
//! with plain twins.
//!
//! SMART (`lj-smart`) must give the phone's floats bit for bit, so a kernel here may only change
//! how many sums run at once, never how one sum runs: every dot product is one accumulator started
//! at `+0.0` that adds `row[d] · anchor[d]` for `d` ascending, the product and the addition each
//! rounded on its own (no fused multiply-add, except where the product is exact: the `f64` sums of
//! [`wide_dots`] multiply two widened `f32`s). The vector forms keep that: eight anchors (two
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

/// Whether the half-to-float conversion runs as a vector instruction (`FCVTL` on AArch64, F16C's
/// `VCVTPH2PS` on x86-64, detected once).
fn vector_halves() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| vector_code() && halves_detected())
}

#[cfg(target_arch = "aarch64")]
fn halves_detected() -> bool {
    true
}

#[cfg(target_arch = "x86_64")]
fn halves_detected() -> bool {
    std::arch::is_x86_feature_detected!("f16c") && std::arch::is_x86_feature_detected!("avx")
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
fn halves_detected() -> bool {
    false
}

/// One stored row centred (SMART's `CentredRows`, recomputed):
/// `out[d] = ((widen(halves[d]) · raw_scale) − mean[d]) · centred_scale`, each operation rounded on
/// its own, where `widen` is the exact half-to-float conversion ([`plain::half_to_float`]).
///
/// The vector forms do the same three operations per lane. The conversion is exact either way;
/// the one value it may write differently is a signalling NaN, which the instructions return
/// quieted where the plain conversion keeps it signalling, and the multiplication by
/// `raw_scale` that follows quiets it in both (an IEEE operation on a signalling NaN returns it
/// quieted, payload kept), so the outputs are the same bits for every half. (Stored rows are
/// finite anyway.)
///
/// # Panics
/// When `halves`, `mean` or `out` differ in length.
pub fn centre_halves(
    halves: &[u16],
    raw_scale: f32,
    mean: &[f32],
    centred_scale: f32,
    out: &mut [f32],
) {
    assert!(
        halves.len() == out.len() && mean.len() == out.len(),
        "the row, the mean and the output differ in length"
    );
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if vector_halves() {
        // SAFETY: the lengths were checked above; the instructions were detected at run time.
        unsafe { simd::centre_halves(halves, raw_scale, mean, centred_scale, out) };
        return;
    }
    plain::centre_halves(halves, raw_scale, mean, centred_scale, out);
}

/// [`centre_halves`] for a row stored as floats:
/// `out[d] = ((values[d] · raw_scale) − mean[d]) · centred_scale`.
///
/// # Panics
/// When `values`, `mean` or `out` differ in length.
pub fn centre_floats(
    values: &[f32],
    raw_scale: f32,
    mean: &[f32],
    centred_scale: f32,
    out: &mut [f32],
) {
    assert!(
        values.len() == out.len() && mean.len() == out.len(),
        "the row, the mean and the output differ in length"
    );
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if vector_code() {
        // SAFETY: the lengths were checked above; the instructions were detected at run time.
        unsafe { simd::centre_floats(values, raw_scale, mean, centred_scale, out) };
        return;
    }
    plain::centre_floats(values, raw_scale, mean, centred_scale, out);
}

/// `sum[d] += row[d]`.
///
/// # Panics
/// When the two differ in length.
pub fn add_assign(sum: &mut [f32], row: &[f32]) {
    assert_eq!(sum.len(), row.len(), "the sum and the row differ in length");
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if vector_code() {
        // SAFETY: the lengths were checked above; the instructions were detected at run time.
        unsafe { simd::add_assign(sum, row) };
        return;
    }
    plain::add_assign(sum, row);
}

/// Whether every value is at most `floor` (a NaN is not).
pub fn none_above(values: &[f32; LANES], floor: f32) -> bool {
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if vector_code() {
        // SAFETY: the instructions were detected at run time.
        return unsafe { simd::none_above(values, floor) };
    }
    plain::none_above(values, floor)
}

/// `(s0 + s1) + (s2 + s3)` and the products left over.
#[inline(always)]
fn finish_four_sums(s: [f32; 4], row: &[f32], other: &[f32]) -> f32 {
    let mut sum = (s[0] + s[1]) + (s[2] + s[3]);
    for (&a, &b) in row.iter().zip(other) {
        sum += a * b;
    }
    sum
}

/// The order [`interleave_4`] puts a row's values in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// `0, 1, 2, ..`: for a sum over ascending `d`.
    Ascending,
    /// `0, 4, 8, .., 1, 5, 9, .., 2, .., 3, ..`, then the last `dim % 4` ascending: for four sums,
    /// one for each `d % 4`, and a tail.
    ByFours,
}

/// Lays four rows side by side: the row `r`'s value at the place `p` of `order` goes to
/// `out[p · width + at + r]`; the rest of `out` is left alone.
///
/// # Panics
/// When a row is not `dim` long, `at + 4 > width`, or `out` is shorter than `dim × width`.
pub fn interleave_4(rows: [&[f32]; 4], order: Order, out: &mut [f32], width: usize, at: usize) {
    let dim = rows[0].len();
    // Checked: a wrapped sum or product would let the stores leave `out`.
    let fits = at.checked_add(4).is_some_and(|end| end <= width)
        && dim.checked_mul(width).is_some_and(|len| out.len() >= len);
    assert!(
        rows.iter().all(|r| r.len() == dim) && fits,
        "the rows differ in length or the output is too short"
    );
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if vector_code() {
        // SAFETY: the lengths were checked above; the instructions were detected at run time.
        unsafe { simd::interleave_4(rows, order, out, width, at) };
        return;
    }
    plain::interleave_4(rows, order, out, width, at);
}

/// `acc[r][a] += Σ_p f64(rows[p · 4 + r]) · f64(anchors[p · 8 + a])`, `p` ascending: 32 running
/// `f64` sums of four interleaved rows and [`LANES`] interleaved anchors.
///
/// A product of two widened `f32`s is exact in `f64` (24 + 24 bits of 53, and no exponent of it
/// leaves the range), so a fused multiply-add rounds once where the plain loop's addition rounds
/// once: the same bits. NEON uses it.
///
/// # Panics
/// Unless `rows` holds four floats and `anchors` eight for each place.
pub fn wide_dots(acc: &mut [[f64; LANES]; 4], rows: &[f32], anchors: &[f32]) {
    assert!(
        rows.len().is_multiple_of(4) && anchors.len() == rows.len() * 2,
        "the rows and the anchors differ in length"
    );
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if vector_code() {
        // SAFETY: the lengths were checked above; the instructions were detected at run time.
        unsafe { simd::wide_dots(acc, rows, anchors) };
        return;
    }
    plain::wide_dots(acc, rows, anchors);
}

/// `Σ_d row[d] · others[o][d]` for eight rows as they lie in memory: each one sum from `+0.0`,
/// `d` ascending.
///
/// # Panics
/// When the rows differ in length.
pub fn row_dots_8(row: &[f32], others: [&[f32]; LANES]) -> [f32; LANES] {
    assert!(
        others.iter().all(|o| o.len() == row.len()),
        "the rows differ in length"
    );
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if vector_code() {
        // SAFETY: the lengths were checked above; the instructions were detected at run time.
        return unsafe { simd::row_dots_8(row, others) };
    }
    plain::row_dots_8(row, others)
}

/// The dots of one row with eight others as the k-means takes them: four sums from `+0.0`, one for
/// each `d % 4`, added as `(s0 + s1) + (s2 + s3)`, then the last `dim % 4` products one by one.
///
/// # Panics
/// When the rows differ in length.
pub fn four_sum_dots_8(row: &[f32], others: [&[f32]; LANES]) -> [f32; LANES] {
    assert!(
        others.iter().all(|o| o.len() == row.len()),
        "the rows differ in length"
    );
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if vector_code() {
        // SAFETY: the lengths were checked above; the instructions were detected at run time.
        return unsafe { simd::four_sum_dots_8(row, others) };
    }
    plain::four_sum_dots_8(row, others)
}

/// The reference loops the vector kernels must equal.
pub mod plain {
    use super::{Order, LANES};

    /// [`super::add_assign`], one value at a time.
    pub fn add_assign(sum: &mut [f32], row: &[f32]) {
        for (s, &v) in sum.iter_mut().zip(row) {
            *s += v;
        }
    }

    /// [`super::none_above`], one value at a time.
    pub fn none_above(values: &[f32; LANES], floor: f32) -> bool {
        values.iter().all(|&v| v <= floor)
    }

    /// The place of dimension `d` in `order`.
    pub(super) fn place(order: Order, d: usize, dim: usize) -> usize {
        let fours = dim / 4;
        match order {
            Order::ByFours if d < fours * 4 => d % 4 * fours + d / 4,
            _ => d,
        }
    }

    /// [`super::interleave_4`], one value at a time.
    pub fn interleave_4(rows: [&[f32]; 4], order: Order, out: &mut [f32], width: usize, at: usize) {
        for (r, row) in rows.iter().enumerate() {
            for (d, &v) in row.iter().enumerate() {
                out[place(order, d, row.len()) * width + at + r] = v;
            }
        }
    }

    /// [`super::wide_dots`], one product and one addition at a time.
    pub fn wide_dots(acc: &mut [[f64; LANES]; 4], rows: &[f32], anchors: &[f32]) {
        for (four, eight) in rows
            .as_chunks::<4>()
            .0
            .iter()
            .zip(anchors.as_chunks::<LANES>().0)
        {
            for (acc, &x) in acc.iter_mut().zip(four) {
                for (sum, &a) in acc.iter_mut().zip(eight) {
                    *sum += f64::from(x) * f64::from(a);
                }
            }
        }
    }

    /// [`super::row_dots_8`], one product and one addition at a time.
    pub fn row_dots_8(row: &[f32], others: [&[f32]; LANES]) -> [f32; LANES] {
        others.map(|other| {
            let mut sum = 0f32;
            for (&a, &b) in row.iter().zip(other) {
                sum += a * b;
            }
            sum
        })
    }

    /// [`super::four_sum_dots_8`], one product and one addition at a time.
    pub fn four_sum_dots_8(row: &[f32], others: [&[f32]; LANES]) -> [f32; LANES] {
        others.map(|other| {
            let mut s = [0f32; 4];
            let fours = row.len() & !3;
            for d in 0..fours {
                s[d % 4] += row[d] * other[d];
            }
            super::finish_four_sums(s, &row[fours..], &other[fours..])
        })
    }

    /// The float `half` (IEEE binary16) represents, exactly: SMART's `half::to_float`.
    pub fn half_to_float(half: u16) -> f32 {
        let h = u32::from(half);
        let sign = (h & 0x8000) << 16;
        let exponent = (h >> 10) & 0x1f;
        let mantissa = h & 0x3ff;
        match exponent {
            0 => {
                if mantissa == 0 {
                    return f32::from_bits(sign);
                }
                let mut m = mantissa;
                let mut e: i32 = -14;
                while m & 0x400 == 0 {
                    m <<= 1;
                    e -= 1;
                }
                f32::from_bits(sign | (((e + 127) as u32) << 23) | ((m & 0x3ff) << 13))
            }
            0x1f => f32::from_bits(sign | 0x7f80_0000 | (mantissa << 13)),
            _ => f32::from_bits(sign | ((exponent + 127 - 15) << 23) | (mantissa << 13)),
        }
    }

    /// [`super::centre_halves`], one value at a time.
    pub fn centre_halves(
        halves: &[u16],
        raw_scale: f32,
        mean: &[f32],
        centred_scale: f32,
        out: &mut [f32],
    ) {
        for ((o, &h), &m) in out.iter_mut().zip(halves).zip(mean) {
            *o = ((half_to_float(h) * raw_scale) - m) * centred_scale;
        }
    }

    /// [`super::centre_floats`], one value at a time.
    pub fn centre_floats(
        values: &[f32],
        raw_scale: f32,
        mean: &[f32],
        centred_scale: f32,
        out: &mut [f32],
    ) {
        for ((o, &v), &m) in out.iter_mut().zip(values).zip(mean) {
            *o = ((v * raw_scale) - m) * centred_scale;
        }
    }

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

/// Writes `body` out once for each value of `i`: this crate is built for size, and a loop over
/// registers left standing keeps them in memory.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
macro_rules! unrolled {
    ($i:ident in $($value:literal),+ => $body:block) => {
        $({
            #[allow(non_upper_case_globals)]
            const $i: usize = $value;
            $body
        })+
    };
}

/// NEON (every AArch64 target: macOS, Linux, Windows on Arm).
#[cfg(target_arch = "aarch64")]
mod simd {
    use super::{Order, LANES};
    use std::arch::aarch64::*;

    /// # Safety
    /// NEON must be available.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn none_above(values: &[f32; LANES], floor: f32) -> bool {
        let v = values.as_ptr();
        let floor = vdupq_n_f32(floor);
        // SAFETY: two four-float loads from an eight-float array.
        let (lo, hi) = unsafe { (vld1q_f32(v), vld1q_f32(v.add(4))) };
        vminvq_u32(vandq_u32(vcleq_f32(lo, floor), vcleq_f32(hi, floor))) != 0
    }

    /// The columns of four rows of four.
    #[inline(always)]
    fn columns([a, b, c, d]: [float32x4_t; 4]) -> [float32x4_t; 4] {
        // SAFETY: plain register arithmetic; NEON is part of every AArch64 target.
        unsafe {
            let (ac0, ac1) = (vzip1q_f32(a, c), vzip2q_f32(a, c));
            let (bd0, bd1) = (vzip1q_f32(b, d), vzip2q_f32(b, d));
            [
                vzip1q_f32(ac0, bd0),
                vzip2q_f32(ac0, bd0),
                vzip1q_f32(ac1, bd1),
                vzip2q_f32(ac1, bd1),
            ]
        }
    }

    /// # Safety
    /// NEON must be available, and `sum` and `row` must have the same length: every load and store
    /// below covers indices `< sum.len()`.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn add_assign(sum: &mut [f32], row: &[f32]) {
        let n = sum.len();
        let (s, r) = (sum.as_mut_ptr(), row.as_ptr());
        let mut d = 0;
        while d + 4 <= n {
            // SAFETY: d + 4 ≤ n, the length of both slices.
            unsafe {
                vst1q_f32(
                    s.add(d),
                    vaddq_f32(vld1q_f32(s.add(d)), vld1q_f32(r.add(d))),
                )
            };
            d += 4;
        }
        super::plain::add_assign(&mut sum[d..], &row[d..]);
    }

    /// # Safety
    /// NEON must be available; the rows must be of one length `dim`, `at + 4 ≤ width` and `out` at
    /// least `dim × width` long: a store at place `p < dim` covers `p · width + at ..+ 4`.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn interleave_4(
        rows: [&[f32]; 4],
        order: Order,
        out: &mut [f32],
        width: usize,
        at: usize,
    ) {
        let dim = rows[0].len();
        let fours = dim / 4;
        // Places between two neighbouring columns of a block, and between two blocks.
        let (column, block) = match order {
            Order::Ascending => (1, 4),
            Order::ByFours => (fours, 1),
        };
        let o = out.as_mut_ptr();
        for b in 0..fours {
            // SAFETY: b · 4 + 4 ≤ dim, the rows' length, and the places b · block + c · column are
            // the four places of dimensions b · 4 + c, all below dim.
            unsafe {
                let four = columns(rows.map(|r| vld1q_f32(r.as_ptr().add(b * 4))));
                unrolled!(c in 0, 1, 2, 3 => {
                    vst1q_f32(o.add((b * block + c * column) * width + at), four[c]);
                });
            }
        }
        for d in fours * 4..dim {
            for (r, row) in rows.iter().enumerate() {
                out[d * width + at + r] = row[d];
            }
        }
    }

    /// # Safety
    /// NEON must be available, and every one of `others` must be as long as `row`: every load below
    /// covers indices `< row.len()`.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn row_dots_8(row: &[f32], others: [&[f32]; LANES]) -> [f32; LANES] {
        let fours = row.len() / 4;
        let p = row.as_ptr();
        let o = others.map(|o| o.as_ptr());
        let (mut a, mut b) = (vdupq_n_f32(0.0), vdupq_n_f32(0.0));
        for f in 0..fours {
            let d = f * 4;
            // SAFETY: d + 4 ≤ row.len(), the length of every row.
            let (lo, hi) = unsafe {
                let x = vld1q_f32(p.add(d));
                let of = |i: usize| vmulq_f32(x, vld1q_f32(o[i].add(d)));
                (
                    columns([of(0), of(1), of(2), of(3)]),
                    columns([of(4), of(5), of(6), of(7)]),
                )
            };
            // The four products of every row, first dimension first.
            unrolled!(c in 0, 1, 2, 3 => {
                a = vaddq_f32(a, lo[c]);
                b = vaddq_f32(b, hi[c]);
            });
        }
        let mut out = [0f32; LANES];
        // SAFETY: two four-float stores into an eight-float array.
        unsafe {
            vst1q_f32(out.as_mut_ptr(), a);
            vst1q_f32(out.as_mut_ptr().add(4), b);
        }
        for (sum, other) in out.iter_mut().zip(others) {
            for (&a, &b) in row[fours * 4..].iter().zip(&other[fours * 4..]) {
                *sum += a * b;
            }
        }
        out
    }

    /// # Safety
    /// As [`row_dots_8`].
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn four_sum_dots_8(row: &[f32], others: [&[f32]; LANES]) -> [f32; LANES] {
        let fours = row.len() & !3;
        let p = row.as_ptr();
        let o = others.map(|o| o.as_ptr());
        let mut acc = [vdupq_n_f32(0.0); LANES];
        let mut d = 0;
        while d < fours {
            // SAFETY: d + 4 ≤ row.len(), the length of every row.
            unsafe {
                let x = vld1q_f32(p.add(d));
                unrolled!(i in 0, 1, 2, 3, 4, 5, 6, 7 => {
                    acc[i] = vaddq_f32(acc[i], vmulq_f32(x, vld1q_f32(o[i].add(d))));
                });
            }
            d += 4;
        }
        std::array::from_fn(|i| {
            let mut s = [0f32; 4];
            // SAFETY: a four-float store into a four-float array.
            unsafe { vst1q_f32(s.as_mut_ptr(), acc[i]) };
            super::finish_four_sums(s, &row[fours..], &others[i][fours..])
        })
    }

    /// # Safety
    /// NEON must be available; `rows` must hold `4 n` floats and `anchors` `8 n`: every load below
    /// reads place `p < n` of one of them.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn wide_dots(acc: &mut [[f64; LANES]; 4], rows: &[f32], anchors: &[f32]) {
        let (r, a) = (rows.as_ptr(), anchors.as_ptr());
        // SAFETY: the loads and stores of `acc` stay inside its four arrays of eight.
        let mut s: [[float64x2_t; 4]; 4] = unsafe {
            std::array::from_fn(|r| std::array::from_fn(|l| vld1q_f64(acc[r].as_ptr().add(l * 2))))
        };
        for p in 0..rows.len() / 4 {
            // SAFETY: p < n, see above.
            let (x, lo, hi) = unsafe {
                (
                    vld1q_f32(r.add(p * 4)),
                    vld1q_f32(a.add(p * 8)),
                    vld1q_f32(a.add(p * 8 + 4)),
                )
            };
            let (x01, x23) = (vcvt_f64_f32(vget_low_f32(x)), vcvt_high_f64_f32(x));
            let y = [
                vcvt_f64_f32(vget_low_f32(lo)),
                vcvt_high_f64_f32(lo),
                vcvt_f64_f32(vget_low_f32(hi)),
                vcvt_high_f64_f32(hi),
            ];
            // Fused, and still the plain bits: the product is exact.
            unrolled!(l in 0, 1, 2, 3 => {
                s[0][l] = vfmaq_laneq_f64::<0>(s[0][l], y[l], x01);
                s[1][l] = vfmaq_laneq_f64::<1>(s[1][l], y[l], x01);
                s[2][l] = vfmaq_laneq_f64::<0>(s[2][l], y[l], x23);
                s[3][l] = vfmaq_laneq_f64::<1>(s[3][l], y[l], x23);
            });
        }
        for (acc, s) in acc.iter_mut().zip(s) {
            for (l, v) in s.into_iter().enumerate() {
                // SAFETY: l < 4, so the store covers l · 2 .. l · 2 + 2 of eight.
                unsafe { vst1q_f64(acc.as_mut_ptr().add(l * 2), v) };
            }
        }
    }

    /// `((x · rs) − m) · cs` on four lanes: three instructions, each rounding on its own.
    #[inline(always)]
    fn centre4(x: float32x4_t, rs: float32x4_t, m: float32x4_t, cs: float32x4_t) -> float32x4_t {
        // SAFETY (of the intrinsics): plain register arithmetic; NEON is enabled by the callers.
        unsafe { vmulq_f32(vsubq_f32(vmulq_f32(x, rs), m), cs) }
    }

    /// # Safety
    /// NEON must be available (it is on every AArch64 target) and `halves`, `mean` and `out`
    /// must have the same length: every load and store below covers indices `< out.len()`.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn centre_halves(
        halves: &[u16],
        raw_scale: f32,
        mean: &[f32],
        centred_scale: f32,
        out: &mut [f32],
    ) {
        let n = out.len();
        let (rs, cs) = (vdupq_n_f32(raw_scale), vdupq_n_f32(centred_scale));
        let (h, m, o) = (halves.as_ptr(), mean.as_ptr(), out.as_mut_ptr());
        let mut d = 0;
        while d + 4 <= n {
            // SAFETY: d + 4 ≤ n, the length of all three slices.
            unsafe {
                let raw = vld1_u16(h.add(d));
                let x: float32x4_t;
                // FCVTL widens four halves to four floats exactly (`vcvt_f32_f16` needs the
                // unstable `f16` type, so the instruction is written out).
                std::arch::asm!(
                    "fcvtl {x:v}.4s, {raw:v}.4h",
                    x = out(vreg) x,
                    raw = in(vreg) raw,
                    options(pure, nomem, nostack, preserves_flags)
                );
                vst1q_f32(o.add(d), centre4(x, rs, vld1q_f32(m.add(d)), cs));
            }
            d += 4;
        }
        super::plain::centre_halves(
            &halves[d..],
            raw_scale,
            &mean[d..],
            centred_scale,
            &mut out[d..],
        );
    }

    /// # Safety
    /// As [`centre_halves`], with `values` for `halves`.
    #[target_feature(enable = "neon")]
    pub(super) unsafe fn centre_floats(
        values: &[f32],
        raw_scale: f32,
        mean: &[f32],
        centred_scale: f32,
        out: &mut [f32],
    ) {
        let n = out.len();
        let (rs, cs) = (vdupq_n_f32(raw_scale), vdupq_n_f32(centred_scale));
        let (v, m, o) = (values.as_ptr(), mean.as_ptr(), out.as_mut_ptr());
        let mut d = 0;
        while d + 4 <= n {
            // SAFETY: d + 4 ≤ n, the length of all three slices.
            unsafe {
                vst1q_f32(
                    o.add(d),
                    centre4(vld1q_f32(v.add(d)), rs, vld1q_f32(m.add(d)), cs),
                );
            }
            d += 4;
        }
        super::plain::centre_floats(
            &values[d..],
            raw_scale,
            &mean[d..],
            centred_scale,
            &mut out[d..],
        );
    }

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

/// SSE2 (every x86-64 processor; `MULPS` and `ADDPS` round each lane as `MULSS` and `ADDSS`),
/// and F16C for the half conversion where the processor has it.
#[cfg(target_arch = "x86_64")]
mod simd {
    use super::{Order, LANES};
    use std::arch::x86_64::*;

    /// # Safety
    /// SSE2 must be available.
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn none_above(values: &[f32; LANES], floor: f32) -> bool {
        let v = values.as_ptr();
        let floor = _mm_set1_ps(floor);
        // SAFETY: two four-float loads from an eight-float array.
        let (lo, hi) = unsafe { (_mm_loadu_ps(v), _mm_loadu_ps(v.add(4))) };
        _mm_movemask_ps(_mm_and_ps(_mm_cmple_ps(lo, floor), _mm_cmple_ps(hi, floor))) == 0xf
    }

    /// The columns of four rows of four.
    #[inline(always)]
    fn columns([a, b, c, d]: [__m128; 4]) -> [__m128; 4] {
        // SAFETY: plain register arithmetic; SSE2 is part of x86-64.
        unsafe {
            let (ac0, ac1) = (_mm_unpacklo_ps(a, c), _mm_unpackhi_ps(a, c));
            let (bd0, bd1) = (_mm_unpacklo_ps(b, d), _mm_unpackhi_ps(b, d));
            [
                _mm_unpacklo_ps(ac0, bd0),
                _mm_unpackhi_ps(ac0, bd0),
                _mm_unpacklo_ps(ac1, bd1),
                _mm_unpackhi_ps(ac1, bd1),
            ]
        }
    }

    /// # Safety
    /// SSE2 must be available, and `sum` and `row` must have the same length: every load and store
    /// below covers indices `< sum.len()`.
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn add_assign(sum: &mut [f32], row: &[f32]) {
        let n = sum.len();
        let (s, r) = (sum.as_mut_ptr(), row.as_ptr());
        let mut d = 0;
        while d + 4 <= n {
            // SAFETY: d + 4 ≤ n, the length of both slices.
            unsafe {
                _mm_storeu_ps(
                    s.add(d),
                    _mm_add_ps(_mm_loadu_ps(s.add(d)), _mm_loadu_ps(r.add(d))),
                )
            };
            d += 4;
        }
        super::plain::add_assign(&mut sum[d..], &row[d..]);
    }

    /// # Safety
    /// SSE2 must be available; the rows must be of one length `dim`, `at + 4 ≤ width` and `out` at
    /// least `dim × width` long: a store at place `p < dim` covers `p · width + at ..+ 4`.
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn interleave_4(
        rows: [&[f32]; 4],
        order: Order,
        out: &mut [f32],
        width: usize,
        at: usize,
    ) {
        let dim = rows[0].len();
        let fours = dim / 4;
        // Places between two neighbouring columns of a block, and between two blocks.
        let (column, block) = match order {
            Order::Ascending => (1, 4),
            Order::ByFours => (fours, 1),
        };
        let o = out.as_mut_ptr();
        for b in 0..fours {
            // SAFETY: b · 4 + 4 ≤ dim, the rows' length, and the places b · block + c · column are
            // the four places of dimensions b · 4 + c, all below dim.
            unsafe {
                let four = columns(rows.map(|r| _mm_loadu_ps(r.as_ptr().add(b * 4))));
                unrolled!(c in 0, 1, 2, 3 => {
                    _mm_storeu_ps(o.add((b * block + c * column) * width + at), four[c]);
                });
            }
        }
        for d in fours * 4..dim {
            for (r, row) in rows.iter().enumerate() {
                out[d * width + at + r] = row[d];
            }
        }
    }

    /// # Safety
    /// SSE2 must be available, and every one of `others` must be as long as `row`: every load below
    /// covers indices `< row.len()`.
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn row_dots_8(row: &[f32], others: [&[f32]; LANES]) -> [f32; LANES] {
        let fours = row.len() / 4;
        let p = row.as_ptr();
        let o = others.map(|o| o.as_ptr());
        let (mut a, mut b) = (_mm_setzero_ps(), _mm_setzero_ps());
        for f in 0..fours {
            let d = f * 4;
            // SAFETY: d + 4 ≤ row.len(), the length of every row.
            let (lo, hi) = unsafe {
                let x = _mm_loadu_ps(p.add(d));
                let of = |i: usize| _mm_mul_ps(x, _mm_loadu_ps(o[i].add(d)));
                (
                    columns([of(0), of(1), of(2), of(3)]),
                    columns([of(4), of(5), of(6), of(7)]),
                )
            };
            // The four products of every row, first dimension first.
            unrolled!(c in 0, 1, 2, 3 => {
                a = _mm_add_ps(a, lo[c]);
                b = _mm_add_ps(b, hi[c]);
            });
        }
        let mut out = [0f32; LANES];
        // SAFETY: two four-float stores into an eight-float array.
        unsafe {
            _mm_storeu_ps(out.as_mut_ptr(), a);
            _mm_storeu_ps(out.as_mut_ptr().add(4), b);
        }
        for (sum, other) in out.iter_mut().zip(others) {
            for (&a, &b) in row[fours * 4..].iter().zip(&other[fours * 4..]) {
                *sum += a * b;
            }
        }
        out
    }

    /// # Safety
    /// As [`row_dots_8`].
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn four_sum_dots_8(row: &[f32], others: [&[f32]; LANES]) -> [f32; LANES] {
        let fours = row.len() & !3;
        let p = row.as_ptr();
        let o = others.map(|o| o.as_ptr());
        let mut acc = [_mm_setzero_ps(); LANES];
        let mut d = 0;
        while d < fours {
            // SAFETY: d + 4 ≤ row.len(), the length of every row.
            unsafe {
                let x = _mm_loadu_ps(p.add(d));
                unrolled!(i in 0, 1, 2, 3, 4, 5, 6, 7 => {
                    acc[i] = _mm_add_ps(acc[i], _mm_mul_ps(x, _mm_loadu_ps(o[i].add(d))));
                });
            }
            d += 4;
        }
        std::array::from_fn(|i| {
            let mut s = [0f32; 4];
            // SAFETY: a four-float store into a four-float array.
            unsafe { _mm_storeu_ps(s.as_mut_ptr(), acc[i]) };
            super::finish_four_sums(s, &row[fours..], &others[i][fours..])
        })
    }

    /// # Safety
    /// SSE2 must be available; `rows` must hold `4 n` floats and `anchors` `8 n`: every load below
    /// reads place `p < n` of one of them.
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn wide_dots(acc: &mut [[f64; LANES]; 4], rows: &[f32], anchors: &[f32]) {
        let (r, a) = (rows.as_ptr(), anchors.as_ptr());
        // Four anchors at a time: eight sums, which leaves registers for the values.
        for half in 0..2 {
            // SAFETY: the loads and stores of `acc` stay inside its four arrays of eight.
            let mut s: [[__m128d; 2]; 4] = unsafe {
                std::array::from_fn(|r| {
                    std::array::from_fn(|l| _mm_loadu_pd(acc[r].as_ptr().add(half * 4 + l * 2)))
                })
            };
            for p in 0..rows.len() / 4 {
                // SAFETY: p < n, see above.
                let (x, y) = unsafe {
                    (
                        _mm_loadu_ps(r.add(p * 4)),
                        _mm_loadu_ps(a.add(p * 8 + half * 4)),
                    )
                };
                let (x01, x23) = (_mm_cvtps_pd(x), _mm_cvtps_pd(_mm_movehl_ps(x, x)));
                let y = [_mm_cvtps_pd(y), _mm_cvtps_pd(_mm_movehl_ps(y, y))];
                let x = [
                    _mm_unpacklo_pd(x01, x01),
                    _mm_unpackhi_pd(x01, x01),
                    _mm_unpacklo_pd(x23, x23),
                    _mm_unpackhi_pd(x23, x23),
                ];
                unrolled!(r in 0, 1, 2, 3 => {
                    s[r][0] = _mm_add_pd(s[r][0], _mm_mul_pd(x[r], y[0]));
                    s[r][1] = _mm_add_pd(s[r][1], _mm_mul_pd(x[r], y[1]));
                });
            }
            for (acc, s) in acc.iter_mut().zip(s) {
                for (l, v) in s.into_iter().enumerate() {
                    // SAFETY: l < 2, so the store ends at half · 4 + 4 ≤ 8.
                    unsafe { _mm_storeu_pd(acc.as_mut_ptr().add(half * 4 + l * 2), v) };
                }
            }
        }
    }

    /// `((x · rs) − m) · cs` on four lanes: three instructions, each rounding on its own.
    #[inline(always)]
    fn centre4(x: __m128, rs: __m128, m: __m128, cs: __m128) -> __m128 {
        // SAFETY (of the intrinsics): plain register arithmetic; SSE2 is part of x86-64.
        unsafe { _mm_mul_ps(_mm_sub_ps(_mm_mul_ps(x, rs), m), cs) }
    }

    /// # Safety
    /// F16C (and AVX, which its encoding needs) must be available, and `halves`, `mean` and `out`
    /// must have the same length: every load and store below covers indices `< out.len()`.
    #[target_feature(enable = "sse2,avx,f16c")]
    pub(super) unsafe fn centre_halves(
        halves: &[u16],
        raw_scale: f32,
        mean: &[f32],
        centred_scale: f32,
        out: &mut [f32],
    ) {
        let n = out.len();
        let (rs, cs) = (_mm_set1_ps(raw_scale), _mm_set1_ps(centred_scale));
        let (h, m, o) = (halves.as_ptr(), mean.as_ptr(), out.as_mut_ptr());
        let mut d = 0;
        while d + 4 <= n {
            // SAFETY: d + 4 ≤ n, the length of all three slices; the 64-bit load reads four halves.
            unsafe {
                let raw = _mm_loadl_epi64(h.add(d).cast::<__m128i>());
                let x = _mm_cvtph_ps(raw);
                _mm_storeu_ps(o.add(d), centre4(x, rs, _mm_loadu_ps(m.add(d)), cs));
            }
            d += 4;
        }
        super::plain::centre_halves(
            &halves[d..],
            raw_scale,
            &mean[d..],
            centred_scale,
            &mut out[d..],
        );
    }

    /// # Safety
    /// SSE2 must be available, and `values`, `mean` and `out` must have the same length.
    #[target_feature(enable = "sse2")]
    pub(super) unsafe fn centre_floats(
        values: &[f32],
        raw_scale: f32,
        mean: &[f32],
        centred_scale: f32,
        out: &mut [f32],
    ) {
        let n = out.len();
        let (rs, cs) = (_mm_set1_ps(raw_scale), _mm_set1_ps(centred_scale));
        let (v, m, o) = (values.as_ptr(), mean.as_ptr(), out.as_mut_ptr());
        let mut d = 0;
        while d + 4 <= n {
            // SAFETY: d + 4 ≤ n, the length of all three slices.
            unsafe {
                _mm_storeu_ps(
                    o.add(d),
                    centre4(_mm_loadu_ps(v.add(d)), rs, _mm_loadu_ps(m.add(d)), cs),
                );
            }
            d += 4;
        }
        super::plain::centre_floats(
            &values[d..],
            raw_scale,
            &mean[d..],
            centred_scale,
            &mut out[d..],
        );
    }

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
    fn every_half_centres_to_the_plain_floats() {
        // Every one of the 65,536 halves (zeros, subnormals, infinities and NaNs among them),
        // at every position of a four-lane step, under several scales and means.
        let all: Vec<u16> = (0..=u16::MAX).collect();
        let mut rng = Rng(0xfeed);
        for &(rs, cs) in &[
            (1.0f32, 1.0f32),
            (0.037, 11.5),
            (-2.5, 0.001),
            (1e-20, 1e20),
        ] {
            for shift in 0..4 {
                let halves = &all[shift..];
                let mean: Vec<f32> = (0..halves.len()).map(|_| rng.wild()).collect();
                let mut fast = vec![0f32; halves.len()];
                let mut slow = vec![0f32; halves.len()];
                centre_halves(halves, rs, &mean, cs, &mut fast);
                plain::centre_halves(halves, rs, &mean, cs, &mut slow);
                assert_eq!(bits(&fast), bits(&slow), "scales {rs} {cs} shift {shift}");
            }
        }
    }

    #[test]
    fn float_rows_centre_to_the_plain_floats() {
        let mut rng = Rng(0xc0de);
        for &dim in &[0usize, 1, 3, 4, 5, 384, 961] {
            for wild in [false, true] {
                let mut value = || if wild { rng.wild() } else { rng.unit() };
                let values: Vec<f32> = (0..dim + 1).map(|_| value()).collect();
                let mean: Vec<f32> = (0..dim).map(|_| value()).collect();
                let (rs, cs) = (value(), value());
                let mut fast = vec![0f32; dim];
                let mut slow = vec![0f32; dim];
                centre_floats(&values[1..], rs, &mean, cs, &mut fast);
                plain::centre_floats(&values[1..], rs, &mean, cs, &mut slow);
                assert_eq!(bits(&fast), bits(&slow), "dim {dim} wild {wild}");
            }
        }
    }

    #[test]
    fn the_clusterings_kernels_give_the_plain_floats() {
        let mut rng = Rng(0xc1a5);
        for &dim in &[0usize, 1, 2, 3, 4, 5, 7, 16, 33, 127, 384, 1344] {
            for wild in [false, true] {
                let mut value = || if wild { rng.wild() } else { rng.unit() };
                let rows: Vec<f32> = (0..12 * dim + 3).map(|_| value()).collect();
                // Rows that start anywhere.
                let row = |r: usize| &rows[r * dim + r % 3..(r + 1) * dim + r % 3];
                let (one, eight) = (row(1), std::array::from_fn(|r| row(r + 4)));
                assert_eq!(
                    bits(&row_dots_8(one, eight)),
                    bits(&plain::row_dots_8(one, eight)),
                    "dim {dim} wild {wild}"
                );
                assert_eq!(
                    bits(&four_sum_dots_8(one, eight)),
                    bits(&plain::four_sum_dots_8(one, eight)),
                    "dim {dim} wild {wild}"
                );
                let (mut fast, mut slow) = (row(2).to_vec(), row(2).to_vec());
                add_assign(&mut fast, one);
                plain::add_assign(&mut slow, one);
                assert_eq!(bits(&fast), bits(&slow), "dim {dim} wild {wild}");

                for order in [Order::Ascending, Order::ByFours] {
                    let laid = |rows: [&[f32]; 4], width: usize, at: usize| {
                        let mut fast = vec![0.5f32; dim * width];
                        let mut slow = fast.clone();
                        interleave_4(rows, order, &mut fast, width, at);
                        plain::interleave_4(rows, order, &mut slow, width, at);
                        assert_eq!(bits(&fast), bits(&slow), "dim {dim} {order:?} {at}");
                        fast
                    };
                    let four = laid(std::array::from_fn(row), 4, 0);
                    let mut anchors = laid(std::array::from_fn(|r| row(r + 4)), 8, 0);
                    let high = laid(std::array::from_fn(|r| row(r + 8)), 8, 4);
                    for (to, from) in anchors.chunks_mut(8).zip(high.chunks(8)) {
                        to[4..].copy_from_slice(&from[4..]);
                    }
                    let start: [[f64; LANES]; 4] = std::array::from_fn(|r| {
                        std::array::from_fn(|a| (r * 8 + a) as f64 * 0.3 - 2.0)
                    });
                    let (mut fast, mut slow, mut loops) = (start, start, start);
                    wide_dots(&mut fast, &four, &anchors);
                    plain::wide_dots(&mut slow, &four, &anchors);
                    // The same sums straight from the rows, a multiply, then an addition.
                    let mut places = vec![0; dim];
                    (0..dim).for_each(|d| places[plain::place(order, d, dim)] = d);
                    for (r, acc) in loops.iter_mut().enumerate() {
                        for (a, sum) in acc.iter_mut().enumerate() {
                            for &d in &places {
                                *sum += f64::from(row(r)[d]) * f64::from(row(a + 4)[d]);
                            }
                        }
                    }
                    let bits = |v: [[f64; LANES]; 4]| v.map(|r| r.map(f64::to_bits));
                    assert_eq!(bits(fast), bits(slow), "dim {dim} wild {wild} {order:?}");
                    assert_eq!(bits(fast), bits(loops), "dim {dim} wild {wild} {order:?}");
                }
            }
        }
    }

    #[test]
    fn a_value_above_the_floor_is_seen_in_every_lane() {
        for floor in [-1.0f32, 0.0, -0.0, 2.5, f32::INFINITY, f32::NAN] {
            for other in [
                -0.0f32,
                0.0,
                2.5,
                f32::NEG_INFINITY,
                f32::INFINITY,
                f32::NAN,
            ] {
                for lane in 0..LANES {
                    let mut values = [-1.0f32; LANES];
                    values[lane] = other;
                    let plain = plain::none_above(&values, floor);
                    assert_eq!(none_above(&values, floor), plain, "{other} {floor} {lane}");
                }
            }
        }
    }

    #[test]
    fn products_of_the_largest_and_smallest_floats_are_exact_in_f64() {
        let edges = [
            f32::MAX,
            f32::MIN,
            f32::MIN_POSITIVE,
            f32::from_bits(1),
            f32::from_bits(0x007f_ffff),
            1.0 + f32::EPSILON,
            -0.0,
            0.0,
        ];
        for &x in &edges {
            for &y in &edges {
                let mut fast = [[-0.0f64; LANES]; 4];
                let mut slow = fast;
                for step in [[x; 4], [y; 4]] {
                    let mut anchors = [y; 8];
                    anchors[3] = x;
                    wide_dots(&mut fast, &step, &anchors);
                    plain::wide_dots(&mut slow, &step, &anchors);
                }
                let bits = |v: [[f64; LANES]; 4]| v.map(|r| r.map(f64::to_bits));
                assert_eq!(bits(fast), bits(slow), "{x} {y}");
            }
        }
    }

    #[test]
    fn a_width_that_overflows_is_refused() {
        // 4 × 2^62 and (2^64 − 4) + 4 both wrap to 0.
        for (width, at) in [(usize::MAX / 4 + 1, 0), (8, usize::MAX - 3)] {
            let refused = std::panic::catch_unwind(|| {
                interleave_4([&[0.0; 4]; 4], Order::Ascending, &mut [], width, at);
            });
            assert!(refused.is_err());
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
