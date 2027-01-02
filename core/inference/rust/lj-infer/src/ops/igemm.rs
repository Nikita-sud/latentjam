// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Exact int8 matrix products: `out[i][j] = sum_k a[i][k] * b[j][k]` in 32-bit integers.
//!
//! Both operands are packed in panels of 8 rows (A) or 8 columns (B), in one of two layouts:
//! - `dot4`: K in groups of 4 bytes, the layout the Arm `SDOT` by-element instruction wants (one
//!   16-byte load holds 4 K values of 4 columns);
//! - `mmla`: K in groups of 8 bytes for row (column) pairs, the layout of Arm `SMMLA`, which
//!   multiplies a 2x8 by an 8x2 block into a 2x2 block of sums (twice the work of `SDOT`);
//! - `Vnni`: A as in `dot4` but with every value `a` stored as the unsigned byte `a + 128`, B in
//!   groups of 4 bytes with 16 or 8 columns to a panel (one 512- or 256-bit register per group),
//!   the operands of x86's `vpdpbusd`, which multiplies unsigned by signed bytes. The surplus
//!   `128 * sum_k b[j][k]` is taken off through the accumulators' starting value;
//! - `Blocks`: A as in `Vnni`, B as `super::maddubs` packs it, for AVX2 without `vpdpbusd`.
//!
//! Integer sums are exact in any order, so the plain loop, the `SDOT` and `SMMLA` kernels, the
//! AVX2 kernels (`vpmaddwd` on operands widened to 16 bits here, `vpmaddubsw` in
//! `super::maddubs`) and the `vpdpbusd` kernels give identical results; tests check it.

use super::maddubs::{self, Blocks};
use super::simd::features;

/// Rows per A panel and (but for [`Layout::Vnni`]) columns per B panel.
pub(crate) const P: usize = 8;

/// The packing of both operands; A must be packed with the layout of the B it meets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    /// K in groups of 4.
    Dot4,
    /// K in groups of 8, rows (columns) in pairs.
    Mmla,
    /// K in groups of 4, A offset to unsigned, B panels of `cols` columns (16 or 8).
    Vnni { cols: usize },
    /// K in groups of 4, A offset to unsigned, B packed by `super::maddubs`.
    Blocks,
}

impl Layout {
    /// The layout the fastest kernel on this CPU wants.
    pub(crate) fn current() -> Layout {
        let f = features();
        if f.i8mm {
            Layout::Mmla
        } else if f.avx512_vnni {
            Layout::Vnni { cols: 16 }
        } else if f.avx_vnni {
            Layout::Vnni { cols: 8 }
        } else if f.avx2 {
            Layout::Blocks
        } else {
            Layout::Dot4
        }
    }

    /// K rounded up to the packing granule.
    pub(crate) fn kp(self, k: usize) -> usize {
        if self == Layout::Mmla {
            k.div_ceil(8) * 8
        } else {
            k.div_ceil(4) * 4
        }
    }

    /// Columns per B panel.
    fn b_cols(self) -> usize {
        match self {
            Layout::Vnni { cols } => cols,
            _ => P,
        }
    }

    /// What is xor-ed into the int8 values of A when they are packed: `a ^ 0x80` read as unsigned
    /// is `a + 128`.
    #[inline(always)]
    fn a_flip(self) -> u8 {
        match self {
            Layout::Vnni { .. } | Layout::Blocks => 0x80,
            _ => 0,
        }
    }

    /// Where row `r`'s values start (its K group 0).
    #[inline(always)]
    pub(crate) fn row_base(self, r: usize, kp: usize) -> usize {
        let p = (r / P) * P * kp;
        if self == Layout::Mmla {
            p + ((r % P) / 2) * 16 + (r % 2) * 8
        } else {
            p + (r % P) * 4
        }
    }

    /// Offset of K group `k4` (values `4 k4 .. 4 k4 + 3`, contiguous) from a row base.
    #[inline(always)]
    pub(crate) fn k4_off(self, k4: usize) -> usize {
        if self == Layout::Mmla {
            (k4 / 2) * P * 8 + (k4 % 2) * 4
        } else {
            k4 * P * 4
        }
    }

    /// Position of `a[r][kk]` in a packed A buffer.
    #[inline(always)]
    pub(crate) fn index(self, r: usize, kk: usize, kp: usize) -> usize {
        self.row_base(r, kp) + self.k4_off(kk / 4) + kk % 4
    }

    /// Position of `b[j][kk]` in a packed B buffer.
    #[inline(always)]
    fn b_index(self, j: usize, kk: usize, kp: usize) -> usize {
        match self {
            Layout::Vnni { cols } => {
                (j / cols) * cols * kp + (kk / 4) * cols * 4 + (j % cols) * 4 + kk % 4
            }
            _ => self.index(j, kk, kp),
        }
    }
}

/// Length of a packed A buffer for `m` rows.
pub(crate) fn a_len(m: usize, kp: usize) -> usize {
    m.div_ceil(P) * P * kp
}

/// Packs a row-major `m x k` int8 matrix (row stride `lda`) into `dst` (length `a_len(m, kp)`).
pub(crate) fn pack_a(
    a: &[i8],
    lda: usize,
    m: usize,
    k: usize,
    lay: Layout,
    kp: usize,
    dst: &mut [i8],
) {
    dst.fill(0);
    let flip = lay.a_flip() as i8;
    for r in 0..m {
        let row = &a[r * lda..r * lda + k];
        let base = lay.row_base(r, kp);
        for (k4, chunk) in row.chunks(4).enumerate() {
            let o = base + lay.k4_off(k4);
            for (d, &x) in dst[o..o + chunk.len()].iter_mut().zip(chunk) {
                *d = x ^ flip;
            }
        }
    }
}

/// Packs rows `0..cnt` of a row-major uint8 matrix (row stride `lda`) as the int8 values
/// `x - 128` (`x ^ 0x80`) into `dst` (at least `a_len(cnt, kp)` long). `Vnni` and `Blocks` store an
/// int8 value offset by 128, which is `x` itself: its bytes are copied unchanged. The K padding and the rows past `cnt` in the last panel
/// are left as they are: B's padding is zero and rows past `cnt` are never read, so they cannot
/// change a result. The portable twin.
pub(crate) fn pack_u8_plain(
    src: &[u8],
    lda: usize,
    cnt: usize,
    k: usize,
    lay: Layout,
    kp: usize,
    dst: &mut [i8],
) {
    for r in 0..cnt {
        pack_u8_row(&src[r * lda..r * lda + k], r, 0, lay, kp, dst);
    }
}

