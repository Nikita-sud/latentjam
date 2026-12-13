// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Exact int8 matrix products: `out[i][j] = sum_k a[i][k] * b[j][k]` in 32-bit integers.
//!
//! Both operands are packed in panels of 8 rows (A) or 8 columns (B), K in groups of 4 bytes, the
//! layout the Arm `SDOT` by-element instruction wants: one 16-byte load holds 4 K values of 4
//! columns, and one `SDOT` adds 4 products into each of 4 column accumulators of a row. Integer sums
//! are exact in any order, so the plain loop, the `SDOT` kernel and the AVX2 build of the plain loop
//! give identical results; a test checks it.

use super::simd::features;

/// Rows per A panel and columns per B panel.
pub(crate) const P: usize = 8;

/// K rounded up to the packing granule.
pub(crate) fn padded_k(k: usize) -> usize {
    k.div_ceil(4) * 4
}

/// Length of a packed A buffer for `m` rows.
pub(crate) fn a_len(m: usize, kp: usize) -> usize {
    m.div_ceil(P) * P * kp
}

/// Position of `a[r][kk]` in a packed A buffer.
#[inline(always)]
pub(crate) fn a_index(r: usize, kk: usize, kp: usize) -> usize {
    (r / P) * P * kp + ((kk / 4) * P + r % P) * 4 + kk % 4
}

/// Packs a row-major `m x k` int8 matrix (row stride `lda`) into `dst` (length `a_len(m, kp)`).
pub(crate) fn pack_a(a: &[i8], lda: usize, m: usize, k: usize, kp: usize, dst: &mut [i8]) {
    dst.fill(0);
    for r in 0..m {
        let row = &a[r * lda..r * lda + k];
        let base = (r / P) * P * kp + (r % P) * 4;
        for (k4, chunk) in row.chunks(4).enumerate() {
            let o = base + k4 * P * 4;
            dst[o..o + chunk.len()].copy_from_slice(chunk);
        }
    }
}

/// B packed in panels of 8 columns.
#[derive(Debug, Clone)]
pub(crate) struct PackedB {
    pub n: usize,
    pub k: usize,
    pub kp: usize,
    data: Vec<i8>,
}

impl PackedB {
    /// `get(j, kk)` is column `j`'s value at `kk` (that is, `B^T[j][kk]`).
    pub(crate) fn new(n: usize, k: usize, get: impl Fn(usize, usize) -> i8) -> PackedB {
        let kp = padded_k(k);
        let mut data = vec![0i8; n.div_ceil(P) * P * kp];
        for j in 0..n {
            for kk in 0..k {
                data[a_index(j, kk, kp)] = get(j, kk);
            }
        }
        PackedB { n, k, kp, data }
    }

    /// Column `j`'s value at `kk`.
    #[cfg(test)]
    pub(crate) fn get(&self, j: usize, kk: usize) -> i8 {
        self.data[a_index(j, kk, self.kp)]
    }
}

#[inline(always)]
fn panel_plain(a: &[i8], b: &[i8], kp: usize, acc: &mut [[i32; P]; P]) {
    *acc = [[0; P]; P];
    for k4 in 0..kp / 4 {
        let av = &a[k4 * P * 4..(k4 + 1) * P * 4];
        let bv = &b[k4 * P * 4..(k4 + 1) * P * 4];
        for r in 0..P {
            for c in 0..P {
                let mut s = 0i32;
                for t in 0..4 {
                    s += i32::from(av[r * 4 + t]) * i32::from(bv[c * 4 + t]);
                }
                acc[r][c] += s;
            }
        }
    }
}

#[inline(always)]
fn gemm_body(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize) {
    let kp = b.kp;
    let mut acc = [[0i32; P]; P];
    for ip in 0..m.div_ceil(P) {
        let ap = &a[ip * P * kp..(ip + 1) * P * kp];
        let mr = P.min(m - ip * P);
        for jp in 0..b.n.div_ceil(P) {
            let bp = &b.data[jp * P * kp..(jp + 1) * P * kp];
            let nr = P.min(b.n - jp * P);
            panel_plain(ap, bp, kp, &mut acc);
            for (r, row) in acc.iter().enumerate().take(mr) {
                let o = (ip * P + r) * ldo + jp * P;
                out[o..o + nr].copy_from_slice(&row[..nr]);
            }
        }
    }
}

