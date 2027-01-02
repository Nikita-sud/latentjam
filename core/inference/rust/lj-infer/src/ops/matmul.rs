// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Matrix products.
//!
//! Float: every output element is what MLAS SGEMM computes on 64-bit Arm. The K range is cut into
//! blocks (256 for a pre-packed constant B, the MLAS stride rule otherwise, the whole K for the
//! single-row GEMV path); inside a block the products are summed by one sequential chain of fused
//! multiply-adds starting from zero; block results are combined in order as `acc * alpha` for the
//! first block and `fma(acc, alpha, C)` after it (with a Gemm bias, C starts as the bias).
//!
//! Integer: exact 32-bit accumulation; `MatMulIntegerToFloat` then applies scale and bias as the
//! model's [`crate::Contraction`] says: `float(acc) * scale + bias` with two roundings under
//! `Clang` (Android's ORT, the phone; the same bits as the unfused MatMulInteger, Cast, Mul and Add
//! nodes), one rounding `fma(float(acc), scale, bias)` under `Gcc` (the Linux wheel). The text
//! encoder's reference for `Clang` is ORT's macOS arm64 wheel (also a Clang build, KleidiAI off),
//! 260 of 260 realistic inputs equal; the phone itself was compared only on the audio model.

use super::broadcast::broadcast_shapes;
use super::igemm::{self, PackedB};
use super::simd::{features, fma};
use super::Ctx;
use crate::contraction::Rounding;
use crate::error::{rt, Error, Result};
use crate::tensor::{numel, Data, Tensor};
use crate::workers::Workers;

/// K block length MLAS uses for an SGEMM call.
pub(crate) fn sgemm_block_k(
    m: usize,
    n: usize,
    k: usize,
    packed_b: bool,
    trans_a: bool,
    alpha: f32,
) -> usize {
    if packed_b {
        return 256;
    }
    if m == 1 && !trans_a && alpha == 1.0 {
        // MlasGemvFloatKernel: one chain over the whole K.
        return k.max(1);
    }
    if k == 0 {
        // no block at all (halving would never end)
        return 1;
    }
    let mut stride_n = 128usize;
    let mut stride_k = 128usize;
    if n >= k {
        while stride_k / 2 >= k {
            stride_n *= 2;
            stride_k /= 2;
        }
    } else if !trans_a {
        while stride_n > 16 && stride_n / 2 >= n {
            stride_k *= 2;
            stride_n /= 2;
        }
    }
    let _ = stride_n;
    stride_k.max(1)
}

const MR: usize = 8;
const NR: usize = 12;

#[inline(always)]
fn combine(res: &mut f32, acc: f32, alpha: f32, first: bool, bias: Option<f32>) {
    *res = if first {
        match bias {
            Some(b) => fma(acc, alpha, b),
            None => acc * alpha,
        }
    } else {
        fma(acc, alpha, *res)
    };
}

/// B (k x n, row-major) as column panels of `NR`: panel `p` is k rows of NR values, zero padded.
fn pack_b(b: &[f32], k: usize, n: usize, dst: &mut Vec<f32>) {
    let panels = n.div_ceil(NR);
    dst.clear();
    dst.resize(panels * k * NR, 0.0);
    for p in 0..panels {
        let j0 = p * NR;
        let nr = NR.min(n - j0);
        let panel = &mut dst[p * k * NR..(p + 1) * k * NR];
        for kk in 0..k {
            panel[kk * NR..kk * NR + nr].copy_from_slice(&b[kk * n + j0..kk * n + j0 + nr]);
        }
    }
}

/// Rows `[i0, i0 + mr)` of A as k columns of `MR` values, zero padded. With `trans`, A is stored
/// transposed (k rows of stride `lda`).
fn pack_a(a: &[f32], lda: usize, trans: bool, i0: usize, mr: usize, k: usize, dst: &mut [f32]) {
    if mr < MR {
        dst.fill(0.0);
    }
    if trans {
        for kk in 0..k {
            dst[kk * MR..kk * MR + mr].copy_from_slice(&a[kk * lda + i0..kk * lda + i0 + mr]);
        }
        return;
    }
    for r in 0..mr {
        let row = &a[(i0 + r) * lda..(i0 + r) * lda + k];
        for (kk, &v) in row.iter().enumerate() {
            dst[kk * MR + r] = v;
        }
    }
}

/// One MR x NR tile from packed panels; writes the `mr x nr` corner to `out` (row stride `ldo`).
/// The portable twin of the SIMD tiles: per element, a sequential fma chain inside each K block.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn tile_body(
    ap: &[f32],
    bp: &[f32],
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
    ldo: usize,
    mr: usize,
    nr: usize,
) {
    if k == 0 {
        for r in 0..mr {
            for c in 0..nr {
                out[r * ldo + c] = bias.map_or(0.0, |b| b[c]);
            }
        }
        return;
    }
    let mut kb = 0;
    while kb < k {
        let ke = k.min(kb + bk);
        let mut acc = [[0.0f32; NR]; MR];
        for kk in kb..ke {
            let av: &[f32; MR] = ap[kk * MR..kk * MR + MR].try_into().expect("MR");
            let bv: &[f32; NR] = bp[kk * NR..kk * NR + NR].try_into().expect("NR");
            for r in 0..MR {
                for c in 0..NR {
                    acc[r][c] = fma(av[r], bv[c], acc[r][c]);
                }
            }
        }
        let first = kb == 0;
        for r in 0..mr {
            for c in 0..nr {
                combine(
                    &mut out[r * ldo + c],
                    acc[r][c],
                    alpha,
                    first,
                    bias.map(|b| b[c]),
                );
            }
        }
        kb = ke;
    }
}

#[allow(clippy::too_many_arguments)]
fn tile_plain(
    ap: &[f32],
    bp: &[f32],
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
    ldo: usize,
    mr: usize,
    nr: usize,
) {
    tile_body(ap, bp, k, bk, alpha, bias, out, ldo, mr, nr)
}

/// Where the x86 tiles find A: element (row `r`, step `kk`) at `r * row + kk * step` of `a`. A
/// packed panel has `row` 1 and `step` `MR`; the kernels take one value at a time, so a full tile
/// reads the matrix itself (`row` `lda`, `step` 1, or the reverse when transposed) unpacked.
#[cfg(any(target_arch = "x86_64", test))]
#[derive(Clone, Copy)]
struct TileA<'a> {
    a: &'a [f32],
    row: usize,
    step: usize,
}

#[cfg(any(target_arch = "x86_64", test))]
impl TileA<'_> {
    /// Whether rows `0..MR` and steps `0..k` (`k > 0`) are inside the slice.
    fn holds(&self, k: usize) -> bool {
        self.a.len() > (MR - 1) * self.row + (k - 1) * self.step
    }
}

/// x86: one full `MR x NR` tile (K > 0), generic over the vector operations of `super::x86`.
/// Four rows at a time: columns 0..7 of a row in a 256-bit accumulator, 8..11 in a 128-bit one
/// (eight accumulators). Per element exactly [`tile_body`]'s arithmetic: inside each K block
/// `acc = fma(a[r], b[c], acc)` from +0 over increasing K (`fmadd`: one rounding like
/// `mul_add`; a fused product does not depend on the order of its two factors), then the block
/// combination `acc * alpha`, `fma(acc, alpha, bias)` or `fma(acc, alpha, previous)`.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn tile_full_x86<V: super::x86::Simd>(
    ap: TileA,
    bp: &[f32],
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
    ldo: usize,
) {
    assert!(k > 0 && ap.holds(k) && bp.len() >= k * NR && out.len() >= (MR - 1) * ldo + NR);
    assert!(bias.is_none_or(|b| b.len() >= NR));
    let (pa, pb, po) = (ap.a.as_ptr(), bp.as_ptr(), out.as_mut_ptr());
    let (va8, va4) = (V::set1_f(alpha), V::set1_q(alpha));
    for h in 0..2 {
        let mut kb = 0;
        while kb < k {
            let ke = k.min(kb + bk);
            let mut w = [V::zero_f(); 4];
            let mut t = [V::zero_q(); 4];
            for kk in kb..ke {
                let b8 = V::loadu_f(pb.add(kk * NR));
                let b4 = V::loadu_q(pb.add(kk * NR + 8));
                for q in 0..4 {
                    let x = *pa.add(kk * ap.step + (4 * h + q) * ap.row);
                    w[q] = V::fmadd_f(V::set1_f(x), b8, w[q]);
                    t[q] = V::fmadd_q(V::set1_q(x), b4, t[q]);
                }
            }
            for q in 0..4 {
                let row = po.add((4 * h + q) * ldo);
                let (r8, r4) = if kb > 0 {
                    (
                        V::fmadd_f(w[q], va8, V::loadu_f(row)),
                        V::fmadd_q(t[q], va4, V::loadu_q(row.add(8))),
                    )
                } else if let Some(b) = bias {
                    (
                        V::fmadd_f(w[q], va8, V::loadu_f(b.as_ptr())),
                        V::fmadd_q(t[q], va4, V::loadu_q(b.as_ptr().add(8))),
                    )
                } else {
                    (V::mul_f(w[q], va8), V::mul_q(t[q], va4))
                };
                V::storeu_f(row, r8);
                V::storeu_q(row.add(8), r4);
            }
            kb = ke;
        }
    }
}

/// [`tile_full_x86`] on 512-bit vectors: the twelve columns of a row are the first twelve lanes
/// of one accumulator, so all eight rows run together. Lanes 12..15 load as zero, are never
/// stored, and cannot reach another lane; the real ones go through the same operations.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn tile_full_wide<Z: super::wide::Zmm>(
    ap: TileA,
    bp: &[f32],
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
    ldo: usize,
) {
    assert!(k > 0 && ap.holds(k) && bp.len() >= k * NR && out.len() >= (MR - 1) * ldo + NR);
    assert!(bias.is_none_or(|b| b.len() >= NR));
    let (pa, pb, po) = (ap.a.as_ptr(), bp.as_ptr(), out.as_mut_ptr());
    let va = Z::set1_f(alpha);
    let mut kb = 0;
    while kb < k {
        let ke = k.min(kb + bk);
        let mut acc = [Z::zero_f(); MR];
        for kk in kb..ke {
            let b = Z::load_first(pb.add(kk * NR), NR);
            for (r, w) in acc.iter_mut().enumerate() {
                let x = Z::set1_f(*pa.add(kk * ap.step + r * ap.row));
                *w = Z::fmadd_f(x, b, *w);
            }
        }
        for (r, &w) in acc.iter().enumerate() {
            let row = po.add(r * ldo);
            let v = if kb > 0 {
                Z::fmadd_f(w, va, Z::load_first(row, NR))
            } else if let Some(b) = bias {
                Z::fmadd_f(w, va, Z::load_first(b.as_ptr(), NR))
            } else {
                Z::mul_f(w, va)
            };
            Z::store_first(row, v, NR);
        }
        kb = ke;
    }
}