/// Row `r` of [`pack_u8_plain`], from K value `k0` (a multiple of 4) to the end of `row`.
#[inline(always)]
fn pack_u8_row(row: &[u8], r: usize, k0: usize, lay: Layout, kp: usize, dst: &mut [i8]) {
    let k = row.len();
    let base = lay.row_base(r, kp);
    let full = k / 4;
    let flip = 0x80 ^ lay.a_flip();
    let flip4 = u32::from_ne_bytes([flip; 4]);
    for k4 in k0 / 4..full {
        let o = base + lay.k4_off(k4);
        let v = u32::from_ne_bytes([
            row[4 * k4],
            row[4 * k4 + 1],
            row[4 * k4 + 2],
            row[4 * k4 + 3],
        ]) ^ flip4;
        let d: &mut [i8; 4] = (&mut dst[o..o + 4]).try_into().expect("4 bytes");
        *d = v.to_ne_bytes().map(|x| x as i8);
    }
    for kk in (full * 4).max(k0)..k {
        dst[lay.index(r, kk, kp)] = (row[kk] ^ flip) as i8;
    }
}

/// x86 twin of [`pack_u8_plain`] for every layout but `mmla` (128-bit operations only, generic over
/// `super::x86`). For each whole panel of 8 rows and each 16 K values: the 8 rows' 16 bytes
/// `x ^ flip` (`xor_h`, the plain code's xor), as four 32-bit lanes = four K groups per row, are
/// transposed 4x4 twice with `unpack{lo,hi}_i32_h` then `unpack{lo,hi}_i64_h`, so that the 16
/// bytes stored at K group `g`'s offset hold rows 0..3 (and at +16 rows 4..7), each row's four
/// bytes in order: exactly the bytes the plain loop writes there. Only bytes are moved, nothing
/// is computed. Rows of a partial last panel and the K tail (below 16) go through the plain row
/// code.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn pack_u8_dot4_x86<V: super::x86::Simd>(
    src: &[u8],
    lda: usize,
    cnt: usize,
    k: usize,
    lay: Layout,
    kp: usize,
    dst: &mut [i8],
) {
    debug_assert!(lay != Layout::Mmla);
    assert!(cnt == 0 || src.len() >= (cnt - 1) * lda + k);
    assert!(dst.len() >= a_len(cnt, kp) && kp >= k);
    let flip = V::set1_h_i8((0x80 ^ lay.a_flip()) as i8);
    let k16 = k / 16;
    let whole = cnt / P * P;
    for p0 in (0..whole).step_by(P) {
        for b in 0..k16 {
            let d = dst.as_mut_ptr().add(p0 * kp + b * 4 * P * 4).cast::<u8>();
            for h in 0..2 {
                // (macros, not closures: a closure would not inherit the CPU features)
                macro_rules! ld {
                    ($q:expr) => {
                        V::xor_h(
                            V::loadu_h(src.as_ptr().add((p0 + 4 * h + $q) * lda + 16 * b)),
                            flip,
                        )
                    };
                }
                let (x0, x1, x2, x3) = (ld!(0), ld!(1), ld!(2), ld!(3));
                // t0 = [r0g0 r1g0 r0g1 r1g1], t1 = [r2g0 r3g0 r2g1 r3g1], t2/t3 the same for g2, g3
                let t0 = V::unpacklo_i32_h(x0, x1);
                let t1 = V::unpacklo_i32_h(x2, x3);
                let t2 = V::unpackhi_i32_h(x0, x1);
                let t3 = V::unpackhi_i32_h(x2, x3);
                // group g: [r0 r1 r2 r3] of that group
                V::storeu_h(d.add(16 * h), V::unpacklo_i64_h(t0, t1));
                V::storeu_h(d.add(32 + 16 * h), V::unpackhi_i64_h(t0, t1));
                V::storeu_h(d.add(64 + 16 * h), V::unpacklo_i64_h(t2, t3));
                V::storeu_h(d.add(96 + 16 * h), V::unpackhi_i64_h(t2, t3));
            }
        }
        for r in p0..p0 + P {
            pack_u8_row(&src[r * lda..r * lda + k], r, 16 * k16, lay, kp, dst);
        }
    }
    for r in whole..cnt {
        pack_u8_row(&src[r * lda..r * lda + k], r, 0, lay, kp, dst);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn pack_u8_dot4_avx2(
    src: &[u8],
    lda: usize,
    cnt: usize,
    k: usize,
    lay: Layout,
    kp: usize,
    dst: &mut [i8],
) {
    pack_u8_dot4_x86::<super::x86::Avx2>(src, lda, cnt, k, lay, kp, dst)
}

/// NEON twin for the `mmla` layout: two rows at a time, 16 K values per step (one zip of the two
/// rows' halves is one `SMMLA` operand).
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn pack_u8_mmla_neon(
    src: &[u8],
    lda: usize,
    cnt: usize,
    k: usize,
    kp: usize,
    dst: &mut [i8],
) {
    use std::arch::aarch64::*;
    let lay = Layout::Mmla;
    assert!(cnt == 0 || src.len() >= (cnt - 1) * lda + k);
    assert!(dst.len() >= a_len(cnt, kp) && kp >= k);
    let flip = vdupq_n_u8(0x80);
    let k16 = k / 16;
    let mut r = 0;
    while r < cnt {
        let r1 = if r + 1 < cnt { r + 1 } else { r };
        let p0 = src.as_ptr().add(r * lda);
        let p1 = src.as_ptr().add(r1 * lda);
        let base = lay.row_base(r, kp);
        for g in 0..k16 {
            let x0 = vreinterpretq_u64_u8(veorq_u8(vld1q_u8(p0.add(16 * g)), flip));
            let x1 = vreinterpretq_u64_u8(veorq_u8(vld1q_u8(p1.add(16 * g)), flip));
            let d = dst.as_mut_ptr().add(base + g * 2 * P * 8) as *mut u8;
            vst1q_u8(d, vreinterpretq_u8_u64(vzip1q_u64(x0, x1)));
            vst1q_u8(d.add(P * 8), vreinterpretq_u8_u64(vzip2q_u64(x0, x1)));
        }
        let rem = k - k16 * 16;
        if rem > 0 {
            // the last partial group through a zero-padded copy; only whole 8-byte groups that
            // exist inside `kp` are stored
            let mut t0 = [0x80u8; 16];
            let mut t1 = [0x80u8; 16];
            t0[..rem].copy_from_slice(&src[r * lda + k16 * 16..r * lda + k]);
            t1[..rem].copy_from_slice(&src[r1 * lda + k16 * 16..r1 * lda + k]);
            let x0 = vreinterpretq_u64_u8(veorq_u8(vld1q_u8(t0.as_ptr()), flip));
            let x1 = vreinterpretq_u64_u8(veorq_u8(vld1q_u8(t1.as_ptr()), flip));
            let d = dst.as_mut_ptr().add(base + k16 * 2 * P * 8) as *mut u8;
            vst1q_u8(d, vreinterpretq_u8_u64(vzip1q_u64(x0, x1)));
            if kp - k16 * 16 > 8 {
                vst1q_u8(d.add(P * 8), vreinterpretq_u8_u64(vzip2q_u64(x0, x1)));
            }
        }
        r += 2;
    }
}

/// [`pack_u8_plain`] with the fastest kernel for the layout.
pub(crate) fn pack_u8(
    src: &[u8],
    lda: usize,
    cnt: usize,
    k: usize,
    lay: Layout,
    kp: usize,
    dst: &mut [i8],
) {
    #[cfg(target_arch = "aarch64")]
    if lay == Layout::Mmla && features().neon {
        // SAFETY: NEON was detected at run time; the read and write ranges are asserted inside.
        unsafe { pack_u8_mmla_neon(src, lda, cnt, k, kp, dst) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if lay != Layout::Mmla && features().avx2 {
        // SAFETY: AVX2 (and so SSE2) was detected at run time; the read and write ranges are
        // asserted inside.
        unsafe { pack_u8_dot4_avx2(src, lda, cnt, k, lay, kp, dst) };
        return;
    }
    pack_u8_plain(src, lda, cnt, k, lay, kp, dst)
}

/// B packed in panels of 8 (`Vnni`: 16 or 8) columns.
#[derive(Debug, Clone)]
pub(crate) struct PackedB {
    pub n: usize,
    pub k: usize,
    pub kp: usize,
    pub layout: Layout,
    data: Vec<i8>,
    /// `Vnni` and `Blocks` only: each column's sum, zero padded to whole panels.
    sums: Vec<i32>,
    /// `Blocks` only: B (then `data` is empty).
    blocks: Option<Blocks>,
    /// No value is -128 (see `super::neon32`).
    #[cfg(target_arch = "arm")]
    no_min: bool,
}

impl PackedB {
    /// `get(j, kk)` is column `j`'s value at `kk` (that is, `B^T[j][kk]`), in the current layout.
    pub(crate) fn new(n: usize, k: usize, get: impl Fn(usize, usize) -> i8) -> PackedB {
        PackedB::with_layout(Layout::current(), n, k, get)
    }

    /// In the given layout; a matrix that does not suit `Blocks` becomes `Dot4` (see `layout`).
    pub(crate) fn with_layout(
        layout: Layout,
        n: usize,
        k: usize,
        get: impl Fn(usize, usize) -> i8,
    ) -> PackedB {
        if layout == Layout::Blocks {
            return PackedB::with_blocks(n, k, &get)
                .unwrap_or_else(|| PackedB::with_layout(Layout::Dot4, n, k, get));
        }
        let kp = layout.kp(k);
        let cols = layout.b_cols();
        let padded = n.div_ceil(cols) * cols;
        let mut data = vec![0i8; padded * kp];
        for j in 0..n {
            for kk in 0..k {
                data[layout.b_index(j, kk, kp)] = get(j, kk);
            }
        }
        let mut sums = Vec::new();
        if let Layout::Vnni { .. } = layout {
            sums.resize(padded, 0i32);
            column_sums(&mut sums[..n], k, get);
        }
        PackedB {
            n,
            k,
            kp,
            layout,
            #[cfg(target_arch = "arm")]
            no_min: !data.contains(&i8::MIN),
            data,
            sums,
            blocks: None,
        }
    }

    /// In the layout `Blocks`; `None` when the matrix does not suit it.
    fn with_blocks(n: usize, k: usize, get: impl Fn(usize, usize) -> i8) -> Option<PackedB> {
        let layout = Layout::Blocks;
        let kp = layout.kp(k);
        let value = |j: usize, kk: usize| if kk < k { get(j, kk) } else { 0 };
        let blocks = Blocks::pack(n, kp, value)?;
        let mut sums = vec![0i32; n.div_ceil(P) * P];
        column_sums(&mut sums[..n], k, &get);
        Some(PackedB {
            n,
            k,
            kp,
            layout,
            data: Vec::new(),
            sums,
            blocks: Some(blocks),
            #[cfg(target_arch = "arm")]
            no_min: false,
        })
    }

    /// Column `j`'s value at `kk`.
    #[cfg(test)]
    pub(crate) fn get(&self, j: usize, kk: usize) -> i8 {
        if let Some(b) = &self.blocks {
            return b.get(j, kk);
        }
        self.data[self.layout.b_index(j, kk, self.kp)]
    }
}

/// `sums[j]` = the sum of column `j`'s `k` values.
fn column_sums(sums: &mut [i32], k: usize, get: impl Fn(usize, usize) -> i8) {
    for (j, s) in sums.iter_mut().enumerate() {
        *s = (0..k).fold(0i32, |s, kk| s.wrapping_add(i32::from(get(j, kk))));
    }
}

#[inline(always)]
fn panel_plain(lay: Layout, a: &[i8], b: &[i8], kp: usize, acc: &mut [[i32; P]; P]) {
    *acc = [[0; P]; P];
    if lay == Layout::Mmla {
        for kk in 0..kp {
            for r in 0..P {
                let x = i32::from(a[lay.index(r, kk, kp)]);
                for c in 0..P {
                    acc[r][c] += x * i32::from(b[lay.index(c, kk, kp)]);
                }
            }
        }
        return;
    }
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

/// The portable twin for [`Layout::Vnni`], with the kernels' own arithmetic: per output
/// `start + sum_k (a + 128) * b` modulo 2^32, `start = (off - 128) * sum_k b` (see
/// [`gemm_vnni_x86`]).
fn gemm_vnni_plain(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize, off: i32) {
    let (lay, kp) = (b.layout, b.kp);
    for r in 0..m {
        for j in 0..b.n {
            let mut s = off.wrapping_sub(128).wrapping_mul(b.sums[j]);
            for kk in 0..kp {
                let x = i32::from(a[lay.index(r, kk, kp)] as u8);
                let y = i32::from(b.data[lay.b_index(j, kk, kp)]);
                s = s.wrapping_add(x * y);
            }
            out[r * ldo + j] = s;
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
            panel_plain(b.layout, ap, bp, kp, &mut acc);
            for (r, row) in acc.iter().enumerate().take(mr) {
                let o = (ip * P + r) * ldo + jp * P;
                out[o..o + nr].copy_from_slice(&row[..nr]);
            }
        }
    }
}

/// The portable twin.
pub(crate) fn gemm_plain(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize) {
    if let Layout::Vnni { .. } = b.layout {
        return gemm_vnni_plain(a, m, b, out, ldo, 0);
    }
    if let Some(blocks) = &b.blocks {
        return maddubs::gemm_plain(a, m, blocks, &b.sums, out, ldo, 0);
    }
    gemm_body(a, m, b, out, ldo)
}

/// The x86 kernel for the `dot4` layout, generic over the vector operations of `super::x86`:
/// the hardware in [`gemm_avx2`], the lane model in the tests.
///
/// Per output the plain loop's arithmetic: `acc[r][c] = sum_g sum_t a[g][4r + t] * b[g][4c + t]`
/// over the K groups `g` of 4 values (A's 32 bytes of a group hold rows 0..7 at `4 r`, B's
/// columns 0..7 at `4 c`), every product of two int8 exact and every sum modulo 2^32, which is
/// the plain `+=` whenever that does not overflow (and integer sums do not depend on the order).
///
/// Four rows at a time (eight accumulators and the operands fit the 16 registers), per group:
/// * B's columns 0..3 and 4..7 sign-extended to 16 bits (`cvt_i8_i16`): `blo` lane `4c + t`
///   holds `b[c][t]`, `bhi` the same for columns 4..7;
/// * the four rows' 16 bytes sign-extended: 64-bit lane `q` holds row `q`'s four values, and
///   `permute4x64::<q * 0x55>` copies it to all four 64-bit lanes, so lane `4c + t` is `a[q][t]`;
/// * `madd_i16(blo, aq)` gives 32-bit lane `2c + p` = `b[c][2p] a[q][2p] + b[c][2p+1] a[q][2p+1]`.
///   Each product is in [-16256, 16384] (operands in [-128, 127]), a pair in [-32512, 32768]:
///   exact in the i32 lane. `vpmaddwd` does not saturate (its one wrap needs four -32768 inputs,
///   impossible after sign extension of int8). `vpmaddubsw`, which does saturate, is not used.
/// * after the last group, `hadd_i32(lo, hi)` adds the pair halves of each column (half 0 of the
///   result is columns `[0, 1, 4, 5]`, half 1 `[2, 3, 6, 7]`) and `permute4x64::<0b11_01_10_00>`
///   (64-bit lanes 0, 2, 1, 3) puts the columns in order.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn gemm_dot4_x86<V: super::x86::Simd>(
    a: &[i8],
    m: usize,
    b: &PackedB,
    out: &mut [i32],
    ldo: usize,
) {
    let kp = b.kp;
    debug_assert!(b.layout == Layout::Dot4 && kp.is_multiple_of(4));
    for ip in 0..m.div_ceil(P) {
        let pa = a.as_ptr().add(ip * P * kp).cast::<u8>();
        let mr = P.min(m - ip * P);
        for jp in 0..b.n.div_ceil(P) {
            let pb = b.data.as_ptr().add(jp * P * kp).cast::<u8>();
            let nr = P.min(b.n - jp * P);
            for half in 0..mr.div_ceil(4) {
                let z = V::zero_i();
                let (mut lo, mut hi) = ([z; 4], [z; 4]);
                let mut o = 0;
                while o < kp * P {
                    let blo = V::cvt_i8_i16(V::loadu_h(pb.add(o)));
                    let bhi = V::cvt_i8_i16(V::loadu_h(pb.add(o + 16)));
                    let a4 = V::cvt_i8_i16(V::loadu_h(pa.add(o + 16 * half)));
                    macro_rules! row {
                        ($q:expr, $imm:expr) => {
                            let aq = V::permute4x64::<$imm>(a4);
                            lo[$q] = V::add_i32(lo[$q], V::madd_i16(blo, aq));
                            hi[$q] = V::add_i32(hi[$q], V::madd_i16(bhi, aq));
                        };
                    }
                    row!(0, 0x00);
                    row!(1, 0x55);
                    row!(2, 0xaa);
                    row!(3, 0xff);
                    o += P * 4;
                }
                for q in 0..4 {
                    let r = 4 * half + q;
                    if r >= mr {
                        break;
                    }
                    let s = V::permute4x64::<0b11_01_10_00>(V::hadd_i32(lo[q], hi[q]));
                    let o = (ip * P + r) * ldo + jp * P;
                    if nr == P {
                        V::storeu_i(out.as_mut_ptr().add(o).cast(), s);
                    } else {
                        let mut t = [0i32; P];
                        V::storeu_i(t.as_mut_ptr().cast(), s);
                        out[o..o + nr].copy_from_slice(&t[..nr]);
                    }
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn gemm_avx2(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize) {
    gemm_dot4_x86::<super::x86::Avx2>(a, m, b, out, ldo)
}

/// `R` rows by `C` panels of `V::W` columns of [`gemm_vnni_x86`]: `pa` is row 0's first group
/// inside its A panel, `pb` the first B panel, `start` the accumulators' starting values, one per
/// column. Writes `R` rows of `cols` columns (more than `C - 1` whole panels) to `out`.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn vnni_block<V: super::wide::Dot, const R: usize, const C: usize>(
    pa: *const u8,
    pb: *const u8,
    kp: usize,
    start: &[V::I; 3],
    out: *mut i32,
    ldo: usize,
    cols: usize,
) {
    let mut acc = [[start[0]; C]; R];
    for row in acc.iter_mut() {
        row.copy_from_slice(&start[..C]);
    }
    for g in 0..kp / 4 {
        let mut bv = [start[0]; C];
        for (c, v) in bv.iter_mut().enumerate() {
            *v = V::loadu_i(pb.add(c * V::W * kp + g * V::W * 4));
        }
        for (r, row) in acc.iter_mut().enumerate() {
            let group = pa.add(g * P * 4 + r * 4).cast::<i32>().read_unaligned();
            let av = V::set1_i32(group);
            for (s, &v) in row.iter_mut().zip(&bv) {
                *s = V::dpbusd(*s, av, v);
            }
        }
    }
    for (r, row) in acc.iter().enumerate() {
        for (c, &v) in row.iter().enumerate() {
            let dst = out.add(r * ldo + c * V::W);
            let nr = V::W.min(cols - c * V::W);
            if nr == V::W {
                V::storeu_i(dst.cast(), v);
            } else {
                let mut t = [0i32; 16];
                V::storeu_i(t.as_mut_ptr().cast(), v);
                std::ptr::copy_nonoverlapping(t.as_ptr(), dst, nr);
            }
        }
    }
}

/// The `vpdpbusd` kernel, generic over `super::wide`: 512-bit in [`gemm_avx512_vnni`], 256-bit in
/// [`gemm_avx_vnni`], the lane models in the tests. Computes `sum_k (a[i][k] + off) * b[j][k]`.
///
/// Exactness. `vpdpbusd` adds to each 32-bit lane four products of an unsigned byte (second
/// operand) and a signed byte (third). A is packed as `u = a + 128`, in [0, 255], so with
/// `S = sum_k b[k]`
///
/// ```text
/// sum_k (a + off) * b = sum_k u * b + (off - 128) * S
/// ```
///
/// and the accumulator starts at `(off - 128) * S`. One product is in [-32640, 32385] and a group
/// of four in [-130560, 129540], exact inside the instruction; the additions into the lane are
/// modulo 2^32 (the form without saturation; `vpdpbusds` is not used), as are the multiplication
/// and the start. Everything is therefore exact modulo 2^32, whatever the partial sums do, and
/// equals the other kernels' result, which is computed modulo 2^32 too. K padding: B's bytes are
/// zero there, so A's do not matter.
///
/// Shape: up to three B panels by eight rows (512 bits: 24 accumulators, 3 B registers and one
/// broadcast of 32) or by four rows (256 bits: 12 + 3 + 1 of 16). A strip of three B panels meets
/// all of A before the next strip, so for the text encoder's sizes it is read from the L1 cache.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn gemm_vnni_x86<V: super::wide::Dot>(
    a: &[i8],
    m: usize,
    b: &PackedB,
    out: &mut [i32],
    ldo: usize,
    off: i32,
) {
    let kp = b.kp;
    let panels = b.n.div_ceil(V::W);
    assert!(b.layout == Layout::Vnni { cols: V::W } && kp.is_multiple_of(4));
    assert!(b.data.len() >= panels * V::W * kp && b.sums.len() >= panels * V::W);
    assert!(a.len() >= a_len(m, kp));
    assert!(m == 0 || b.n == 0 || (ldo >= b.n && out.len() >= (m - 1) * ldo + b.n));
    let scale = V::set1_i32(off.wrapping_sub(128));
    let mut jp = 0;
    while jp < panels {
        // four panels left: two and two, not three and one (one alone waits for its own results)
        let c = match panels - jp {
            1 => 1,
            2 | 4 => 2,
            _ => 3,
        };
        let cols = (c * V::W).min(b.n - jp * V::W);
        let pb = b.data.as_ptr().add(jp * V::W * kp).cast::<u8>();
        let mut start = [scale; 3];
        for (q, s) in start.iter_mut().enumerate().take(c) {
            let sums = b.sums.as_ptr().add((jp + q) * V::W);
            *s = V::mullo_i32(scale, V::loadu_i(sums.cast()));
        }
        let mut r = 0;
        while r < m {
            let left = (m - r).min(P - r % P);
            let pa = a.as_ptr().add(r / P * P * kp + r % P * 4).cast::<u8>();
            let po = out.as_mut_ptr().add(r * ldo + jp * V::W);
            macro_rules! rows {
                ($r:literal) => {{
                    match c {
                        1 => vnni_block::<V, $r, 1>(pa, pb, kp, &start, po, ldo, cols),
                        2 => vnni_block::<V, $r, 2>(pa, pb, kp, &start, po, ldo, cols),
                        _ => vnni_block::<V, $r, 3>(pa, pb, kp, &start, po, ldo, cols),
                    }
                    r += $r;
                }};
            }
            if V::W == 16 && left == 8 {
                rows!(8)
            } else if left >= 4 {
                rows!(4)
            } else if left >= 2 {
                rows!(2)
            } else {
                rows!(1)
            }
        }
        jp += c;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,avx512f,avx512bw,avx512dq,avx512vl,avx512vnni")]
unsafe fn gemm_avx512_vnni(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize, off: i32) {
    gemm_vnni_x86::<super::wide::Avx512>(a, m, b, out, ldo, off)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,avxvnni")]
unsafe fn gemm_avx_vnni(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize, off: i32) {
    gemm_vnni_x86::<super::x86::Avx2>(a, m, b, out, ldo, off)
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

/// One `SMMLA`: `acc += [a.lo; a.hi] x [b.lo; b.hi]^T` as a 2x2 block `[r0c0, r0c1, r1c0, r1c1]`.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon,i8mm")]
#[inline]
pub(super) unsafe fn smmla(
    acc: std::arch::aarch64::int32x4_t,
    a: std::arch::aarch64::int8x16_t,
    b: std::arch::aarch64::int8x16_t,
) -> std::arch::aarch64::int32x4_t {
    let mut r = acc;
    std::arch::asm!(
        "smmla {r:v}.4s, {a:v}.16b, {b:v}.16b",
        r = inout(vreg) r,
        a = in(vreg) a,
        b = in(vreg) b,
        options(pure, nomem, nostack, preserves_flags)
    );
    r
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon,i8mm")]
unsafe fn gemm_mmla(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize) {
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
            // acc[row pair][column pair]
            let mut acc = [[z; 4]; 4];
            let mut o = 0;
            while o < kp * P {
                let av = [
                    vld1q_s8(pa.add(o)),
                    vld1q_s8(pa.add(o + 16)),
                    vld1q_s8(pa.add(o + 32)),
                    vld1q_s8(pa.add(o + 48)),
                ];
                let bv = [
                    vld1q_s8(pb.add(o)),
                    vld1q_s8(pb.add(o + 16)),
                    vld1q_s8(pb.add(o + 32)),
                    vld1q_s8(pb.add(o + 48)),
                ];
                for (accr, &ar) in acc.iter_mut().zip(&av) {
                    for (accc, &bc) in accr.iter_mut().zip(&bv) {
                        *accc = smmla(*accc, ar, bc);
                    }
                }
                o += 64;
            }
            for (rp, accr) in acc.iter().enumerate() {
                for half in 0..2 {
                    let r = rp * 2 + half;
                    if r >= mr {
                        break;
                    }
                    let pick = |x: int32x4_t, y: int32x4_t| {
                        let (x, y) = (vreinterpretq_s64_s32(x), vreinterpretq_s64_s32(y));
                        vreinterpretq_s32_s64(if half == 0 {
                            vzip1q_s64(x, y)
                        } else {
                            vzip2q_s64(x, y)
                        })
                    };
                    let lo = pick(accr[0], accr[1]);
                    let hi = pick(accr[2], accr[3]);
                    if nr == P {
                        let dst = out.as_mut_ptr().add((ip * P + r) * ldo + jp * P);
                        vst1q_s32(dst, lo);
                        vst1q_s32(dst.add(4), hi);
                    } else {
                        let mut tmp = [0i32; P];
                        vst1q_s32(tmp.as_mut_ptr(), lo);
                        vst1q_s32(tmp.as_mut_ptr().add(4), hi);
                        let o = (ip * P + r) * ldo + jp * P;
                        out[o..o + nr].copy_from_slice(&tmp[..nr]);
                    }
                }
            }
        }
    }
}

/// `out[i * ldo + j] = a[i] . b[j]` for `i < m`, `j < b.n`; `a` packed with `b.layout`.
pub(crate) fn gemm(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize) {
    gemm_offset(a, m, b, out, ldo, 0);
}

/// [`gemm`] of `a + off`: `out[i * ldo + j] = sum_k (a[i][k] + off) * b[j][k]` modulo 2^32, where
/// the kernel can add the offset's term for nothing. Returns whether it did; if not, `out` holds
/// [`gemm`]'s result and the caller adds `off * sum_k b[j][k]`.
#[must_use]
pub(crate) fn gemm_with_offset(
    a: &[i8],
    m: usize,
    b: &PackedB,
    out: &mut [i32],
    ldo: usize,
    off: i32,
) -> bool {
    let takes_offset = matches!(b.layout, Layout::Vnni { .. } | Layout::Blocks);
    gemm_offset(a, m, b, out, ldo, if takes_offset { off } else { 0 });
    takes_offset
}

/// `off` must be 0 unless the layout is `Vnni` or `Blocks`.
fn gemm_offset(a: &[i8], m: usize, b: &PackedB, out: &mut [i32], ldo: usize, off: i32) {
    assert!(a.len() >= a_len(m, b.kp), "packed A too short");
    assert!(
        m == 0 || b.n == 0 || out.len() >= (m - 1) * ldo + b.n,
        "output too short"
    );
    assert!(ldo >= b.n);
    let f = features();
    if let Layout::Vnni { cols } = b.layout {
        #[cfg(target_arch = "x86_64")]
        if cols == 16 && f.avx512_vnni {
            // SAFETY: the CPU has the AVX-512 set (checked at run time); reads stay inside whole
            // packed panels and stores inside the output, as asserted above and inside.
            unsafe { gemm_avx512_vnni(a, m, b, out, ldo, off) };
            return;
        }
        #[cfg(target_arch = "x86_64")]
        if cols == 8 && f.avx_vnni {
            // SAFETY: the CPU has AVX2 and AVX-VNNI (checked at run time); bounds as above.
            unsafe { gemm_avx_vnni(a, m, b, out, ldo, off) };
            return;
        }
        let _ = (cols, f);
        return gemm_vnni_plain(a, m, b, out, ldo, off);
    }
    if let Some(blocks) = &b.blocks {
        #[cfg(target_arch = "x86_64")]
        if f.avx2 {
            // SAFETY: the CPU has AVX2 (checked at run time); reads stay inside whole packed
            // panels and stores inside the output, as asserted above and inside.
            unsafe { maddubs::gemm_avx2(a, m, blocks, &b.sums, out, ldo, off) };
            return;
        }
        return maddubs::gemm_plain(a, m, blocks, &b.sums, out, ldo, off);
    }
    debug_assert_eq!(off, 0);
    if b.layout == Layout::Mmla {
        #[cfg(target_arch = "aarch64")]
        if f.i8mm {
            // SAFETY: the CPU has FEAT_I8MM (checked at run time); reads stay inside whole packed
            // panels and stores inside the output as asserted above.
            unsafe { gemm_mmla(a, m, b, out, ldo) };
            return;
        }
        return gemm_plain(a, m, b, out, ldo);
    }
    #[cfg(target_arch = "aarch64")]
    if f.dotprod {
        // SAFETY: the CPU has FEAT_DotProd (checked at run time); all reads stay inside the packed
        // buffers (A holds whole panels, asserted above; B holds whole panels by construction) and
        // full-width stores only happen for rows < m and whole 8-column panels inside `n <= ldo`.
        unsafe { gemm_sdot(a, m, b, out, ldo) };
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if f.avx2 {
        // SAFETY: the CPU has AVX2 (checked at run time); reads stay inside whole packed panels
        // (A asserted above, B by construction), full 8-column stores only for rows < m and
        // whole panels inside `n <= ldo`.
        unsafe { gemm_avx2(a, m, b, out, ldo) };
        return;
    }
    #[cfg(target_arch = "arm")]
    if f.neon {
        // SAFETY: NEON was detected at run time; the buffers are asserted above and inside.
        unsafe { super::neon32::gemm_dot4(a, m, &b.data, b.n, b.kp, b.no_min, out, ldo) };
        return;
    }
    let _ = f;
    gemm_plain(a, m, b, out, ldo)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUTS: [Layout; 4] = [
        Layout::Dot4,
        Layout::Mmla,
        Layout::Vnni { cols: 8 },
        Layout::Vnni { cols: 16 },
    ];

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
            for lay in LAYOUTS {
                let pb = PackedB::with_layout(lay, n, k, |j, kk| bt[j * k + kk]);
                let mut ap = vec![0i8; a_len(m, pb.kp)];
                pack_a(&a, k, m, k, lay, pb.kp, &mut ap);
                for r in 0..m {
                    for kk in 0..k {
                        let flip = lay.a_flip() as i8;
                        assert_eq!(ap[lay.index(r, kk, pb.kp)], a[r * k + kk] ^ flip);
                    }
                }
                let mut p = vec![0i32; m * n];
                gemm_plain(&ap, m, &pb, &mut p, n);
                assert_eq!(p, want, "plain {lay:?} {m}x{n}x{k}");
                let mut q = vec![0i32; m * n];
                gemm(&ap, m, &pb, &mut q, n);
                assert_eq!(q, want, "dispatch {lay:?} {m}x{n}x{k}");
            }
        }
    }

    #[test]
    fn u8_packing_twins_match() {
        for &(cnt, k, lda) in &[
            (1usize, 16usize, 16usize),
            (7, 48, 50),
            (16, 37, 40),
            (9, 128, 128),
            (3, 5, 5),
        ] {
            let src: Vec<u8> = (0..cnt * lda).map(|i| (i * 37 % 251) as u8).collect();
            for lay in LAYOUTS {
                let kp = lay.kp(k);
                let mut a = vec![0i8; a_len(cnt, kp)];
                let mut b = vec![0i8; a_len(cnt, kp)];
                pack_u8_plain(&src, lda, cnt, k, lay, kp, &mut a);
                pack_u8(&src, lda, cnt, k, lay, kp, &mut b);
                for r in 0..cnt {
                    for kk in 0..k {
                        let i = lay.index(r, kk, kp);
                        let flip = 0x80 ^ lay.a_flip();
                        assert_eq!(a[i], (src[r * lda + kk] ^ flip) as i8);
                        assert_eq!(b[i], a[i], "{lay:?} {cnt}x{k} r {r} kk {kk}");
                    }
                }
            }
        }
    }

    /// The x86 `dot4` u8 packing on the lane model (every machine) and on the hardware (x86-64
    /// with AVX2) against the plain packing: every byte of the buffer, including the padding and
    /// the rows past `cnt` that both must leave alone (the buffers start with the same filler).
    #[test]
    fn x86_u8_packing_matches_plain() {
        let lays = [Layout::Dot4, Layout::Vnni { cols: 16 }];
        for &(cnt, k, lda) in &[
            (1usize, 16usize, 16usize),
            (8, 16, 16),
            (8, 15, 17),
            (7, 48, 50),
            (16, 37, 40),
            (9, 128, 128),
            (24, 260, 261),
            (3, 5, 5),
            (0, 16, 16),
        ] {
            let src: Vec<u8> = (0..cnt * lda + 1).map(|i| (i * 37 % 256) as u8).collect();
            for lay in lays {
                let kp = lay.kp(k);
                let fill = |i: usize| (i * 11 % 256) as u8 as i8;
                let mut want: Vec<i8> = (0..a_len(cnt, kp) + 8).map(fill).collect();
                pack_u8_plain(&src, lda, cnt, k, lay, kp, &mut want);
                let mut got: Vec<i8> = (0..want.len()).map(fill).collect();
                // SAFETY: the lane model touches only the slices, whose sizes are asserted inside.
                unsafe {
                    pack_u8_dot4_x86::<crate::ops::x86::Emu>(&src, lda, cnt, k, lay, kp, &mut got)
                };
                assert_eq!(got, want, "model {cnt}x{k}");
                #[cfg(target_arch = "x86_64")]
                if features().avx2 {
                    let mut hw: Vec<i8> = (0..want.len()).map(fill).collect();
                    // SAFETY: AVX2 was detected; the slices are sized as asserted inside.
                    unsafe { pack_u8_dot4_avx2(&src, lda, cnt, k, lay, kp, &mut hw) };
                    assert_eq!(hw, want, "avx2 {cnt}x{k}");
                }
            }
        }
    }

    /// The x86 kernel on the lane model (every machine) and on the hardware (x86-64 with AVX2)
    /// against the plain loop: random operands, the extremes of int8 in every combination, and
    /// shapes with partial panels, partial four-row halves and K not a multiple of 4.
    #[test]
    fn x86_kernel_matches_plain() {
        let mut s = 777u32;
        let mut rnd = || {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (s >> 16) as u8 as i8
        };
        let lay = Layout::Dot4;
        for &(m, n, k) in &[
            (1usize, 1usize, 1usize),
            (3, 5, 7),
            (4, 8, 4),
            (5, 9, 13),
            (8, 8, 16),
            (13, 17, 47),
            (16, 24, 256),
            (9, 3, 1024),
            (64, 40, 96),
        ] {
            for fill in 0..5 {
                let pick = |i: usize, r: i8| match fill {
                    0 => r,
                    1 => -128,
                    2 => 127,
                    3 => [-128, 127, 0, -1][i % 4],
                    _ => [127, -128, -128, 1, r][i % 5],
                };
                let a: Vec<i8> = (0..m * k).map(|i| pick(i, rnd())).collect();
                let bt: Vec<i8> = (0..n * k).map(|i| pick(i * 7 + 1, rnd())).collect();
                let pb = PackedB::with_layout(lay, n, k, |j, kk| bt[j * k + kk]);
                let mut ap = vec![0i8; a_len(m, pb.kp)];
                pack_a(&a, k, m, k, lay, pb.kp, &mut ap);
                let ldo = n + 3;
                let mut want = vec![7i32; m * ldo];
                gemm_plain(&ap, m, &pb, &mut want, ldo);
                let mut got = vec![7i32; m * ldo];
                // SAFETY: the lane model touches only the buffers, whose sizes `gemm` asserts.
                unsafe { gemm_dot4_x86::<crate::ops::x86::Emu>(&ap, m, &pb, &mut got, ldo) };
                assert_eq!(got, want, "model {m}x{n}x{k} fill {fill}");
                #[cfg(target_arch = "x86_64")]
                if features().avx2 {
                    let mut hw = vec![7i32; m * ldo];
                    // SAFETY: AVX2 was detected; the buffers are sized as `gemm` asserts.
                    unsafe { gemm_avx2(&ap, m, &pb, &mut hw, ldo) };
                    assert_eq!(hw, want, "avx2 {m}x{n}x{k} fill {fill}");
                }
            }
        }
    }

    /// The 256-bit kernel of `gemm_avx_vnni` for a processor with AVX-512 but without AVX-VNNI.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,avx512f,avx512bw,avx512dq,avx512vl,avx512vnni")]
    unsafe fn gemm_vnni_256_evex(
        a: &[i8],
        m: usize,
        b: &PackedB,
        out: &mut [i32],
        ldo: usize,
        off: i32,
    ) {
        gemm_vnni_x86::<crate::ops::wide::Avx2Evex>(a, m, b, out, ldo, off)
    }

    /// The `vpdpbusd` kernel on the lane models of both widths (every machine) and on the hardware
    /// (where the CPU has it; the log says which ran) against sums taken in 64 bits straight from
    /// the operands: random values, the extremes of int8 in every combination, uint8 inputs at 0
    /// and 255, offsets up to the ends of i32, every row and column remainder, K not a multiple
    /// of 4, and guard values around the output.
    #[test]
    fn x86_vnni_kernels_match_the_exact_sums() {
        let mut s = 4242u32;
        let mut rnd = || {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (s >> 16) as u8
        };
        let f = features();
        println!(
            "int8 vpdpbusd kernels on the hardware: 512-bit {0}, 256-bit {1} (EVEX form {0})",
            if f.avx512_vnni { "run" } else { "SKIPPED" },
            if f.avx_vnni { "run" } else { "SKIPPED" }
        );
        let mut shapes = vec![(13usize, 17usize, 47usize), (16, 64, 256), (9, 3, 1024)];
        shapes.extend((1..=17).map(|m| (m, 1 + m * 5 % 19, 1 + m * 3 % 14)));
        shapes.extend((1..=82).step_by(3).map(|n| (1 + n % 11, n, 1 + n % 9)));
        shapes.extend([
            (8, 48, 4),
            (8, 64, 8),
            (8, 80, 12),
            (24, 96, 260),
            (0, 5, 4),
        ]);
        for &(m, n, k) in &shapes {
            for fill in 0..6 {
                let pick = |i: usize, r: u8| match fill {
                    0 => r,
                    1 => 0x00,
                    2 => 0xff,
                    3 => [0x00, 0xff, 0x80, 0x7f][i % 4],
                    4 => [0xff, 0x00, 0x00, 0x81, r][i % 5],
                    _ => 0xff * ((i / 3) % 2) as u8,
                };
                // A as uint8 (the packed int8 value is x - 128); B as int8 over its whole range
                let x: Vec<u8> = (0..m * k).map(|i| pick(i, rnd())).collect();
                let bt: Vec<i8> = (0..n * k)
                    .map(|i| (pick(i * 7 + 1, rnd()) ^ if fill % 2 == 0 { 0x80 } else { 0 }) as i8)
                    .collect();
                let ldo = n + 3;
                for off in [0, 128, -127, 7, i32::MIN, i32::MAX] {
                    let mut want = vec![7i32; m * ldo];
                    for i in 0..m {
                        for j in 0..n {
                            let sum: i64 = (0..k)
                                .map(|kk| {
                                    (i64::from(x[i * k + kk]) - 128 + i64::from(off))
                                        * i64::from(bt[j * k + kk])
                                })
                                .sum();
                            want[i * ldo + j] = sum as i32; // modulo 2^32
                        }
                    }
                    for cols in [8usize, 16] {
                        let lay = Layout::Vnni { cols };
                        let what = format!("{cols} columns, {m}x{n}x{k} fill {fill} off {off}");
                        let pb = PackedB::with_layout(lay, n, k, |j, kk| bt[j * k + kk]);
                        // stale bytes wherever packing writes nothing must not matter
                        let mut ap = vec![0x55i8; a_len(m, pb.kp)];
                        pack_u8(&x, k, m, k, lay, pb.kp, &mut ap);
                        let mut plain = vec![7i32; m * ldo];
                        gemm_vnni_plain(&ap, m, &pb, &mut plain, ldo, off);
                        assert_eq!(plain, want, "plain {what}");
                        let mut got = vec![7i32; m * ldo];
                        // SAFETY: the lane models touch only the buffers, sizes asserted inside.
                        unsafe {
                            if cols == 8 {
                                gemm_vnni_x86::<crate::ops::x86::Emu>(
                                    &ap, m, &pb, &mut got, ldo, off,
                                )
                            } else {
                                gemm_vnni_x86::<crate::ops::wide::Emu16>(
                                    &ap, m, &pb, &mut got, ldo, off,
                                )
                            }
                        };
                        assert_eq!(got, want, "model {what}");
                        #[cfg(target_arch = "x86_64")]
                        {
                            let mut hw = vec![7i32; m * ldo];
                            if cols == 16 && f.avx512_vnni {
                                // SAFETY: the AVX-512 set was detected; sizes asserted inside.
                                unsafe { gemm_avx512_vnni(&ap, m, &pb, &mut hw, ldo, off) };
                                assert_eq!(hw, want, "avx512 vnni {what}");
                            }
                            if cols == 8 && f.avx_vnni {
                                // SAFETY: AVX2 and AVX-VNNI were detected; sizes asserted inside.
                                unsafe { gemm_avx_vnni(&ap, m, &pb, &mut hw, ldo, off) };
                                assert_eq!(hw, want, "avx vnni {what}");
                            }
                            if cols == 8 && f.avx512_vnni {
                                let mut hw = vec![7i32; m * ldo];
                                // SAFETY: the AVX-512 set was detected; sizes asserted inside.
                                unsafe { gemm_vnni_256_evex(&ap, m, &pb, &mut hw, ldo, off) };
                                assert_eq!(hw, want, "256-bit EVEX {what}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn extremes_do_not_overflow() {
        // 2048 products of -128 * -128 = 33.5M: well inside i32.
        let k = 2048;
        let a = vec![-128i8; 8 * k];
        for lay in LAYOUTS {
            let pb = PackedB::with_layout(lay, 8, k, |_, _| -128);
            let mut ap = vec![0i8; a_len(8, pb.kp)];
            pack_a(&a, k, 8, k, lay, pb.kp, &mut ap);
            let mut out = vec![0i32; 64];
            gemm(&ap, 8, &pb, &mut out, 8);
            assert!(out.iter().all(|&v| v == 128 * 128 * k as i32));
        }
    }
}