/// The portable twin.
pub(crate) fn gemm_plain(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize) {
    gemm_body(a, m, b, out, ldo)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn gemm_avx2(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize) {
    gemm_body(a, m, b, out, ldo)
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "dotprod")]
unsafe fn gemm_sdot(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize) {
    use std::arch::aarch64::*;
    let kp = b.kp;
    let n = b.n;
    for ip in 0..m.div_ceil(P) {
        let pa = a.as_ptr().add(ip * P * kp);
        let mr = P.min(m - ip * P);
        for jp in 0..n.div_ceil(P) {
            let pb = b.data.as_ptr().add(jp * P * kp);
            let nr = P.min(n - jp * P);
            let z = vdupq_n_s32(0);
            let mut acc = [[z; 2]; P];
            let mut o = 0;
            while o < kp * P {
                let a0 = vld1q_s8(pa.add(o));
                let a1 = vld1q_s8(pa.add(o + 16));
                let b0 = vld1q_s8(pb.add(o));
                let b1 = vld1q_s8(pb.add(o + 16));
                macro_rules! row {
                    ($r:expr, $a:ident, $l:expr) => {
                        acc[$r][0] = vdotq_laneq_s32::<$l>(acc[$r][0], b0, $a);
                        acc[$r][1] = vdotq_laneq_s32::<$l>(acc[$r][1], b1, $a);
                    };
                }
                row!(0, a0, 0);
                row!(1, a0, 1);
                row!(2, a0, 2);
                row!(3, a0, 3);
                row!(4, a1, 0);
                row!(5, a1, 1);
                row!(6, a1, 2);
                row!(7, a1, 3);
                o += 32;
            }
            if nr == P {
                for (r, ar) in acc.iter().enumerate().take(mr) {
                    let dst = out.as_mut_ptr().add((ip * P + r) * ldo + jp * P);
                    vst1q_s32(dst, ar[0]);
                    vst1q_s32(dst.add(4), ar[1]);
                }
            } else {
                for (r, ar) in acc.iter().enumerate().take(mr) {
                    let mut tmp = [0i32; P];
                    vst1q_s32(tmp.as_mut_ptr(), ar[0]);
                    vst1q_s32(tmp.as_mut_ptr().add(4), ar[1]);
                    let o = (ip * P + r) * ldo + jp * P;
                    out[o..o + nr].copy_from_slice(&tmp[..nr]);
                }
            }
        }
    }
}

/// `out[i * ldo + j] = a[i] . b[j]` for `i < m`, `j < b.n`; `a` packed by `pack_a` / `a_index`.
pub(crate) fn gemm(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize) {
    assert!(a.len() >= a_len(m, b.kp), "packed A too short");
    assert!(
        m == 0 || b.n == 0 || out.len() >= (m - 1) * ldo + b.n,
        "output too short"
    );
    assert!(ldo >= b.n);
    let f = features();
    #[cfg(target_arch = "aarch64")]
    if f.dotprod {
        // SAFETY: the CPU has FEAT_DotProd (checked at run time); all reads stay inside the packed
        // buffers (A holds whole panels, asserted above; B holds whole panels by construction) and
        // full-width stores only happen for rows < m and whole 8-column panels inside `n <= ldo`.
        unsafe { gemm_sdot(a, m, b, out, ldo) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if f.avx2_fma {
        // SAFETY: the CPU has AVX2 (checked at run time).
        unsafe { gemm_avx2(a, m, b, out, ldo) };
        return;
    }
    let _ = f;
    gemm_plain(a, m, b, out, ldo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simd_twin_matches_plain_and_reference() {
        let mut s = 12345u32;
        let mut rnd = || {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (s >> 16) as u8 as i8
        };
        for &(m, n, k) in &[
            (9, 7, 48),
            (8, 8, 16),
            (1, 13, 960),
            (17, 33, 288),
            (0, 3, 16),
            (5, 3, 7),
            (64, 768, 256),
        ] {
            let a: Vec<i8> = (0..m * k).map(|_| rnd()).collect();
            let bt: Vec<i8> = (0..n * k).map(|_| rnd()).collect();
            let mut want = vec![0i32; m * n];
            for i in 0..m {
                for j in 0..n {
                    want[i * n + j] = (0..k)
                        .map(|kk| i32::from(a[i * k + kk]) * i32::from(bt[j * k + kk]))
                        .sum();
                }
            }
            let pb = PackedB::new(n, k, |j, kk| bt[j * k + kk]);
            let mut ap = vec![0i8; a_len(m, pb.kp)];
            pack_a(&a, k, m, k, pb.kp, &mut ap);
            for r in 0..m {
                for kk in 0..k {
                    assert_eq!(ap[a_index(r, kk, pb.kp)], a[r * k + kk]);
                }
            }
            let mut p = vec![0i32; m * n];
            gemm_plain(&ap, m, &pb, &mut p, n);
            assert_eq!(p, want, "plain {m}x{n}x{k}");
            let mut q = vec![0i32; m * n];
            gemm(&ap, m, &pb, &mut q, n);
            assert_eq!(q, want, "dispatch {m}x{n}x{k}");
        }
    }

    #[test]
    fn extremes_do_not_overflow() {
        // 2048 products of -128 * -128 = 33.5M: well inside i32.
        let k = 2048;
        let a = vec![-128i8; 8 * k];
        let pb = PackedB::new(8, k, |_, _| -128);
        let mut ap = vec![0i8; a_len(8, pb.kp)];
        pack_a(&a, k, 8, k, pb.kp, &mut ap);
        let mut out = vec![0i32; 64];
        gemm(&ap, 8, &pb, &mut out, 8);
        assert!(out.iter().all(|&v| v == 128 * 128 * k as i32));
    }
}