/// [`tile_full_x86`] (`WIDE`: [`tile_full_wide`]) for any tile: K = 0 by the plain loop, a partial tile through a full one in
/// a scratch block (the panels are zero padded and padded lanes never mix with real ones, so the
/// corner's bits are unchanged), as `tile_neon` does.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn tile_x86<V: super::x86::Simd, Z: super::wide::Zmm, const WIDE: bool>(
    ap: TileA,
    bp: &[f32],
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
    ldo: usize,
    mr: usize,
    nr: usize,
) {
    if k == 0 {
        return tile_body(&[], bp, k, bk, alpha, bias, out, ldo, mr, nr);
    }
    if mr != MR || nr != NR {
        let mut tmp = [0.0f32; MR * NR];
        let mut bias_pad = [0.0f32; NR];
        let bias_t = bias.map(|b| {
            bias_pad[..nr].copy_from_slice(&b[..nr]);
            &bias_pad[..]
        });
        if WIDE {
            tile_full_wide::<Z>(ap, bp, k, bk, alpha, bias_t, &mut tmp, NR);
        } else {
            tile_full_x86::<V>(ap, bp, k, bk, alpha, bias_t, &mut tmp, NR);
        }
        for r in 0..mr {
            out[r * ldo..r * ldo + nr].copy_from_slice(&tmp[r * NR..r * NR + nr]);
        }
        return;
    }
    if WIDE {
        tile_full_wide::<Z>(ap, bp, k, bk, alpha, bias, out, ldo)
    } else {
        tile_full_x86::<V>(ap, bp, k, bk, alpha, bias, out, ldo)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn tile_avx2(
    ap: TileA,
    bp: &[f32],
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
    ldo: usize,
    mr: usize,
    nr: usize,
) {
    tile_x86::<super::x86::Avx2, super::wide::Avx512, false>(
        ap, bp, k, bk, alpha, bias, out, ldo, mr, nr,
    )
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma,avx512f,avx512bw,avx512dq,avx512vl,avx512vnni")]
#[allow(clippy::too_many_arguments)]
unsafe fn tile_avx512(
    ap: TileA,
    bp: &[f32],
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
    ldo: usize,
    mr: usize,
    nr: usize,
) {
    tile_x86::<super::x86::Avx2, super::wide::Avx512, true>(
        ap, bp, k, bk, alpha, bias, out, ldo, mr, nr,
    )
}

/// NEON: 8 x 12 accumulators in registers, `fmla` by element (one rounding, like `mul_add`).
#[cfg(target_arch = "aarch64")]
#[allow(clippy::too_many_arguments)]
unsafe fn tile_neon(
    ap: &[f32],
    bp: &[f32],
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
    ldo: usize,
    mr: usize,
    nr: usize,
) {
    use std::arch::aarch64::*;
    if k == 0 {
        return tile_body(ap, bp, k, bk, alpha, bias, out, ldo, mr, nr);
    }
    if mr != MR || nr != NR {
        // A partial tile: the full tile into a scratch block (the panels are zero padded), then
        // its corner. Padded lanes never mix with real ones, so the corner's bits are unchanged.
        let mut tmp = [0.0f32; MR * NR];
        let mut bias_pad = [0.0f32; NR];
        let bias_t = bias.map(|b| {
            bias_pad[..nr].copy_from_slice(&b[..nr]);
            &bias_pad[..]
        });
        tile_neon(ap, bp, k, bk, alpha, bias_t, &mut tmp, NR, MR, NR);
        for r in 0..mr {
            out[r * ldo..r * ldo + nr].copy_from_slice(&tmp[r * NR..r * NR + nr]);
        }
        return;
    }
    assert!(ap.len() >= k * MR && bp.len() >= k * NR && out.len() >= (MR - 1) * ldo + NR);
    assert!(bias.is_none_or(|b| b.len() >= NR));
    let valpha = vdupq_n_f32(alpha);
    let pa = ap.as_ptr();
    let pb = bp.as_ptr();
    let po = out.as_mut_ptr();
    let mut kb = 0;
    while kb < k {
        let ke = k.min(kb + bk);
        let z = vdupq_n_f32(0.0);
        let mut acc = [[z; 3]; MR];
        let mut kk = kb;
        while kk < ke {
            let a0 = vld1q_f32(pa.add(kk * MR));
            let a1 = vld1q_f32(pa.add(kk * MR + 4));
            let b0 = vld1q_f32(pb.add(kk * NR));
            let b1 = vld1q_f32(pb.add(kk * NR + 4));
            let b2 = vld1q_f32(pb.add(kk * NR + 8));
            macro_rules! row {
                ($r:expr, $a:ident, $l:expr) => {
                    acc[$r][0] = vfmaq_laneq_f32::<$l>(acc[$r][0], b0, $a);
                    acc[$r][1] = vfmaq_laneq_f32::<$l>(acc[$r][1], b1, $a);
                    acc[$r][2] = vfmaq_laneq_f32::<$l>(acc[$r][2], b2, $a);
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
            kk += 1;
        }
        let first = kb == 0;
        for (r, accr) in acc.iter().enumerate() {
            let row = po.add(r * ldo);
            for (c, &v) in accr.iter().enumerate() {
                let dst = row.add(4 * c);
                let res = if first {
                    match bias {
                        Some(b) => vfmaq_f32(vld1q_f32(b.as_ptr().add(4 * c)), v, valpha),
                        None => vmulq_f32(v, valpha),
                    }
                } else {
                    vfmaq_f32(vld1q_f32(dst), v, valpha)
                };
                vst1q_f32(dst, res);
            }
        }
        kb = ke;
    }
}

/// `acc + b * a[0]` in one rounding, as `vfmaq_laneq_f32::<0>(acc, b, a)`, with the operands of the
/// instruction fixed. The order of the two factors decides nothing but which NaN comes out when
/// both are NaN; the tiles multiply `b` by a lane of `a`. For a single value of A the compiler is
/// free to load it into all lanes and swap the factors, and did for one-row products, so the
/// kernels that take A one value at a time spell the instruction out.
///
/// This keeps the Arm kernels equal to each other. Which NaN comes out is otherwise not promised:
/// the plain loops and x86-64 may return another one.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn fma_by_first(
    acc: std::arch::aarch64::float32x4_t,
    b: std::arch::aarch64::float32x4_t,
    a: f32,
) -> std::arch::aarch64::float32x4_t {
    let mut r = acc;
    std::arch::asm!(
        "fmla {r:v}.4s, {b:v}.4s, {a:v}.s[0]",
        r = inout(vreg) r,
        b = in(vreg) b,
        a = in(vreg) a,
        options(pure, nomem, nostack, preserves_flags)
    );
    r
}

/// NEON, one row of A against every panel of B: the tile's arithmetic for a single row (the
/// same `fma` chain per output and the same epilogue), without computing seven padding rows.
/// Three panels at a time keep nine independent chains in flight.
#[cfg(target_arch = "aarch64")]
#[allow(clippy::too_many_arguments)]
#[target_feature(enable = "neon")]
unsafe fn row_neon(
    arow: &[f32],
    bp: &[f32],
    n: usize,
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    use std::arch::aarch64::*;
    let panels = n.div_ceil(NR);
    assert!(arow.len() >= k && bp.len() >= panels * k * NR && out.len() >= n && k > 0);
    assert!(bias.is_none_or(|b| b.len() >= n));
    let valpha = vdupq_n_f32(alpha);
    let mut p0 = 0;
    while p0 < panels {
        let g = 3.min(panels - p0);
        let mut res = [[0.0f32; NR]; 3];
        let mut kb = 0;
        while kb < k {
            let ke = k.min(kb + bk);
            let z = vdupq_n_f32(0.0);
            let mut acc = [[z; 3]; 3];
            for kk in kb..ke {
                let av = *arow.get_unchecked(kk);
                for (q, accq) in acc.iter_mut().enumerate().take(g) {
                    let b = bp.as_ptr().add((p0 + q) * k * NR + kk * NR);
                    accq[0] = fma_by_first(accq[0], vld1q_f32(b), av);
                    accq[1] = fma_by_first(accq[1], vld1q_f32(b.add(4)), av);
                    accq[2] = fma_by_first(accq[2], vld1q_f32(b.add(8)), av);
                }
            }
            for q in 0..g {
                let j0 = (p0 + q) * NR;
                let nr = NR.min(n - j0);
                for c in 0..3 {
                    let dst = res[q].as_mut_ptr().add(4 * c);
                    let v = if kb == 0 {
                        match bias {
                            Some(b) => {
                                let mut t = [0.0f32; 4];
                                for (l, tl) in t.iter_mut().enumerate() {
                                    if 4 * c + l < nr {
                                        *tl = b[j0 + 4 * c + l];
                                    }
                                }
                                vfmaq_f32(vld1q_f32(t.as_ptr()), acc[q][c], valpha)
                            }
                            None => vmulq_f32(acc[q][c], valpha),
                        }
                    } else {
                        vfmaq_f32(vld1q_f32(dst), acc[q][c], valpha)
                    };
                    vst1q_f32(dst, v);
                }
            }
            kb = ke;
        }
        for (q, r) in res.iter().enumerate().take(g) {
            let j0 = (p0 + q) * NR;
            let nr = NR.min(n - j0);
            out[j0..j0 + nr].copy_from_slice(&r[..nr]);
        }
        p0 += g;
    }
}

/// x86, one row of A against every panel of B: per output the tile's arithmetic (the same `fmadd`
/// chain from +0 inside each K block and the same block combination), generic over `super::x86`.
/// Columns 0..7 of a panel in a 256-bit accumulator, 8..11 in a 128-bit one, four panels at a
/// time: the chains are sequential, so a step takes the latency of one `fmadd` (four cycles) and
/// eight of them fit in it. A partial last panel computes its padded columns (B's panels are zero padded, the bias
/// is padded with zeros) in a scratch row and copies only the real ones.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn row_x86<V: super::x86::Simd>(
    arow: &[f32],
    bp: &[f32],
    n: usize,
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    const G: usize = 4;
    let panels = n.div_ceil(NR);
    assert!(arow.len() >= k && bp.len() >= panels * k * NR && out.len() >= n && k > 0);
    assert!(bias.is_none_or(|b| b.len() >= n));
    let (va8, va4) = (V::set1_f(alpha), V::set1_q(alpha));
    let mut p0 = 0;
    while p0 < panels {
        let g = G.min(panels - p0);
        let mut res = [[0.0f32; NR]; G];
        let mut bpad = [[0.0f32; NR]; G];
        if let Some(b) = bias {
            for q in 0..g {
                let j0 = (p0 + q) * NR;
                let nr = NR.min(n - j0);
                bpad[q][..nr].copy_from_slice(&b[j0..j0 + nr]);
            }
        }
        let mut kb = 0;
        while kb < k {
            let ke = k.min(kb + bk);
            let mut w = [V::zero_f(); G];
            let mut t = [V::zero_q(); G];
            for kk in kb..ke {
                let av8 = V::set1_f(*arow.as_ptr().add(kk));
                let av4 = V::set1_q(*arow.as_ptr().add(kk));
                for q in 0..g {
                    let b = bp.as_ptr().add((p0 + q) * k * NR + kk * NR);
                    w[q] = V::fmadd_f(av8, V::loadu_f(b), w[q]);
                    t[q] = V::fmadd_q(av4, V::loadu_q(b.add(8)), t[q]);
                }
            }
            for q in 0..g {
                let d = res[q].as_mut_ptr();
                let (r8, r4) = if kb > 0 {
                    (
                        V::fmadd_f(w[q], va8, V::loadu_f(d)),
                        V::fmadd_q(t[q], va4, V::loadu_q(d.add(8))),
                    )
                } else if bias.is_some() {
                    let bq = bpad[q].as_ptr();
                    (
                        V::fmadd_f(w[q], va8, V::loadu_f(bq)),
                        V::fmadd_q(t[q], va4, V::loadu_q(bq.add(8))),
                    )
                } else {
                    (V::mul_f(w[q], va8), V::mul_q(t[q], va4))
                };
                V::storeu_f(d, r8);
                V::storeu_q(d.add(8), r4);
            }
            kb = ke;
        }
        for (q, r) in res.iter().enumerate().take(g) {
            let j0 = (p0 + q) * NR;
            let nr = NR.min(n - j0);
            out[j0..j0 + nr].copy_from_slice(&r[..nr]);
        }
        p0 += g;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn row_avx2(
    arow: &[f32],
    bp: &[f32],
    n: usize,
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    row_x86::<super::x86::Avx2>(arow, bp, n, k, bk, alpha, bias, out)
}

/// Rows `[0, m)` of `C = alpha * A * B (+ bias)` from B packed by `pack_b`; `apanel` is scratch.
#[allow(clippy::too_many_arguments)]
fn sgemm_rows(
    a: &[f32],
    lda: usize,
    trans_a: bool,
    bp: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    simd: bool,
    apanel: &mut Vec<f32>,
) {
    let panels = n.div_ceil(NR);
    let f = features();
    let _ = (simd, f);
    #[cfg(target_arch = "arm")]
    if simd && f.neon && k > 0 {
        let identity = alpha == 1.0 && bias.is_none();
        // SAFETY: NEON (and VFPv4 when it says so) was detected at run time; bounds are asserted
        // inside.
        unsafe {
            super::neon32::sgemm(
                f.vfpv4,
                a,
                lda,
                trans_a,
                bp,
                out,
                m,
                n,
                k,
                bk,
                identity,
                |res, acc, first, j| combine(res, acc, alpha, first, bias.map(|b| b[j])),
            )
        };
        return;
    }
    let mut row: Vec<f32> = Vec::new();
    for i0 in (0..m).step_by(MR) {
        let mr = MR.min(m - i0);
        // one or two rows left: row by row instead of a mostly padded tile
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        if simd && mr <= 2 && k > 0 && (cfg!(target_arch = "aarch64") || f.avx2_fma) {
            for r in i0..i0 + mr {
                let row: &[f32] = if trans_a {
                    row.clear();
                    row.extend((0..k).map(|kk| a[kk * lda + r]));
                    &row
                } else {
                    &a[r * lda..r * lda + k]
                };
                let o = &mut out[r * n..];
                // SAFETY: NEON (on Arm) or AVX2 and FMA (on x86, checked above) were detected at
                // run time; bounds are asserted inside.
                #[cfg(target_arch = "aarch64")]
                unsafe {
                    row_neon(row, bp, n, k, bk, alpha, bias, o)
                };
                #[cfg(target_arch = "x86_64")]
                unsafe {
                    row_avx2(row, bp, n, k, bk, alpha, bias, o)
                };
            }
            continue;
        }
        let _ = &mut row;
        #[cfg(target_arch = "x86_64")]
        if simd && f.avx2_fma && k > 0 {
            // With few panels of B the copy of A costs as much as the product: full tiles then
            // read A in place. With many it is cheap and keeps A in one stream.
            let ta = if mr == MR && !trans_a && panels <= 8 {
                TileA {
                    a: &a[i0 * lda..],
                    row: lda,
                    step: 1,
                }
            } else {
                apanel.resize(k * MR, 0.0);
                pack_a(a, lda, trans_a, i0, mr, k, apanel);
                TileA {
                    a: apanel,
                    row: 1,
                    step: MR,
                }
            };
            for p in 0..panels {
                let j0 = p * NR;
                let nr = NR.min(n - j0);
                let bpp = &bp[p * k * NR..(p + 1) * k * NR];
                let bias_p = bias.map(|b| &b[j0..]);
                let o = &mut out[i0 * n + j0..];
                // SAFETY: the CPU has the kernel's features (checked at run time); slice bounds
                // are asserted inside.
                unsafe {
                    if f.avx512_vnni {
                        tile_avx512(ta, bpp, k, bk, alpha, bias_p, o, n, mr, nr)
                    } else {
                        tile_avx2(ta, bpp, k, bk, alpha, bias_p, o, n, mr, nr)
                    }
                };
            }
            continue;
        }
        apanel.resize(k * MR, 0.0);
        pack_a(a, lda, trans_a, i0, mr, k, apanel);
        for p in 0..panels {
            let j0 = p * NR;
            let nr = NR.min(n - j0);
            let bpp = &bp[p * k * NR..(p + 1) * k * NR];
            let bias_p = bias.map(|b| &b[j0..]);
            let o = &mut out[i0 * n + j0..];
            #[cfg(target_arch = "aarch64")]
            if simd {
                // SAFETY: NEON was detected at run time; slice bounds are asserted inside.
                unsafe { tile_neon(apanel, bpp, k, bk, alpha, bias_p, o, n, mr, nr) };
                continue;
            }
            tile_plain(apanel, bpp, k, bk, alpha, bias_p, o, n, mr, nr);
        }
    }
}

/// Columns per block of the direct kernel (no packing).
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
const DN: usize = 8;

/// Whether [`sgemm_direct`] takes a product: one K block (`k <= bk`), N a multiple of [`DN`], and
/// K short enough that packing A and B costs more than reading them in place.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn direct_fits(n: usize, k: usize, bk: usize) -> bool {
    k > 0 && k <= bk && k <= 64 && n >= DN && n.is_multiple_of(DN)
}

/// Rows `[0, m)` of `C = alpha * A * B (+ bias)` with A (`m x k`, row stride `lda`) and B
/// (`k x n`, row-major) read in place, for one K block. Per element the tile's arithmetic: one
/// fma chain from +0 over increasing K, then `acc * alpha` or `fma(acc, alpha, bias)`. The
/// portable twin of `direct_rows_neon` (the tests' reference; without NEON the packed tiles run,
/// which compute the same).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn direct_rows_plain(
    a: &[f32],
    lda: usize,
    b: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    k: usize,
    alpha: f32,
    bias: Option<&[f32]>,
) {
    for r in 0..m {
        let ar = &a[r * lda..r * lda + k];
        for j in 0..n {
            let mut acc = 0.0f32;
            for (kk, &x) in ar.iter().enumerate() {
                acc = crate::ops::simd::exact_fma(x, b[kk * n + j], acc);
            }
            let mut res = 0.0f32;
            combine(&mut res, acc, alpha, true, bias.map(|bb| bb[j]));
            out[r * n + j] = res;
        }
    }
}

/// NEON: `R` rows by 8 columns in registers; A is loaded four K values at a time per row and used
/// by lane, B rows straight from the row-major matrix. The fma per step is `tile_neon`'s
/// (`vfmaq_laneq_f32(acc, b, a)`, one rounding), the epilogue its first-block one.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(clippy::too_many_arguments)]
unsafe fn direct_block_neon<const R: usize>(
    a: *const f32,
    lda: usize,
    b: *const f32,
    out: *mut f32,
    n: usize,
    k: usize,
    alpha: f32,
    bias: Option<&[f32]>,
) {
    use std::arch::aarch64::*;
    let valpha = vdupq_n_f32(alpha);
    let k4 = k / 4 * 4;
    let mut j0 = 0;
    while j0 < n {
        let z = vdupq_n_f32(0.0);
        let mut acc = [[z; 2]; R];
        let mut kk = 0;
        while kk < k4 {
            let mut av = [z; R];
            for (r, v) in av.iter_mut().enumerate() {
                *v = vld1q_f32(a.add(r * lda + kk));
            }
            macro_rules! step {
                ($l:expr) => {
                    let bq = b.add((kk + $l) * n + j0);
                    let b0 = vld1q_f32(bq);
                    let b1 = vld1q_f32(bq.add(4));
                    for r in 0..R {
                        acc[r][0] = vfmaq_laneq_f32::<$l>(acc[r][0], b0, av[r]);
                        acc[r][1] = vfmaq_laneq_f32::<$l>(acc[r][1], b1, av[r]);
                    }
                };
            }
            step!(0);
            step!(1);
            step!(2);
            step!(3);
            kk += 4;
        }
        while kk < k {
            let bq = b.add(kk * n + j0);
            let b0 = vld1q_f32(bq);
            let b1 = vld1q_f32(bq.add(4));
            for r in 0..R {
                let av = *a.add(r * lda + kk);
                acc[r][0] = fma_by_first(acc[r][0], b0, av);
                acc[r][1] = fma_by_first(acc[r][1], b1, av);
            }
            kk += 1;
        }
        for (r, accr) in acc.iter().enumerate() {
            for (c, &v) in accr.iter().enumerate() {
                let res = match bias {
                    Some(bb) => vfmaq_f32(vld1q_f32(bb.as_ptr().add(j0 + 4 * c)), v, valpha),
                    None => vmulq_f32(v, valpha),
                };
                vst1q_f32(out.add(r * n + j0 + 4 * c), res);
            }
        }
        j0 += DN;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
#[allow(clippy::too_many_arguments)]
unsafe fn direct_rows_neon(
    a: &[f32],
    lda: usize,
    b: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    k: usize,
    alpha: f32,
    bias: Option<&[f32]>,
) {
    assert!(n.is_multiple_of(DN) && k > 0 && lda >= k);
    assert!(m == 0 || (a.len() >= (m - 1) * lda + k && out.len() >= m * n));
    assert!(b.len() >= k * n && bias.is_none_or(|bb| bb.len() >= n));
    let (pa, pb, po) = (a.as_ptr(), b.as_ptr(), out.as_mut_ptr());
    let mut r = 0;
    while r + 8 <= m {
        direct_block_neon::<8>(pa.add(r * lda), lda, pb, po.add(r * n), n, k, alpha, bias);
        r += 8;
    }
    while r < m {
        direct_block_neon::<1>(pa.add(r * lda), lda, pb, po.add(r * n), n, k, alpha, bias);
        r += 1;
    }
}

/// x86: `R` rows by one vector of columns (`js`: which columns), generic over `super::wide`; B rows
/// straight from the row-major matrix, each A value broadcast. Per output exactly [`direct_rows_plain`]'s
/// arithmetic: `acc = fmadd(a[r][kk], b[kk][j], acc)` from +0 over increasing K (`fmadd`: one
/// rounding, as `mul_add`), then `fmadd(acc, alpha, bias)` or `mul(acc, alpha)`.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn direct_block_x86<V: super::wide::Wide, const R: usize>(
    a: *const f32,
    lda: usize,
    b: *const f32,
    out: *mut f32,
    n: usize,
    js: &std::ops::Range<usize>,
    k: usize,
    alpha: f32,
    bias: Option<&[f32]>,
) {
    let valpha = V::set1_f(alpha);
    let mut j0 = js.start;
    while j0 < js.end {
        let mut acc = [V::zero_f(); R];
        for kk in 0..k {
            let bv = V::loadu_f(b.add(kk * n + j0));
            for (r, ar) in acc.iter_mut().enumerate() {
                *ar = V::fmadd_f(V::set1_f(*a.add(r * lda + kk)), bv, *ar);
            }
        }
        for (r, &v) in acc.iter().enumerate() {
            let res = match bias {
                Some(bb) => V::fmadd_f(v, valpha, V::loadu_f(bb.as_ptr().add(j0))),
                None => V::mul_f(v, valpha),
            };
            V::storeu_f(out.add(r * n + j0), res);
        }
        j0 += V::W;
    }
}

/// Rows `[0, m)`, columns `js` (whole vectors), by [`direct_block_x86`] (bounds as in
/// `direct_rows_neon`).
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn direct_rows_x86<V: super::wide::Wide>(
    a: &[f32],
    lda: usize,
    b: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    js: std::ops::Range<usize>,
    k: usize,
    alpha: f32,
    bias: Option<&[f32]>,
) {
    assert!(js.len().is_multiple_of(V::W) && js.end <= n && k > 0 && lda >= k);
    assert!(m == 0 || (a.len() >= (m - 1) * lda + k && out.len() >= m * n));
    assert!(b.len() >= k * n && bias.is_none_or(|bb| bb.len() >= n));
    let (pa, pb, po) = (a.as_ptr(), b.as_ptr(), out.as_mut_ptr());
    let mut r = 0;
    while r + 8 <= m {
        direct_block_x86::<V, 8>(
            pa.add(r * lda),
            lda,
            pb,
            po.add(r * n),
            n,
            &js,
            k,
            alpha,
            bias,
        );
        r += 8;
    }
    while r < m {
        direct_block_x86::<V, 1>(
            pa.add(r * lda),
            lda,
            pb,
            po.add(r * n),
            n,
            &js,
            k,
            alpha,
            bias,
        );
        r += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[allow(clippy::too_many_arguments)]
unsafe fn direct_rows_avx2(
    a: &[f32],
    lda: usize,
    b: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    k: usize,
    alpha: f32,
    bias: Option<&[f32]>,
) {
    direct_rows_x86::<super::x86::Avx2>(a, lda, b, out, m, n, 0..n, k, alpha, bias)
}

/// Sixteen columns at a time, a last block of eight by the 256-bit kernel.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma,avx512f,avx512bw,avx512dq,avx512vl,avx512vnni")]
#[allow(clippy::too_many_arguments)]
unsafe fn direct_rows_avx512(
    a: &[f32],
    lda: usize,
    b: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    k: usize,
    alpha: f32,
    bias: Option<&[f32]>,
) {
    let w = n / 16 * 16;
    direct_rows_x86::<super::wide::Avx512>(a, lda, b, out, m, n, 0..w, k, alpha, bias);
    direct_rows_x86::<super::x86::Avx2>(a, lda, b, out, m, n, w..n, k, alpha, bias)
}

/// Whether this CPU has a direct kernel (and SIMD is on).
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
fn direct_on() -> bool {
    let f = features();
    (cfg!(target_arch = "aarch64") && f.neon) || (cfg!(target_arch = "x86_64") && f.avx2_fma)
}

/// The direct kernel of this CPU. Safety: only when [`direct_on`]; bounds are asserted inside.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[allow(clippy::too_many_arguments)]
unsafe fn direct_rows(
    a: &[f32],
    lda: usize,
    b: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    k: usize,
    alpha: f32,
    bias: Option<&[f32]>,
) {
    #[cfg(target_arch = "aarch64")]
    direct_rows_neon(a, lda, b, out, m, n, k, alpha, bias);
    #[cfg(target_arch = "x86_64")]
    if features().avx512_vnni {
        direct_rows_avx512(a, lda, b, out, m, n, k, alpha, bias);
    } else {
        direct_rows_avx2(a, lda, b, out, m, n, k, alpha, bias);
    }
}

/// [`direct_rows`] on its rows split over threads, as [`sgemm_packed_mt`] splits.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[allow(clippy::too_many_arguments)]
fn sgemm_direct(
    a: &[f32],
    b: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    k: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    workers: &mut Workers,
) {
    let t = super::threads_for(
        workers.threads(),
        m.div_ceil(MR),
        m * n * k,
        super::FLOAT_WORK_PER_THREAD,
    );
    // SAFETY (both calls): the caller checks `direct_on`; bounds are asserted inside.
    if t <= 1 {
        unsafe { direct_rows(a, k, b, out, m, n, k, alpha, bias) };
        return;
    }
    let rows = super::units_per_task(m.div_ceil(MR), t) * MR;
    workers.for_chunks(t, out, rows * n, &|ci, chunk| {
        let r0 = ci * rows;
        let mr = chunk.len() / n;
        unsafe { direct_rows(&a[r0 * k..], k, b, chunk, mr, n, k, alpha, bias) };
    });
}

/// Whether the SIMD tiles are used (`LJ_INFER_NO_SIMD=1` turns them off).
fn simd_on() -> bool {
    let f = features();
    f.neon || f.avx2_fma
}

/// Splits rows of one product over threads when it is big enough to pay for them.
#[allow(clippy::too_many_arguments)]
fn sgemm_packed_mt(
    a: &[f32],
    lda: usize,
    bp: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    workers: &mut Workers,
    simd: bool,
) {
    let t = super::threads_for(
        workers.threads(),
        m.div_ceil(MR),
        m * n * k,
        super::FLOAT_WORK_PER_THREAD,
    );
    if t <= 1 || n == 0 {
        sgemm_rows(
            a,
            lda,
            false,
            bp,
            out,
            m,
            n,
            k,
            bk,
            alpha,
            bias,
            simd,
            &mut Vec::new(),
        );
        return;
    }
    let rows = super::units_per_task(m.div_ceil(MR), t) * MR;
    workers.for_chunks(t, out, rows * n, &|ci, chunk| {
        let r0 = ci * rows;
        let mr = chunk.len() / n;
        sgemm_rows(
            &a[r0 * lda..],
            lda,
            false,
            bp,
            chunk,
            mr,
            n,
            k,
            bk,
            alpha,
            bias,
            simd,
            &mut Vec::new(),
        )
    });
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn sgemm_plain(
    a: &[f32],
    lda: usize,
    b: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
) {
    let mut bp = Vec::new();
    pack_b(b, k, n, &mut bp);
    sgemm_rows(
        a,
        lda,
        false,
        &bp,
        out,
        m,
        n,
        k,
        bk,
        alpha,
        bias,
        false,
        &mut Vec::new(),
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg(test)]
fn sgemm_mt(
    a: &[f32],
    lda: usize,
    b: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    k: usize,
    bk: usize,
    alpha: f32,
    bias: Option<&[f32]>,
    threads: usize,
) {
    let mut bp = Vec::new();
    pack_b(b, k, n, &mut bp);
    sgemm_packed_mt(
        a,
        lda,
        &bp,
        out,
        m,
        n,
        k,
        bk,
        alpha,
        bias,
        &mut Workers::new(threads),
        simd_on(),
    )
}

fn transpose2(src: &[f32], rows: usize, cols: usize, dst: &mut Vec<f32>) {
    dst.clear();
    dst.resize(rows * cols, 0.0);
    for r in 0..rows {
        for c in 0..cols {
            dst[c * rows + r] = src[r * cols + c];
        }
    }
}

/// Batch dims of a MatMul operand (all but the last two; 1-D operands are promoted).
fn mat_dims(shape: &[usize], is_b: bool) -> (Vec<usize>, usize, usize) {
    match shape.len() {
        0 => (vec![], 1, 1),
        1 => {
            if is_b {
                (vec![], shape[0], 1)
            } else {
                (vec![], 1, shape[0])
            }
        }
        r => (shape[..r - 2].to_vec(), shape[r - 2], shape[r - 1]),
    }
}

/// Float MatMul / FusedMatMul. `packed_b`: B is a constant 2-D initializer (ORT pre-packs it).
#[allow(clippy::too_many_arguments)]
pub(crate) fn matmul(
    a: &Tensor,
    b: &Tensor,
    alpha: f32,
    trans_a: bool,
    trans_b: bool,
    packed_b: bool,
    pre: Option<&FloatB>,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    gemm_like(a, b, None, alpha, trans_a, trans_b, packed_b, pre, ctx)
}

/// A constant 2-D float B prepared at load time: packed once, and when it is mostly zeros and has
/// no negative or non-finite values, its non-zeros per column for an exact sparse product.
#[derive(Debug)]
pub(crate) struct FloatB {
    k: usize,
    n: usize,
    packed: Vec<f32>,
    sparse: Option<SparseB>,
}

/// Non-zeros of B by column and K block (`MLAS_SGEMM_PACKED_STRIDEK` = 256): for column `j`,
/// block `t`, entries `idx[span[j * blocks + t]] ..`.
#[derive(Debug)]
struct SparseB {
    blocks: usize,
    span: Vec<(u32, u32)>,
    kk: Vec<u32>,
    val: Vec<f32>,
}

/// K block of a packed B.
const PACKED_BK: usize = 256;

impl FloatB {
    pub(crate) fn prepare(b: &Tensor, trans_b: bool) -> Option<FloatB> {
        let Data::F32(bv) = &b.data else { return None };
        let (r, c) = (b.shape[0], b.shape[1]);
        let mut tb = Vec::new();
        let (bm, k, n): (&[f32], usize, usize) = if trans_b {
            transpose2(bv, r, c, &mut tb);
            (&tb, c, r)
        } else {
            (bv, r, c)
        };
        let mut packed = Vec::new();
        pack_b(bm, k, n, &mut packed);
        let nonzero = bm.iter().filter(|&&v| v != 0.0).count();
        let clean = bm.iter().all(|&v| v.is_finite() && v >= 0.0);
        let sparse = (clean && nonzero * 4 <= bm.len() && k > 0).then(|| {
            let blocks = k.div_ceil(PACKED_BK);
            let (mut span, mut kk, mut val) = (Vec::new(), Vec::new(), Vec::new());
            for j in 0..n {
                for t in 0..blocks {
                    let s = kk.len() as u32;
                    for x in t * PACKED_BK..((t + 1) * PACKED_BK).min(k) {
                        let v = bm[x * n + j];
                        if v != 0.0 {
                            kk.push(x as u32);
                            val.push(v);
                        }
                    }
                    span.push((s, kk.len() as u32));
                }
            }
            SparseB {
                blocks,
                span,
                kk,
                val,
            }
        });
        Some(FloatB {
            k,
            n,
            packed,
            sparse,
        })
    }
}

/// `C = alpha * A * B (+ bias)` from the non-zeros of B, with the dense kernel's exact chain:
/// per K block an fma chain from +0 over increasing K, then the same block combination. Skipping
/// a zero `b` changes nothing because every product is `+0` or positive: A has no negative or
/// non-finite values (checked by the caller) and neither has B, so the chain never holds `-0`
/// and `acc + (+-0) = acc`. Only used with `alpha == 1`.
#[inline(always)]
fn sgemm_sparse_body(
    a: &[f32],
    sp: &SparseB,
    n: usize,
    k: usize,
    rows: usize,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    // R rows at a time, interleaved (K-major) so the R independent chains run side by side; each
    // chain is unchanged.
    const R: usize = 8;
    let mut at = vec![0.0f32; k * R];
    let mut i0 = 0;
    while i0 < rows {
        let rr = R.min(rows - i0);
        for r in 0..rr {
            for (x, &v) in a[(i0 + r) * k..(i0 + r + 1) * k].iter().enumerate() {
                at[x * R + r] = v;
            }
        }
        for j in 0..n {
            let mut res = [0.0f32; R];
            for t in 0..sp.blocks {
                let (s, e) = sp.span[j * sp.blocks + t];
                let mut acc = [0.0f32; R];
                for x in s as usize..e as usize {
                    let (kk, v) = (sp.kk[x] as usize, sp.val[x]);
                    let col: &[f32; R] = at[kk * R..kk * R + R].try_into().expect("R");
                    for r in 0..R {
                        acc[r] = fma(col[r], v, acc[r]);
                    }
                }
                for r in 0..R {
                    combine(&mut res[r], acc[r], 1.0, t == 0, bias.map(|b| b[j]));
                }
            }
            for r in 0..rr {
                out[(i0 + r) * n + j] = res[r];
            }
        }
        i0 += rr;
    }
}

super::simd::fma_compiled! {
    /// [`sgemm_sparse_body`], with fused instructions where the CPU has them.
    fn sgemm_sparse / sgemm_sparse_fma = sgemm_sparse_body(
        a: &[f32],
        sp: &SparseB,
        n: usize,
        k: usize,
        rows: usize,
        bias: Option<&[f32]>,
        out: &mut [f32],
    )
}

/// No negative or non-finite value (`-0` allowed): the condition of [`sgemm_sparse`].
fn all_non_negative(a: &[f32]) -> bool {
    a.chunks(1024).all(|c| {
        c.iter().fold(true, |ok, &x| {
            let b = x.to_bits();
            ok & (b < 0x7f80_0000 || b == 0x8000_0000)
        })
    })
}

/// MatMul + bias Add fused the way ORT's `Gemm` computes it (bias first, beta = 1).
pub(crate) fn matmul_bias(
    a: &Tensor,
    b: &Tensor,
    bias: &Tensor,
    pre: Option<&FloatB>,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    gemm_like(a, b, Some(bias), 1.0, false, false, true, pre, ctx)
}

#[allow(clippy::too_many_arguments)]
fn gemm_like(
    a: &Tensor,
    b: &Tensor,
    bias: Option<&Tensor>,
    alpha: f32,
    trans_a: bool,
    trans_b: bool,
    packed_b: bool,
    pre: Option<&FloatB>,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let (Data::F32(av), Data::F32(bv)) = (&a.data, &b.data) else {
        return rt(format!(
            "MatMul needs float inputs, got {:?} and {:?}",
            a.dtype(),
            b.dtype()
        ));
    };
    let (abatch, ar, ac) = mat_dims(&a.shape, false);
    let (bbatch, br, bc) = mat_dims(&b.shape, true);
    let (m, k) = if trans_a { (ac, ar) } else { (ar, ac) };
    let (kb, n) = if trans_b { (bc, br) } else { (br, bc) };
    if k != kb {
        return rt(format!(
            "MatMul shapes {:?} and {:?} do not agree",
            a.shape, b.shape
        ));
    }
    let batch = broadcast_shapes(&[&abatch, &bbatch])?;
    let mut shape = batch.clone();
    if a.shape.len() >= 2 {
        shape.push(m);
    }
    if b.shape.len() >= 2 {
        shape.push(n);
    }
    if a.shape.len() < 2 && b.shape.len() < 2 && (a.shape.len() == 1 || b.shape.len() == 1) {
        // vector . vector -> scalar
    }
    let bias_v = match bias {
        Some(t) => {
            let Data::F32(v) = &t.data else {
                return rt("Gemm bias must be float");
            };
            if v.len() != n {
                return rt("Gemm bias length differs from N");
            }
            Some(&v[..])
        }
        None => None,
    };
    let nb = numel(&batch)?;
    let total = numel(&shape)?;
    // every element is written when K > 0 (the first K block stores)
    let mut out = if k > 0 {
        ctx.pool.f32_dirty(total)
    } else {
        ctx.pool.f32(total)
    };
    let bk = sgemm_block_k(m, n, k, packed_b, trans_a, alpha);
    let a_mat = ar * ac;
    let b_mat = br * bc;
    let a_bst = super::broadcast::bstrides(&abatch, &batch);
    let b_bst = super::broadcast::bstrides(&bbatch, &batch);
    let simd = simd_on();
    let b_shared = bbatch.iter().product::<usize>() == 1;
    let mut tb = Vec::new();
    let mut bp = Vec::new();
    let pre = pre.filter(|p| p.k == k && p.n == n && b_shared && b.shape.len() == 2);
    if let Some(p) = pre {
        if let Some(sp) = &p.sparse {
            if alpha == 1.0
                && !trans_a
                && a.shape.len() >= 2
                && bk == PACKED_BK
                && all_non_negative(av)
            {
                sgemm_sparse(av, sp, n, k, nb * m, bias_v, &mut out);
                return Ok(Tensor {
                    shape,
                    data: Data::F32(out),
                });
            }
        }
    }
    // short K and N in whole 8-column blocks: A and B read in place, no packing
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    if simd
        && direct_on()
        && b_shared
        && !trans_a
        && !trans_b
        && a.shape.len() >= 2
        && b.shape.len() == 2
        && direct_fits(n, k, bk)
    {
        sgemm_direct(
            av,
            &bv[..b_mat],
            &mut out,
            nb * m,
            n,
            k,
            alpha,
            bias_v,
            ctx.workers,
        );
        return Ok(Tensor {
            shape,
            data: Data::F32(out),
        });
    }
    if pre.is_some() {
        // packed at load
    } else if b_shared {
        let bm: &[f32] = if trans_b {
            transpose2(&bv[..b_mat], br, bc, &mut tb);
            &tb
        } else {
            &bv[..b_mat]
        };
        pack_b(bm, k, n, &mut bp);
    }
    // B shared by every batch and A not transposed: the batch folds into M (what ORT does).
    let bp: &[f32] = match pre {
        Some(p) => &p.packed,
        None => &bp,
    };
    if b_shared && !trans_a && a.shape.len() >= 2 {
        sgemm_packed_mt(
            av,
            k,
            bp,
            &mut out,
            nb * m,
            n,
            k,
            bk,
            alpha,
            bias_v,
            ctx.workers,
            simd,
        );
        return Ok(Tensor {
            shape,
            data: Data::F32(out),
        });
    }
    // Batch by batch; A offsets per batch, B packed once when shared.
    let mut offs = Vec::with_capacity(nb);
    let mut idx = vec![0usize; batch.len()];
    for _ in 0..nb {
        let (mut ao, mut bo) = (0usize, 0usize);
        for d in 0..batch.len() {
            ao += idx[d] * a_bst[d];
            bo += idx[d] * b_bst[d];
        }
        offs.push((ao, bo));
        for d in (0..batch.len()).rev() {
            idx[d] += 1;
            if idx[d] < batch[d] {
                break;
            }
            idx[d] = 0;
        }
    }
    let lda = if trans_a { m } else { k };
    // each batch's A and B read in place (attention's products: K <= 64, N a multiple of 8)
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    let direct = simd && direct_on() && !trans_a && !trans_b && direct_fits(n, k, bk);
    let run = |range: std::ops::Range<usize>, out: &mut [f32]| {
        let mut apanel = Vec::new();
        let mut own_bp = Vec::new();
        let mut own_tb = Vec::new();
        for (i, bi) in range.enumerate() {
            let (ao, bo) = offs[bi];
            let am = &av[ao * a_mat..(ao + 1) * a_mat];
            #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
            if direct {
                let bm = &bv[bo * b_mat..(bo + 1) * b_mat];
                let o = &mut out[i * m * n..(i + 1) * m * n];
                // SAFETY: `direct_on` was checked; bounds are asserted inside.
                unsafe { direct_rows(am, k, bm, o, m, n, k, alpha, bias_v) };
                continue;
            }
            let bpp: &[f32] = if b_shared {
                bp
            } else {
                let bm = &bv[bo * b_mat..(bo + 1) * b_mat];
                let bm: &[f32] = if trans_b {
                    transpose2(bm, br, bc, &mut own_tb);
                    &own_tb
                } else {
                    bm
                };
                pack_b(bm, k, n, &mut own_bp);
                &own_bp
            };
            sgemm_rows(
                am,
                lda,
                trans_a,
                bpp,
                &mut out[i * m * n..(i + 1) * m * n],
                m,
                n,
                k,
                bk,
                alpha,
                bias_v,
                simd,
                &mut apanel,
            );
        }
    };
    let t = super::threads_for(
        ctx.threads,
        nb,
        nb * m * n * k,
        super::FLOAT_WORK_PER_THREAD,
    );
    if t <= 1 || m * n == 0 {
        run(0..nb, &mut out);
    } else {
        let per = super::units_per_task(nb, t);
        ctx.workers
            .for_chunks(t, &mut out, per * m * n, &|ci, chunk| {
                let start = ci * per;
                let cnt = chunk.len() / (m * n);
                run(start..start + cnt, chunk)
            });
    }
    Ok(Tensor {
        shape,
        data: Data::F32(out),
    })
}

/// Buffers a [`MatKernel`] reuses from one product to the next.
#[derive(Default)]
pub(crate) struct Panels {
    a: Vec<f32>,
    b: Vec<f32>,
}

/// One `m x k` by `k x n` float product as [`matmul`] computes each matrix of a batch (neither
/// side constant or transposed, alpha 1).
pub(crate) struct MatKernel {
    m: usize,
    n: usize,
    k: usize,
    bk: usize,
    simd: bool,
    #[cfg_attr(
        not(any(target_arch = "aarch64", target_arch = "x86_64")),
        allow(dead_code)
    )]
    direct: bool,
}

impl MatKernel {
    pub(crate) fn new(m: usize, n: usize, k: usize) -> MatKernel {
        let bk = sgemm_block_k(m, n, k, false, false, 1.0);
        let simd = simd_on();
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        let direct = simd && direct_on() && direct_fits(n, k, bk);
        #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
        let direct = false;
        MatKernel {
            m,
            n,
            k,
            bk,
            simd,
            direct,
        }
    }

    /// `out = a * b`, A with row stride `lda`.
    pub(crate) fn run(&self, a: &[f32], lda: usize, b: &[f32], out: &mut [f32], p: &mut Panels) {
        let &MatKernel { m, n, k, bk, .. } = self;
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        if self.direct {
            // SAFETY: `direct_on` was checked; bounds are asserted inside.
            unsafe { direct_rows(a, lda, b, out, m, n, k, 1.0, None) };
            return;
        }
        pack_b(b, k, n, &mut p.b);
        let simd = self.simd;
        sgemm_rows(
            a, lda, false, &p.b, out, m, n, k, bk, 1.0, None, simd, &mut p.a,
        );
    }
}

/// Integer operand values as i32.
fn int_values(t: &Tensor) -> Result<Vec<i32>> {
    Ok(match &t.data {
        Data::U8(v) => v.iter().map(|&x| i32::from(x)).collect(),
        Data::I8(v) => v.iter().map(|&x| i32::from(x)).collect(),
        _ => {
            return rt(format!(
                "MatMulInteger needs 8-bit inputs, got {:?}",
                t.dtype()
            ))
        }
    })
}

/// A zero point as one value per column (a scalar is repeated).
fn zero_points(t: Option<&Tensor>, n: usize) -> Result<Vec<i32>> {
    match t {
        None => Ok(vec![0; n.max(1)]),
        Some(z) => {
            let v = int_values(z)?;
            if v.len() == 1 {
                Ok(vec![v[0]; n.max(1)])
            } else if v.len() == n {
                Ok(v)
            } else {
                rt("MatMulInteger zero point shape is not supported")
            }
        }
    }
}

/// A constant B prepared at load time: centred (`b - zb`, which must fit in int8), packed for the
/// int8 GEMM, with each column's sum.
#[derive(Debug)]
pub(crate) struct IntB {
    pb: PackedB,
    colsum: Vec<i32>,
}

impl IntB {
    /// `None` when B is not a constant 2-D 8-bit tensor with a constant zero point, or the centred
    /// values leave int8 (then the generic path runs).
    pub(crate) fn prepare(b: Option<&Tensor>, zb: Option<&Tensor>, zb_given: bool) -> Option<IntB> {
        let b = b?;
        if b.shape.len() != 2 || (zb_given && zb.is_none()) {
            return None;
        }
        let (k, n) = (b.shape[0], b.shape[1]);
        let zb = zero_points(zb, n).ok()?;
        let bv = int_values(b).ok()?;
        let mut cent = vec![0i8; k * n];
        for kk in 0..k {
            for j in 0..n {
                let v = bv[kk * n + j] - zb[j];
                cent[kk * n + j] = i8::try_from(v).ok()?;
            }
        }
        let colsum = (0..n)
            .map(|j| (0..k).map(|kk| i32::from(cent[kk * n + j])).sum())
            .collect();
        let pb = PackedB::new(n, k, |j, kk| cent[kk * n + j]);
        Some(IntB { pb, colsum })
    }

    pub(crate) fn k(&self) -> usize {
        self.pb.k
    }

    pub(crate) fn n(&self) -> usize {
        self.pb.n
    }

    /// The padded K of the packed rows.
    pub(crate) fn packed_k(&self) -> usize {
        self.pb.kp
    }

    /// Whether rows packed for one matrix fit the other.
    pub(crate) fn same_packing(&self, o: &IntB) -> bool {
        (self.pb.k, self.pb.kp, self.pb.layout) == (o.pb.k, o.pb.kp, o.pb.layout)
    }

    /// Packs `r` rows of uint8 values, for [`IntB::multiply_rows`] with an offset of 128 less
    /// their zero point.
    pub(crate) fn pack_rows(&self, rows: &[u8], r: usize, packed: &mut [i8]) {
        let k = self.pb.k;
        igemm::pack_u8(rows, k, r, k, self.pb.layout, self.pb.kp, packed);
    }

    /// `acc = sum_k (a + off) * b` for `r` packed rows.
    pub(crate) fn multiply_rows(&self, packed: &[i8], r: usize, off: i32, acc: &mut [i32]) {
        let n = self.pb.n;
        if !igemm::gemm_with_offset(packed, r, &self.pb, acc, n, off) && off != 0 {
            for row in acc.chunks_mut(n) {
                add_scaled(row, off, &self.colsum);
            }
        }
    }
}

/// Exact `sum_k (a - za)(b - zb)` with a prepared B.
fn int_gemm_packed(
    a: &Tensor,
    za: Option<&Tensor>,
    ib: &IntB,
    ctx: &mut Ctx,
) -> Result<(Vec<usize>, Vec<i32>)> {
    let (k, n) = (ib.pb.k, ib.pb.n);
    if a.shape.is_empty() || *a.shape.last().unwrap_or(&0) != k {
        return rt(format!(
            "MatMulInteger shapes {:?} and [{k}, {n}] do not agree",
            a.shape
        ));
    }
    let m = a.len() / k.max(1);
    let za = zero_points(za, 1)?;
    if za.len() != 1 {
        return rt("MatMulInteger needs a scalar A zero point");
    }
    let za = za[0];
    let kp = ib.pb.kp;
    let lay = ib.pb.layout;
    // a - za = a' + off, with a' the int8 operand packed below
    let off = match &a.data {
        Data::U8(_) => 128 - za,
        Data::I8(_) => -za,
        _ => {
            return rt(format!(
                "MatMulInteger needs 8-bit inputs, got {:?}",
                a.dtype()
            ))
        }
    };
    // Rows [r0, r0 + rows): pack A, multiply, add the zero-point term; every row on its own, so
    // how the rows are cut between threads never changes a value.
    let part = |r0: usize, pk: &mut [i8], acc: &mut [i32]| {
        let r = acc.len() / n.max(1);
        match &a.data {
            Data::U8(v) => ib.pack_rows(&v[r0 * k..], r, pk),
            Data::I8(v) => igemm::pack_a(&v[r0 * k..(r0 + r) * k], k, r, k, lay, kp, pk),
            _ => unreachable!("checked above"),
        }
        ib.multiply_rows(pk, r, off, acc);
    };
    // scratch from the pool: a fresh allocation per product costs page faults on some systems
    let mut packed = ctx.pool.i8_dirty(igemm::a_len(m, kp));
    let mut out = ctx.pool.i32_dirty(m * n);
    let t = super::threads_for(
        ctx.threads,
        m.div_ceil(igemm::P),
        m * n * k,
        super::INT_WORK_PER_THREAD,
    );
    if m == 0 || n == 0 {
        out.fill(0);
    } else if t <= 1 {
        part(0, &mut packed, &mut out);
    } else {
        let rows = super::units_per_task(m.div_ceil(igemm::P), t) * igemm::P;
        let pks = crate::workers::chunks(&mut packed, rows * kp);
        let outs = crate::workers::chunks(&mut out, rows * n);
        ctx.workers.run(t, outs.len(), &|i| {
            let mut pk = pks[i].lock().unwrap_or_else(|e| e.into_inner());
            let mut o = outs[i].lock().unwrap_or_else(|e| e.into_inner());
            part(i * rows, &mut pk, &mut o)
        });
    }
    ctx.pool.recycle(Data::I8(packed));
    let mut shape = a.shape[..a.shape.len() - 1].to_vec();
    shape.push(n);
    Ok((shape, out))
}

/// `row[j] += off * colsum[j]` (wrapping). The portable twin.
fn add_scaled_plain(row: &mut [i32], off: i32, colsum: &[i32]) {
    for (o, &cs) in row.iter_mut().zip(colsum) {
        *o = o.wrapping_add(off.wrapping_mul(cs));
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn add_scaled_neon(row: &mut [i32], off: i32, colsum: &[i32]) {
    use std::arch::aarch64::*;
    let n = row.len().min(colsum.len());
    let vo = vdupq_n_s32(off);
    let mut j = 0;
    while j + 4 <= n {
        let p = row.as_mut_ptr().add(j);
        vst1q_s32(
            p,
            vmlaq_s32(vld1q_s32(p), vld1q_s32(colsum.as_ptr().add(j)), vo),
        );
        j += 4;
    }
    add_scaled_plain(&mut row[j..n], off, &colsum[j..n]);
}

/// x86 twin of [`add_scaled_plain`], one vector at a time: `mullo_i32` is the wrapping product
/// and `add_i32` the wrapping sum, so each lane is `row[j].wrapping_add(off.wrapping_mul(cs))`.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn add_scaled_x86<V: super::wide::Wide>(row: &mut [i32], off: i32, colsum: &[i32]) {
    let n = row.len().min(colsum.len());
    let vo = V::set1_i32(off);
    let mut j = 0;
    while j + V::W <= n {
        let p = row.as_mut_ptr().add(j).cast::<u8>();
        let c = V::loadu_i(colsum.as_ptr().add(j).cast());
        V::storeu_i(p, V::add_i32(V::loadu_i(p), V::mullo_i32(vo, c)));
        j += V::W;
    }
    add_scaled_plain(&mut row[j..n], off, &colsum[j..n]);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn add_scaled_avx2(row: &mut [i32], off: i32, colsum: &[i32]) {
    add_scaled_x86::<super::x86::Avx2>(row, off, colsum)
}

fn add_scaled(row: &mut [i32], off: i32, colsum: &[i32]) {
    #[cfg(target_arch = "aarch64")]
    if features().neon {
        // SAFETY: NEON was detected at run time; the loop stays inside both slices.
        unsafe { add_scaled_neon(row, off, colsum) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if features().avx2 {
        // SAFETY: AVX2 was detected at run time; the loop stays inside both slices.
        unsafe { add_scaled_avx2(row, off, colsum) };
        return;
    }
    add_scaled_plain(row, off, colsum)
}

/// `out[j] = fma(float(acc[j]), s, bias[j])` (or `float(acc[j]) * s`). The portable twin.
/// `out = float(acc) * s (+ bias)`: with a bias, one rounding when `FUSED`, else two.
#[inline(always)]
fn scale_row_plain<const FUSED: bool>(acc: &[i32], s: f32, bias: Option<&[f32]>, out: &mut [f32]) {
    match bias {
        Some(bv) => {
            for ((o, &a), &b) in out.iter_mut().zip(acc).zip(bv) {
                *o = if FUSED {
                    fma(a as f32, s, b)
                } else {
                    a as f32 * s + b
                };
            }
        }
        None => {
            for (o, &a) in out.iter_mut().zip(acc) {
                *o = a as f32 * s;
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn scale_row_neon<const FUSED: bool>(
    acc: &[i32],
    s: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    use std::arch::aarch64::*;
    let n = out
        .len()
        .min(acc.len())
        .min(bias.map_or(usize::MAX, |b| b.len()));
    let vs = vdupq_n_f32(s);
    let mut j = 0;
    while j + 4 <= n {
        let x = vcvtq_f32_s32(vld1q_s32(acc.as_ptr().add(j)));
        let r = match bias {
            Some(bv) if FUSED => vfmaq_f32(vld1q_f32(bv.as_ptr().add(j)), x, vs),
            Some(bv) => vaddq_f32(vmulq_f32(x, vs), vld1q_f32(bv.as_ptr().add(j))),
            None => vmulq_f32(x, vs),
        };
        vst1q_f32(out.as_mut_ptr().add(j), r);
        j += 4;
    }
    scale_row_plain::<FUSED>(&acc[j..n], s, bias.map(|b| &b[j..n]), &mut out[j..n]);
}

/// x86 twin of [`scale_row_plain`], one vector (8 or 16 lanes) at a time: `cvt_i32_f` is `a as f32` (round to
/// nearest even, the same rounding), then per lane `fmadd(x, s, b)` (one rounding, like
/// `mul_add`) when `FUSED`, `add(mul(x, s), b)` (two roundings) otherwise, or `mul(x, s)` with no
/// bias. The fused form needs FMA: [`scale_row`] only calls the `FUSED` instance when the CPU has
/// it.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn scale_row_x86<V: super::wide::Wide, const FUSED: bool>(
    acc: &[i32],
    s: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    let n = out
        .len()
        .min(acc.len())
        .min(bias.map_or(usize::MAX, |b| b.len()));
    let vs = V::set1_f(s);
    let mut j = 0;
    while j + V::W <= n {
        let x = V::cvt_i32_f(V::loadu_i(acc.as_ptr().add(j).cast()));
        let r = match bias {
            Some(bv) if FUSED => V::fmadd_f(x, vs, V::loadu_f(bv.as_ptr().add(j))),
            Some(bv) => V::add_f(V::mul_f(x, vs), V::loadu_f(bv.as_ptr().add(j))),
            None => V::mul_f(x, vs),
        };
        V::storeu_f(out.as_mut_ptr().add(j), r);
        j += V::W;
    }
    scale_row_plain::<FUSED>(&acc[j..n], s, bias.map(|b| &b[j..n]), &mut out[j..n]);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn scale_row_avx2(acc: &[i32], s: f32, bias: Option<&[f32]>, out: &mut [f32]) {
    scale_row_x86::<super::x86::Avx2, false>(acc, s, bias, out)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn scale_row_avx2_fma(acc: &[i32], s: f32, bias: Option<&[f32]>, out: &mut [f32]) {
    scale_row_x86::<super::x86::Avx2, true>(acc, s, bias, out)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma,avx512f,avx512bw,avx512dq,avx512vl,avx512vnni")]
unsafe fn scale_row_avx512<const FUSED: bool>(
    acc: &[i32],
    s: f32,
    bias: Option<&[f32]>,
    out: &mut [f32],
) {
    scale_row_x86::<super::wide::Avx512, FUSED>(acc, s, bias, out)
}

fn scale_row<const FUSED: bool>(acc: &[i32], s: f32, bias: Option<&[f32]>, out: &mut [f32]) {
    #[cfg(target_arch = "aarch64")]
    if features().neon {
        // SAFETY: NEON was detected at run time; the loop stays inside every slice.
        unsafe { scale_row_neon::<FUSED>(acc, s, bias, out) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        let f = features();
        if f.avx512_vnni {
            // SAFETY: the AVX-512 set was detected at run time; inside every slice.
            unsafe { scale_row_avx512::<FUSED>(acc, s, bias, out) };
            return;
        }
        // the fused form only where the CPU fuses; without a bias both forms are one product
        if FUSED && bias.is_some() {
            if f.avx2_fma {
                // SAFETY: AVX2 and FMA were detected at run time; the loop stays inside every
                // slice.
                unsafe { scale_row_avx2_fma(acc, s, bias, out) };
                return;
            }
        } else if f.avx2 {
            // SAFETY: AVX2 was detected at run time; the loop stays inside every slice.
            unsafe { scale_row_avx2(acc, s, bias, out) };
            return;
        }
    }
    scale_row_plain::<FUSED>(acc, s, bias, out)
}

/// Exact `sum_k (a - za)(b - zb)` for every output, as i32.
fn int_gemm(
    a: &Tensor,
    b: &Tensor,
    za: Option<&Tensor>,
    zb: Option<&Tensor>,
    ib: Option<&IntB>,
    ctx: &mut Ctx,
) -> Result<(Vec<usize>, Vec<i32>)> {
    if let Some(ib) = ib {
        return int_gemm_packed(a, za, ib, ctx);
    }
    int_gemm_generic(a, b, za, zb, ctx)
}

/// The generic path (B not prepared).
fn int_gemm_generic(
    a: &Tensor,
    b: &Tensor,
    za: Option<&Tensor>,
    zb: Option<&Tensor>,
    ctx: &mut Ctx,
) -> Result<(Vec<usize>, Vec<i32>)> {
    if a.shape.len() < 2 && a.shape.len() != 1 || b.shape.len() != 2 {
        return rt("MatMulInteger supports A of rank >= 1 and a 2-D B");
    }
    let k = *a.shape.last().unwrap_or(&0);
    let (kb, n) = (b.shape[0], b.shape[1]);
    if k != kb {
        return rt(format!(
            "MatMulInteger shapes {:?} and {:?} do not agree",
            a.shape, b.shape
        ));
    }
    let m = a.len() / k.max(1);
    let za = zero_points(za, 1)?;
    if za.len() != 1 {
        return rt("MatMulInteger needs a scalar A zero point");
    }
    let za = za[0];
    let zb = zero_points(zb, n)?;
    let av = int_values(a)?;
    let bv = int_values(b)?;
    // B centred and transposed to n x k, so each output is one dot product.
    let mut bt = vec![0i32; n * k];
    for kk in 0..k {
        for j in 0..n {
            bt[j * k + kk] = bv[kk * n + j] - zb[j];
        }
    }
    let mut out = ctx.pool.i32(m * n);
    let mut arow = vec![0i32; k];
    for i in 0..m {
        for (x, &v) in arow.iter_mut().zip(&av[i * k..(i + 1) * k]) {
            *x = v - za;
        }
        for j in 0..n {
            let col = &bt[j * k..(j + 1) * k];
            let mut s = 0i32;
            for (x, y) in arow.iter().zip(col) {
                s = s.wrapping_add(x.wrapping_mul(*y));
            }
            out[i * n + j] = s;
        }
    }
    let mut shape = a.shape[..a.shape.len() - 1].to_vec();
    shape.push(n);
    Ok((shape, out))
}

pub(crate) fn matmul_integer(
    a: &Tensor,
    b: &Tensor,
    za: Option<&Tensor>,
    zb: Option<&Tensor>,
    ib: Option<&IntB>,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let (shape, out) = int_gemm(a, b, za, zb, ib, ctx)?;
    Ok(Tensor {
        shape,
        data: Data::I32(out),
    })
}

/// `out = float(acc) * s (+ bias)`, rows of `n`.
pub(crate) fn scale_rows(
    acc: &[i32],
    n: usize,
    s: f32,
    bias: Option<&[f32]>,
    epilogue: Rounding,
    out: &mut [f32],
) {
    for (o, a) in out.chunks_mut(n).zip(acc.chunks(n)) {
        if epilogue == Rounding::Fused {
            scale_row::<true>(a, s, bias, o);
        } else {
            scale_row::<false>(a, s, bias, o);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn matmul_integer_to_float(
    a: &Tensor,
    b: &Tensor,
    za: Option<&Tensor>,
    zb: Option<&Tensor>,
    ib: Option<&IntB>,
    scale: &Tensor,
    bias: Option<&Tensor>,
    epilogue: Rounding,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let (shape, acc) = int_gemm(a, b, za, zb, ib, ctx)?;
    let n = *shape.last().unwrap_or(&1);
    let Data::F32(sv) = &scale.data else {
        return rt("scale must be float");
    };
    let bias_v: Option<&[f32]> = match bias {
        Some(t) => match &t.data {
            Data::F32(v) if v.len() == n => Some(v),
            _ => return rt("bias must be float of length N"),
        },
        None => None,
    };
    let mut out = ctx.pool.f32_dirty(acc.len());
    if sv.len() == 1 {
        let s = sv[0];
        let nn = n.max(1);
        // row by row, rows split over the threads
        let rows = |r0: usize, o: &mut [f32]| {
            scale_rows(&acc[r0 * nn..r0 * nn + o.len()], nn, s, bias_v, epilogue, o)
        };
        super::par_rows(
            ctx,
            &mut out,
            acc.len() / nn,
            nn,
            1,
            super::COST_MOVE,
            &rows,
        );
    } else {
        // Not a fused pattern ORT supports: keep the separate roundings of Cast -> Mul -> Add.
        let sshape = scale.shape.clone();
        let accf = Tensor {
            shape: shape.clone(),
            data: Data::F32(acc.iter().map(|&v| v as f32).collect()),
        };
        let st = Tensor {
            shape: sshape,
            data: Data::F32(sv.clone()),
        };
        let prod = super::elementwise::binary(super::BinOp::Mul, &accf, &st, ctx)?;
        ctx.pool.recycle(Data::I32(acc));
        return match bias {
            Some(bt) => super::elementwise::binary(super::BinOp::Add, bt, &prod, ctx),
            None => Ok(prod),
        };
    }
    ctx.pool.recycle(Data::I32(acc));
    if out.is_empty() && shape.iter().product::<usize>() != 0 {
        return Err(Error::Runtime("empty MatMulIntegerToFloat output".into()));
    }
    Ok(Tensor {
        shape,
        data: Data::F32(out),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparse_b_matches_dense_kernel() {
        if !tiles_fuse() {
            return;
        }
        let (m, k, n) = (37usize, 544usize, 128usize);
        let mut s = 7u64;
        let mut rnd = || {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 40) as f32 / (1u64 << 24) as f32
        };
        let mut b = vec![0.0f32; k * n];
        for j in 0..n {
            // a triangular band per column, like a mel filter bank
            let c = j * k / n;
            for x in c.saturating_sub(9)..(c + 9).min(k) {
                b[x * n + j] = rnd() * 0.01;
            }
        }
        let mut a: Vec<f32> = (0..m * k).map(|_| rnd() * 1e3).collect();
        a[5] = -0.0;
        a[17] = 0.0;
        a[100] = 1e-42;
        let bt = Tensor {
            shape: vec![k, n],
            data: Data::F32(b.clone()),
        };
        let fb = FloatB::prepare(&bt, false).unwrap();
        let sp = fb.sparse.as_ref().expect("sparse");
        for bias in [
            None,
            Some((0..n).map(|j| j as f32 * 0.1 - 3.0).collect::<Vec<f32>>()),
        ] {
            let mut want = vec![0.0f32; m * n];
            sgemm_mt(
                &a,
                k,
                &b,
                &mut want,
                m,
                n,
                k,
                PACKED_BK,
                1.0,
                bias.as_deref(),
                1,
            );
            // as called, and the same source without the FMA feature (`fmaf` on x86-64)
            for run in [sgemm_sparse, sgemm_sparse_body] {
                let mut got = vec![0.0f32; m * n];
                run(&a, sp, n, k, m, bias.as_deref(), &mut got);
                assert_eq!(
                    want.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    got.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn epilogue_simd_twins_match_plain() {
        let acc: Vec<i32> = (0..37)
            .map(|i| (i * 2_654_435_761u32 as i64 % 100_000_007) as i32 - 50_000_000)
            .collect();
        let cs: Vec<i32> = (0..37).map(|i| i * 977 - 9000).collect();
        let bias: Vec<f32> = (0..37).map(|i| (i as f32 - 18.0) * 0.731).collect();
        for off in [0, 128, -77] {
            let mut a = acc.clone();
            let mut b = acc.clone();
            add_scaled_plain(&mut a, off, &cs);
            add_scaled(&mut b, off, &cs);
            assert_eq!(a, b);
        }
        for bv in [Some(&bias[..]), None] {
            let mut a = vec![0.0f32; 37];
            let mut b = vec![0.0f32; 37];
            scale_row_plain::<true>(&acc, 1.37e-4, bv, &mut a);
            scale_row::<true>(&acc, 1.37e-4, bv, &mut b);
            assert_eq!(
                a.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                b.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
            );
            scale_row_plain::<false>(&acc, 1.37e-4, bv, &mut a);
            scale_row::<false>(&acc, 1.37e-4, bv, &mut b);
            assert_eq!(
                a.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                b.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
            );
        }
    }

    /// The x86 epilogue twins on the lane model (every machine) and on the hardware (x86-64 with
    /// AVX2, FMA for the fused form) against the plain loops: wrapping products and sums at the
    /// i32 extremes, conversions that round (|acc| > 2^24), scales and biases at ±0, ±inf, NaN and
    /// subnormals, the one-versus-two roundings case, and lengths with tails. NaN results are
    /// compared as NaN (which NaN an operation returns is not fixed).
    #[test]
    fn x86_epilogue_twins_match_plain() {
        use crate::ops::{wide::Emu16, x86::Emu};
        #[cfg(target_arch = "x86_64")]
        let avx512 = crate::ops::simd::test_avx512("integer to float");
        let n = 43;
        let acc: Vec<i32> = (0..n)
            .map(|i| match i % 7 {
                0 => i32::MIN,
                1 => i32::MAX,
                2 => 16_777_217 + i as i32,
                3 => 0,
                4 => 3,
                _ => (i as i32).wrapping_mul(-1_640_531_527),
            })
            .collect();
        let cs: Vec<i32> = (0..n)
            .map(|i| (i as i32).wrapping_mul(2_097_593) ^ i32::MIN)
            .collect();
        let edge = [
            0.0f32,
            -0.0,
            f32::INFINITY,
            -f32::INFINITY,
            f32::NAN,
            1e-42,
            -1.0,
            0.731,
        ];
        let bias: Vec<f32> = (0..n).map(|i| edge[i % edge.len()]).collect();
        let canon = |v: &[f32]| {
            v.iter()
                .map(|x| if x.is_nan() { u32::MAX } else { x.to_bits() })
                .collect::<Vec<_>>()
        };
        for len in [0usize, 7, 8, 9, 16, 43] {
            for off in [0, 128, -77, i32::MIN, i32::MAX] {
                let mut a = acc[..len].to_vec();
                add_scaled_plain(&mut a, off, &cs[..len]);
                let mut b = acc[..len].to_vec();
                // SAFETY: the lane model touches only the slices.
                unsafe { add_scaled_x86::<Emu>(&mut b, off, &cs[..len]) };
                assert_eq!(a, b, "model add_scaled {len} {off}");
                #[cfg(target_arch = "x86_64")]
                if features().avx2 {
                    let mut h = acc[..len].to_vec();
                    // SAFETY: AVX2 was detected; the loop stays inside the slices.
                    unsafe { add_scaled_avx2(&mut h, off, &cs[..len]) };
                    assert_eq!(a, h, "avx2 add_scaled {len} {off}");
                }
            }
            for s in [1.37e-4f32, 1.0 / 3.0, -0.0, f32::INFINITY, f32::NAN, 1e-40] {
                for bv in [Some(&bias[..len]), None] {
                    macro_rules! twin {
                        ($fused:literal) => {{
                            let mut want = vec![9.0f32; len];
                            scale_row_plain::<$fused>(&acc[..len], s, bv, &mut want);
                            let mut got = vec![9.0f32; len];
                            // SAFETY: the lane model touches only the slices.
                            unsafe { scale_row_x86::<Emu, $fused>(&acc[..len], s, bv, &mut got) };
                            assert_eq!(canon(&want), canon(&got), "model {} {len} {s}", $fused);
                            let mut got = vec![9.0f32; len];
                            // SAFETY: as above.
                            unsafe { scale_row_x86::<Emu16, $fused>(&acc[..len], s, bv, &mut got) };
                            assert_eq!(canon(&want), canon(&got), "model16 {} {len}", $fused);
                            #[cfg(target_arch = "x86_64")]
                            {
                                let f = features();
                                let mut h = vec![9.0f32; len];
                                if avx512 {
                                    // SAFETY: the AVX-512 set was detected; inside the slices.
                                    unsafe {
                                        scale_row_avx512::<$fused>(&acc[..len], s, bv, &mut h)
                                    };
                                    assert_eq!(canon(&want), canon(&h), "avx512 {len} {s}");
                                }
                                if $fused && f.avx2_fma {
                                    // SAFETY: AVX2 and FMA were detected; inside the slices.
                                    unsafe { scale_row_avx2_fma(&acc[..len], s, bv, &mut h) };
                                    assert_eq!(canon(&want), canon(&h), "avx2 fused {len} {s}");
                                } else if !$fused && f.avx2 {
                                    // SAFETY: AVX2 was detected; inside the slices.
                                    unsafe { scale_row_avx2(&acc[..len], s, bv, &mut h) };
                                    assert_eq!(canon(&want), canon(&h), "avx2 {len} {s}");
                                }
                            }
                        }};
                    }
                    twin!(true);
                    twin!(false);
                }
            }
        }
        // the dispatcher at a length the vector loop covers, where one and two roundings differ
        let s = 1.0f32 / 3.0;
        let mut out = [9.0f32; 11];
        scale_row::<true>(&[3; 11], s, Some(&[-1.0; 11]), &mut out);
        assert_eq!(out, [1.0f32 / 33_554_432.0; 11]);
        scale_row::<false>(&[3; 11], s, Some(&[-1.0; 11]), &mut out);
        assert_eq!(out, [0.0f32; 11]);
    }

    /// Scale and bias where one and two roundings differ: `s = float(1/3) = 11184811 * 2^-25`, so
    /// `3 * s = 1 + 2^-25` exactly. Fused with the bias -1 that is `2^-25`; rounded first it is
    /// 1 (the unit near 1 is 2^-23), and `1 - 1 = 0`. Six columns: the NEON kernel's four and the
    /// plain tail's two.
    #[test]
    fn scale_row_rounds_as_told() {
        let s = 1.0f32 / 3.0;
        let acc = [3i32; 6];
        let bias = [-1.0f32; 6];
        let tiny = 1.0f32 / 33_554_432.0;
        let mut out = [9.0f32; 6];
        scale_row::<true>(&acc, s, Some(&bias), &mut out);
        assert_eq!(out, [tiny; 6]);
        scale_row_plain::<true>(&acc, s, Some(&bias), &mut out);
        assert_eq!(out, [tiny; 6]);
        scale_row::<false>(&acc, s, Some(&bias), &mut out);
        assert_eq!(out, [0.0; 6]);
        scale_row_plain::<false>(&acc, s, Some(&bias), &mut out);
        assert_eq!(out, [0.0; 6]);
    }

    /// The reference: per element, blocked sequential fma chains.
    #[allow(clippy::too_many_arguments)]
    fn reference(
        a: &[f32],
        b: &[f32],
        m: usize,
        n: usize,
        k: usize,
        bk: usize,
        alpha: f32,
        bias: Option<&[f32]>,
    ) -> Vec<f32> {
        let mut out = vec![0.0; m * n];
        for i in 0..m {
            for j in 0..n {
                let mut res = 0.0f32;
                let mut kb = 0;
                if k == 0 {
                    res = bias.map_or(0.0, |b| b[j]);
                }
                while kb < k {
                    let ke = k.min(kb + bk);
                    let mut acc = 0.0f32;
                    for kk in kb..ke {
                        acc = crate::ops::simd::exact_fma(a[i * k + kk], b[kk * n + j], acc);
                    }
                    combine(&mut res, acc, alpha, kb == 0, bias.map(|b| b[j]));
                    kb = ke;
                }
                out[i * n + j] = res;
            }
        }
        out
    }

    fn rnd(n: usize, seed: u64) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s = s
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((s >> 40) as f32 / (1u64 << 24) as f32) - 0.5
            })
            .collect()
    }

    /// Whether the tiles fuse every step, as the plain ones do: only the 32-bit Arm tiles of a CPU
    /// without VFPv4 do not (`super::neon32` tests those against their own definition).
    fn tiles_fuse() -> bool {
        #[cfg(target_arch = "arm")]
        let fuse = !features().neon || features().vfpv4;
        #[cfg(not(target_arch = "arm"))]
        let fuse = true;
        if !fuse {
            println!("comparison of the tiles with the fused plain ones SKIPPED");
        }
        fuse
    }

    #[test]
    fn blocked_kernel_matches_reference() {
        for &(m, n, k, bk, alpha) in &[
            (17, 40, 300, 128, 1.0f32),
            (16, 24, 64, 256, 0.125),
            (7, 33, 600, 256, 1.0),
            (4, 16, 64, 256, 0.125),
            (1, 27, 960, 256, 1.0),
            (9, 5, 300, 128, 0.5),
            (2, 30, 700, 256, 0.5),
            (10, 64, 40, 256, 1.0),
            (3, 3, 0, 256, 1.0),
        ] {
            let a = rnd(m * k, 1);
            let b = rnd(k * n, 2);
            let bias = rnd(n, 3);
            for bias in [None, Some(&bias[..])] {
                let want = reference(&a, &b, m, n, k, bk, alpha, bias);
                let mut got = vec![0.0; m * n];
                sgemm_plain(&a, k, &b, &mut got, m, n, k, bk, alpha, bias);
                assert_eq!(
                    want.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                    got.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
                );
                if !tiles_fuse() {
                    continue;
                }
                let mut got2 = vec![0.0; m * n];
                sgemm_mt(&a, k, &b, &mut got2, m, n, k, bk, alpha, bias, 1);
                assert_eq!(
                    got.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                    got2.iter().map(|x| x.to_bits()).collect::<Vec<_>>()
                );
                let mut got3 = vec![0.0; m * n];
                sgemm_mt(&a, k, &b, &mut got3, m, n, k, bk, alpha, bias, 3);
                assert_eq!(got, got3);
            }
        }
    }

    /// The bits of every value; on x86-64 any NaN as one value. There which NaN a fused step
    /// returns depends on the operand order the compiler picks for `vfmadd` and on the C library's
    /// `fmaf`; on Arm the compared kernels take the same operands in the same order.
    fn result_bits(v: &[f32]) -> Vec<u32> {
        v.iter()
            .map(|x| {
                if x.is_nan() && cfg!(target_arch = "x86_64") {
                    u32::MAX
                } else {
                    x.to_bits()
                }
            })
            .collect()
    }

    /// Two different NaNs meeting in one product, at every K position and row count (one and two
    /// rows go through the row kernel, more through the tiles): the direct kernel returns the same
    /// one as the kernels over packed panels.
    #[test]
    fn direct_kernel_returns_the_nan_of_the_tiles() {
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        let (na, nb) = (f32::from_bits(0x7fc0_1234), f32::from_bits(0xffc0_5678));
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        for (m, k, n) in [
            (1usize, 1usize, 8usize),
            (1, 7, 16),
            (2, 6, 8),
            (3, 5, 24),
            (8, 3, 16),
            (15, 7, 40),
        ] {
            if !direct_on() {
                return;
            }
            for at in 0..k {
                let mut a = rnd(m * k, 41);
                let mut b = rnd(k * n, 42);
                a.iter_mut().skip(at).step_by(k).for_each(|v| *v = na);
                b[at * n..(at + 1) * n].fill(nb);
                let mut tiles = vec![0.0f32; m * n];
                sgemm_mt(&a, k, &b, &mut tiles, m, n, k, PACKED_BK, 1.0, None, 1);
                let mut got = vec![0.0f32; m * n];
                sgemm_direct(&a, &b, &mut got, m, n, k, 1.0, None, &mut Workers::new(1));
                assert!(got.iter().all(|v| v.is_nan()));
                assert_eq!(
                    result_bits(&tiles),
                    result_bits(&got),
                    "m {m} k {k} n {n} at {at}"
                );
            }
        }
    }

    #[test]
    fn direct_kernel_matches_tiles() {
        let bits = result_bits;
        for (m, k, n) in [
            (1usize, 32usize, 64usize),
            (37, 32, 64),
            (1001, 32, 64),
            (9, 1, 8),
            (15, 3, 16),
            (16, 5, 24),
            (8, 31, 8),
            (23, 64, 40),
            (3, 4, 8),
        ] {
            let mut a = rnd(m * k, 3 + m as u64);
            let mut b = rnd(k * n, 5 + k as u64);
            // 32-bit NEON reads a subnormal as zero
            let tiny = if cfg!(target_arch = "arm") {
                1e-30
            } else {
                1e-42
            };
            for (i, x) in [f32::INFINITY, -f32::INFINITY, -0.0, 0.0, tiny, -3e38, 3e38]
                .iter()
                .enumerate()
            {
                a[(i * 7919) % (m * k)] = *x;
                b[(i * 104_729) % (k * n)] = *x;
            }
            let bias: Vec<f32> = (0..n).map(|j| j as f32 * 0.25 - 3.0).collect();
            for alpha in [1.0f32, 0.5, -1.75] {
                for bv in [None, Some(&bias[..])] {
                    let mut want = vec![0.0f32; m * n];
                    sgemm_plain(&a, k, &b, &mut want, m, n, k, PACKED_BK, alpha, bv);
                    let mut tiles = vec![0.0f32; m * n];
                    sgemm_mt(&a, k, &b, &mut tiles, m, n, k, PACKED_BK, alpha, bv, 1);
                    let mut plain = vec![1.0f32; m * n];
                    direct_rows_plain(&a, k, &b, &mut plain, m, n, k, alpha, bv);
                    assert_eq!(bits(&want), bits(&plain), "plain m {m} k {k} n {n}");
                    if tiles_fuse() {
                        assert_eq!(bits(&want), bits(&tiles), "tiles m {m} k {k} n {n}");
                    }
                    let mut model = vec![2.0f32; m * n];
                    // SAFETY: the lane model touches only the slices, as asserted inside.
                    unsafe {
                        direct_rows_x86::<crate::ops::x86::Emu>(
                            &a,
                            k,
                            &b,
                            &mut model,
                            m,
                            n,
                            0..n,
                            k,
                            alpha,
                            bv,
                        )
                    };
                    assert_eq!(bits(&want), bits(&model), "x86 model m {m} k {k} n {n}");
                    // 512-bit: sixteen columns at a time, the last eight by the other width
                    let mut model = vec![2.0f32; m * n];
                    let w = n / 16 * 16;
                    // SAFETY: as above.
                    unsafe {
                        direct_rows_x86::<crate::ops::wide::Emu16>(
                            &a,
                            k,
                            &b,
                            &mut model,
                            m,
                            n,
                            0..w,
                            k,
                            alpha,
                            bv,
                        );
                        direct_rows_x86::<crate::ops::x86::Emu>(
                            &a,
                            k,
                            &b,
                            &mut model,
                            m,
                            n,
                            w..n,
                            k,
                            alpha,
                            bv,
                        );
                    };
                    assert_eq!(bits(&want), bits(&model), "x86 model16 m {m} k {k} n {n}");
                    #[cfg(target_arch = "x86_64")]
                    {
                        // both widths, whichever the dispatcher below picks
                        let f = features();
                        let mut hw = vec![2.0f32; m * n];
                        if f.avx2_fma {
                            // SAFETY: AVX2 and FMA were detected; bounds asserted inside.
                            unsafe { direct_rows_avx2(&a, k, &b, &mut hw, m, n, k, alpha, bv) };
                            assert_eq!(bits(&want), bits(&hw), "avx2 m {m} k {k} n {n}");
                        }
                        if f.avx512_vnni {
                            hw.fill(2.0);
                            // SAFETY: the AVX-512 set was detected; bounds asserted inside.
                            unsafe { direct_rows_avx512(&a, k, &b, &mut hw, m, n, k, alpha, bv) };
                            assert_eq!(bits(&want), bits(&hw), "avx512 m {m} k {k} n {n}");
                        }
                    }
                    for (i, row) in a.chunks(k).take(3).enumerate() {
                        // the x86 row kernel against the plain rows of the same product
                        let mut bp = Vec::new();
                        pack_b(&b, k, n, &mut bp);
                        let mut r = vec![2.0f32; n];
                        // SAFETY: the lane model touches only the slices, as asserted inside.
                        unsafe {
                            row_x86::<crate::ops::x86::Emu>(row, &bp, n, k, 4, alpha, bv, &mut r)
                        };
                        let mut w = vec![0.0f32; n];
                        sgemm_plain(row, k, &b, &mut w, 1, n, k, 4, alpha, bv);
                        assert_eq!(bits(&w), bits(&r), "x86 row model {i} m {m} k {k} n {n}");
                    }
                    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
                    if direct_on() {
                        for threads in [1, 3] {
                            let mut got = vec![2.0f32; m * n];
                            sgemm_direct(
                                &a,
                                &b,
                                &mut got,
                                m,
                                n,
                                k,
                                alpha,
                                bv,
                                &mut Workers::new(threads),
                            );
                            assert_eq!(bits(&want), bits(&got), "simd m {m} k {k} n {n}");
                        }
                    }
                }
            }
            // NaN: the SIMD tile and the direct kernel use the same instruction per step (on
            // x86 the compiler picks among the operand orders of vfmadd, which decides which NaN
            // comes out: there NaN is compared as NaN)
            a[1 % (m * k)] = f32::NAN;
            b[2 % (k * n)] = -f32::NAN;
            #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
            if direct_on() {
                let mut tiles = vec![0.0f32; m * n];
                sgemm_mt(&a, k, &b, &mut tiles, m, n, k, PACKED_BK, 1.0, None, 1);
                let mut got = vec![0.0f32; m * n];
                sgemm_direct(&a, &b, &mut got, m, n, k, 1.0, None, &mut Workers::new(1));
                assert_eq!(bits(&tiles), bits(&got), "NaN m {m} k {k} n {n}");
            }
            let mut want = vec![0.0f32; m * n];
            sgemm_plain(&a, k, &b, &mut want, m, n, k, PACKED_BK, 1.0, None);
            let mut plain = vec![0.0f32; m * n];
            direct_rows_plain(&a, k, &b, &mut plain, m, n, k, 1.0, None);
            // the scalar loops' NaN sign depends on how the compiler orders the fma's operands
            // (the tile's plain loop is vectorised, this one is not): NaN compared as NaN
            let canon = |v: &[f32]| {
                v.iter()
                    .map(|x| if x.is_nan() { u32::MAX } else { x.to_bits() })
                    .collect::<Vec<_>>()
            };
            assert_eq!(canon(&want), canon(&plain), "NaN plain m {m} k {k} n {n}");
        }
    }

    #[test]
    fn batched_matmul_matches_per_batch_tiles() {
        use crate::ops::pool::Pool;
        if !tiles_fuse() {
            return;
        }
        let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        for (ab, bb, m, k, n) in [
            (vec![2usize, 3], vec![2usize, 3], 48usize, 64usize, 48usize),
            (vec![2, 3], vec![1, 3], 48, 48, 64),
            (vec![5], vec![5], 7, 13, 16),
            (vec![4], vec![4], 9, 70, 8),
        ] {
            let nb: usize = ab.iter().product();
            let bn: usize = bb.iter().product();
            let mut a = rnd(nb * m * k, 11);
            let mut b = rnd(bn * k * n, 12);
            a[3] = f32::INFINITY;
            a[40] = -0.0;
            b[7] = -f32::INFINITY;
            b[9] = 3e38;
            let mut ash = ab.clone();
            ash.extend([m, k]);
            let mut bsh = bb.clone();
            bsh.extend([k, n]);
            let at = Tensor::from_f32(ash, a.clone()).unwrap();
            let bt = Tensor::from_f32(bsh, b.clone()).unwrap();
            let bk = sgemm_block_k(m, n, k, false, false, 1.0);
            let mut want = vec![0.0f32; nb * m * n];
            for i in 0..nb {
                // b's batch index under broadcasting of the leading axis
                let bi = if bn == nb { i } else { i % bn };
                sgemm_plain(
                    &a[i * m * k..],
                    k,
                    &b[bi * k * n..(bi + 1) * k * n],
                    &mut want[i * m * n..(i + 1) * m * n],
                    m,
                    n,
                    k,
                    bk,
                    1.0,
                    None,
                );
            }
            for threads in [1, 3] {
                let mut pool = Pool::default();
                let mut workers = Workers::new(threads);
                let mut ctx = Ctx {
                    pool: &mut pool,
                    threads,
                    workers: &mut workers,
                };
                let got = matmul(&at, &bt, 1.0, false, false, false, None, &mut ctx).unwrap();
                assert_eq!(
                    bits(&want),
                    bits(got.as_f32().unwrap()),
                    "{ab:?} m {m} k {k} n {n} threads {threads}"
                );
            }
        }
    }

    /// The x86 one-row kernel (the classifier head's product is 1 x 27) against the plain rows for
    /// every number of panels around its groups of four, several K blocks included.
    #[test]
    fn x86_row_matches_plain() {
        let val = |i: usize| match i * 7919 % 101 {
            0 => -0.0,
            1 => 1e-42,
            2 => f32::INFINITY,
            r => r as f32 * 0.37 - 18.0,
        };
        // inf - inf gives a NaN: which one is not fixed, so NaN is compared as NaN
        let same = |p: &[f32], q: &[f32]| {
            p.iter()
                .zip(q)
                .all(|(x, y)| x.to_bits() == y.to_bits() || (x.is_nan() && y.is_nan()))
        };
        for n in [1usize, 8, 12, 13, 24, 27, 36, 47, 48, 49, 60, 61, 97] {
            for k in [1usize, 5, 130] {
                let a: Vec<f32> = (0..k).map(|i| val(i + 3)).collect();
                let b: Vec<f32> = (0..k * n).map(|i| val(i * 3 + 50)).collect();
                let bias: Vec<f32> = (0..n).map(|j| j as f32 * 0.25 - 3.0).collect();
                let mut bp = Vec::new();
                pack_b(&b, k, n, &mut bp);
                for bk in [7usize, 128] {
                    for (alpha, bv) in [(1.0f32, Some(&bias[..])), (-1.75, None)] {
                        let mut want = vec![1.0f32; n];
                        sgemm_plain(&a, k, &b, &mut want, 1, n, k, bk, alpha, bv);
                        let mut got = vec![2.0f32; n];
                        // SAFETY: the lane model touches only the slices, as asserted inside.
                        unsafe {
                            row_x86::<crate::ops::x86::Emu>(&a, &bp, n, k, bk, alpha, bv, &mut got)
                        };
                        assert!(same(&want, &got), "model n {n} k {k} bk {bk}");
                        #[cfg(target_arch = "x86_64")]
                        if features().avx2_fma {
                            got.fill(3.0);
                            // SAFETY: AVX2 and FMA were detected; bounds asserted inside.
                            unsafe { row_avx2(&a, &bp, n, k, bk, alpha, bv, &mut got) };
                            assert!(same(&want, &got), "avx2 n {n} k {k} bk {bk}");
                        }
                    }
                }
            }
        }
    }

    /// The x86 tile on the lane model (every machine) and on the hardware (x86-64 with AVX2 and
    /// FMA) against the plain tile: full and partial tiles, one and several K blocks, alpha, bias,
    /// and edge values (±0, ±inf, subnormals, values whose products overflow). Every result that is
    /// not NaN is compared bit for bit, a NaN as NaN: which NaN an fma returns is not fixed across
    /// implementations, and the infinities give NaN (`inf * 0`, `inf - inf`) without a NaN input.
    #[test]
    fn x86_tile_matches_plain() {
        #[cfg(target_arch = "x86_64")]
        let avx512 = crate::ops::simd::test_avx512("float tile");
        let canon = |v: &[f32]| {
            v.iter()
                .map(|x| if x.is_nan() { u32::MAX } else { x.to_bits() })
                .collect::<Vec<_>>()
        };
        for &(k, bk) in &[
            (1usize, 256usize),
            (7, 256),
            (64, 64),
            (300, 128),
            (513, 256),
        ] {
            let mut ap = rnd(k * MR, 21 + k as u64);
            let mut bp = rnd(k * NR, 22 + k as u64);
            for (i, x) in [
                f32::INFINITY,
                -f32::INFINITY,
                -0.0,
                0.0,
                1e-42,
                -3e38,
                3e38,
                1e-38,
            ]
            .iter()
            .enumerate()
            {
                ap[(i * 7919) % (k * MR)] = *x;
                bp[(i * 104_729 + 5) % (k * NR)] = *x;
            }
            let bias = rnd(NR, 23);
            for nan in [false, true] {
                if nan {
                    ap[3 % (k * MR)] = f32::NAN;
                    bp[(k * NR) / 2] = -f32::NAN;
                }
                // exactly as long as the tile needs, so that a read past the last row would show
                let mut am = vec![f32::NAN; (MR - 1) * (k + 3) + k];
                for r in 0..MR {
                    for kk in 0..k {
                        am[r * (k + 3) + kk] = ap[kk * MR + r];
                    }
                }
                for &(mr, nr) in &[(MR, NR), (3, NR), (MR, 5), (1, 1), (6, 11)] {
                    for alpha in [1.0f32, 0.125, -1.75] {
                        for bv in [None, Some(&bias[..])] {
                            let ldo = NR + 2;
                            let mut want = vec![5.0f32; MR * ldo];
                            tile_plain(&ap, &bp, k, bk, alpha, bv, &mut want, ldo, mr, nr);
                            let what = format!("k {k} bk {bk} {mr}x{nr} alpha {alpha} nan {nan}");
                            use crate::ops::{wide::Emu16, x86::Emu};
                            // A packed, and the same values as a matrix with K along the rows
                            for (layout, ta) in [
                                TileA {
                                    a: &ap,
                                    row: 1,
                                    step: MR,
                                },
                                TileA {
                                    a: &am,
                                    row: k + 3,
                                    step: 1,
                                },
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                let what = format!("{what} layout {layout}");
                                let mut got = vec![5.0f32; MR * ldo];
                                // SAFETY: the lane models touch only the slices, sized as asserted.
                                unsafe {
                                    tile_x86::<Emu, Emu16, false>(
                                        ta, &bp, k, bk, alpha, bv, &mut got, ldo, mr, nr,
                                    )
                                };
                                assert_eq!(canon(&want), canon(&got), "model {what}");
                                let mut got = vec![5.0f32; MR * ldo];
                                // SAFETY: as above.
                                unsafe {
                                    tile_x86::<Emu, Emu16, true>(
                                        ta, &bp, k, bk, alpha, bv, &mut got, ldo, mr, nr,
                                    )
                                };
                                assert_eq!(canon(&want), canon(&got), "model16 {what}");
                                #[cfg(target_arch = "x86_64")]
                                {
                                    let mut hw = vec![5.0f32; MR * ldo];
                                    if features().avx2_fma {
                                        // SAFETY: AVX2 and FMA were detected; sized as asserted.
                                        unsafe {
                                            tile_avx2(
                                                ta, &bp, k, bk, alpha, bv, &mut hw, ldo, mr, nr,
                                            )
                                        };
                                        assert_eq!(canon(&want), canon(&hw), "avx2 {what}");
                                    }
                                    if avx512 {
                                        hw.fill(5.0);
                                        // SAFETY: the AVX-512 set was detected; as asserted.
                                        unsafe {
                                            tile_avx512(
                                                ta, &bp, k, bk, alpha, bv, &mut hw, ldo, mr, nr,
                                            )
                                        };
                                        assert_eq!(canon(&want), canon(&hw), "avx512 {what}");
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn stride_rule() {
        assert_eq!(sgemm_block_k(10, 128, 544, true, false, 1.0), 256);
        assert_eq!(sgemm_block_k(1, 64, 300, false, false, 1.0), 300);
        assert_eq!(sgemm_block_k(10, 64, 64, false, false, 1.0), 64);
        assert_eq!(sgemm_block_k(10, 300, 200, false, false, 1.0), 128);
        assert_eq!(sgemm_block_k(10, 10, 1000, false, false, 1.0), 1024);
        assert_eq!(sgemm_block_k(10, 10, 0, false, false, 1.0), 1);
    }
}
