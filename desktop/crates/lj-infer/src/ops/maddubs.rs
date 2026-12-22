// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The int8 matrix product for x86-64 processors with AVX2 but without `vpdpbusd`, for a constant
//! B: `vpmaddubsw`, which multiplies 32 bytes at once, made exact by how B is packed.
//!
//! A's values are the bytes `u = a + 128`, in [0, 255], as for `vpdpbusd` (`Layout::Vnni` packs A
//! the same way). `vpmaddubsw` multiplies them by B's signed bytes and adds the products in pairs
//! into 16-bit lanes, clamping what does not fit. The kernel adds the results of a *block* of up
//! to 16 K groups in those 16-bit lanes before it widens them once, so that nearly every
//! multiplication does useful work. Both steps are exact for every possible A when B's weights
//! satisfy two conditions, which the packing establishes:
//!
//! 1. *Pair*: `|w0 + w1| <= 128` for the two weights of a pair. Weights of different signs satisfy
//!    it always; of the same sign it says `|w0| + |w1| <= 128`. The pair's sum is then in
//!    `[-255 * 128, 255 * 128]` = [-32640, 32640], inside i16: `vpmaddubsw` never clamps.
//! 2. *Block*: the magnitudes of the weights that one 16-bit lane meets in a block add up to at
//!    most 255. The lane's running sum of `u * w` is kept modulo 2^16 and may leave i16; but
//!    `sum a * w = sum u * w - 128 * sum w` is at most `128 * 255 = 32640` in size. So after the
//!    lane's constant `-128 * sum w` (the block's *bias*, stored after its weights) is added,
//!    again modulo 2^16, the lane holds `sum a * w` itself, and `vpmaddwd` by ones widens it.
//!
//! Weights that break a condition are taken out of the main stream (a zero stays there) and put
//! into *extra* vectors, 8 columns by 4 K values each like the stream's, which satisfy condition 1
//! and are multiplied and widened one by one. Main stream plus extras is B exactly, so every sum is
//! exact whatever the matrix. A trained matrix needs few extras: in the text encoder's, between 0
//! and 9 % of the vectors. The packing picks the block length of each strip of columns by the work
//! the kernel would have, and gives up (`None`: the caller packs for `vpmaddwd`) when a matrix
//! needs so many extras that they cost memory and time, as one of -128 everywhere would.
//!
//! All 32-bit sums are modulo 2^32, as in the other kernels.

use super::igemm::P;

/// Vectors of 32 bytes on 32-byte boundaries: no load of B crosses a cache line.
#[derive(Debug, Clone, Copy)]
#[repr(C, align(32))]
struct Bytes([i8; 32]);

/// Eight sums, aligned like [`Bytes`].
#[cfg(any(target_arch = "x86_64", test))]
#[derive(Clone, Copy)]
#[repr(C, align(32))]
struct Sums([i32; P]);

/// B panels (of 8 columns) in a strip. With two panels by four rows, the eight sums, the two
/// vectors of B, A's four values and a product take 12 of the 16 registers.
const STRIP: usize = 2;
/// The widest strip the kernel knows (the benchmark tries it).
const MAX_STRIP: usize = 3;
/// The block lengths the packing chooses from, in K groups.
const BLOCKS: [usize; 7] = [1, 2, 3, 4, 6, 8, 16];
/// The largest sum of magnitudes a 16-bit lane may meet in a block.
const LANE_MAX: u16 = 255;

/// Condition 1 of the module's comment.
#[inline(always)]
fn pair_fits(w0: i8, w1: i8) -> bool {
    (i32::from(w0) + i32::from(w1)).abs() <= 128
}

/// One extra vector: the K group and the panel (within its strip) it belongs to.
#[derive(Debug, Clone, Copy)]
struct Extra {
    group: u32,
    panel: u32,
}

/// Columns `8 * first ..`, `panels` panels of them.
///
/// Its vectors in [`Blocks::data`], from `data` on: for each block of `block` K groups (the last
/// may be shorter) and each of its groups one vector per panel (bytes `4 c + t`: column `c`, K
/// value `t` of the group), then one bias vector per panel (16-bit lanes); after the last block
/// the extra vectors, in the order of `extra`.
#[derive(Debug, Clone)]
struct Strip {
    first: usize,
    panels: usize,
    block: usize,
    data: usize,
    extra: std::ops::Range<usize>,
}

/// A packed B.
#[derive(Debug, Clone)]
pub(crate) struct Blocks {
    n: usize,
    groups: usize,
    strips: Vec<Strip>,
    data: Vec<Bytes>,
    extra: Vec<Extra>,
    /// Per column (padded to whole panels) `-128 * (the sum of its extra weights)`: the extras are
    /// multiplied by `u`, not by `a`.
    lift: Vec<i32>,
}

/// How [`Blocks::pack`] packs; the benchmark tries others than the default.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Shape {
    /// Panels per strip, 1 to [`MAX_STRIP`].
    pub strip: usize,
    /// The block length of every strip; `None` picks the cheapest for each.
    pub block: Option<usize>,
    /// Packs a matrix that needs any number of extra vectors.
    pub any: bool,
}

impl Default for Shape {
    fn default() -> Shape {
        Shape {
            strip: STRIP,
            block: None,
            any: false,
        }
    }
}

/// The kernel's work on four rows of a strip, in instructions, the multiplications (which only one
/// or two of a processor's ports take) counted twice. Per group: B's vectors and A's four values
/// loaded, a product and a sum per vector and row. Per block: no sum for the first group, the
/// biases and the ones loaded, then add, widen, add and store. Per extra: one load and per row a
/// load, two multiplications, an addition and a store.
fn cost(groups: usize, panels: usize, block: usize, extras: usize) -> usize {
    groups * (13 * panels + 4) + groups.div_ceil(block) * (17 * panels + 1) + extras * 29
}

impl Blocks {
    /// Packs `n` columns of `kp` values (a multiple of 4), `get(j, kk)` being column `j`'s value
    /// at `kk < kp`. `None` when that takes more than a quarter as many extra vectors as B has.
    pub(crate) fn pack(
        shape: Shape,
        n: usize,
        kp: usize,
        get: impl Fn(usize, usize) -> i8,
    ) -> Option<Blocks> {
        assert!(kp.is_multiple_of(4) && (1..=MAX_STRIP).contains(&shape.strip));
        assert!(shape.block != Some(0));
        let groups = kp / 4;
        let panels = n.div_ceil(P);
        let mut out = Blocks {
            n,
            groups,
            strips: Vec::with_capacity(panels.div_ceil(shape.strip)),
            data: Vec::new(),
            extra: Vec::new(),
            lift: vec![0; panels * P],
        };
        let mut raw: Vec<Bytes> = Vec::new();
        let mut first = 0;
        while first < panels {
            let c = match panels - first {
                4 if shape.strip == 3 => 2, // two and two rather than three and one
                left => left.min(shape.strip),
            };
            // the strip as it is, one vector per group and panel
            raw.clear();
            for g in 0..groups {
                for p in first..first + c {
                    raw.push(Bytes(std::array::from_fn(|i| {
                        let j = p * P + i / 4;
                        if j < n {
                            get(j, 4 * g + i % 4)
                        } else {
                            0
                        }
                    })));
                }
            }
            let block = shape.block.unwrap_or_else(|| best_block(&raw, groups, c));
            out.add_strip(first, c, block, &mut raw);
            first += c;
        }
        if !shape.any && out.extra.len() * 4 > panels * groups {
            return None;
        }
        out.data.shrink_to_fit();
        Some(out)
    }

    /// Splits a strip's vectors into stream and extras and appends both.
    fn add_strip(&mut self, first: usize, panels: usize, block: usize, raw: &mut [Bytes]) {
        let data = self.data.len();
        let extra0 = self.extra.len();
        let mut extras: Vec<Bytes> = Vec::new();
        for g0 in (0..self.groups).step_by(block) {
            let len = block.min(self.groups - g0);
            let raw = &mut raw[g0 * panels..(g0 + len) * panels];
            // this block's extras start here: no other block has its groups
            let from = extras.len();
            let mut bias = [Bytes([0; 32]); MAX_STRIP];
            for p in 0..panels {
                let mut lanes = Lanes::of((0..len).map(|g| &raw[g * panels + p]));
                let fix = if lanes.fits() { 0 } else { 2 * P };
                for lane in 0..fix {
                    let at = |g: usize| (g * panels + p, 2 * lane);
                    let mut take = |raw: &mut [Bytes], g: usize, t: usize| {
                        let (v, i) = at(g);
                        let w = std::mem::take(&mut raw[v].0[i + t]);
                        let lift = &mut self.lift[(first + p) * P + lane / 2];
                        *lift = lift.wrapping_sub(128 * i32::from(w));
                        let (group, panel) = ((g0 + g) as u32, p as u32);
                        // an extra vector of this group and panel with room for it, or a new one
                        let have = &self.extra[extra0 + from..];
                        let free = have.iter().zip(&extras[from..]).position(|(e, b)| {
                            (e.group, e.panel) == (group, panel) && pair_fits(w, b.0[i + (1 - t)])
                        });
                        let e = free.map_or(extras.len(), |e| from + e);
                        if free.is_none() {
                            self.extra.push(Extra { group, panel });
                            extras.push(Bytes([0; 32]));
                        }
                        extras[e].0[i + t] = w;
                    };
                    let mut sum = 0u32;
                    for g in 0..len {
                        let (v, i) = at(g);
                        let (w0, w1) = (raw[v].0[i], raw[v].0[i + 1]);
                        if !pair_fits(w0, w1) {
                            take(raw, g, usize::from(w1.unsigned_abs() > w0.unsigned_abs()));
                        }
                        let w = &raw[v].0;
                        sum += u32::from(w[i].unsigned_abs()) + u32::from(w[i + 1].unsigned_abs());
                    }
                    while sum > u32::from(LANE_MAX) {
                        let (mut big, mut place) = (0, (0, 0));
                        for g in 0..len {
                            let (v, i) = at(g);
                            for t in 0..2 {
                                let w = raw[v].0[i + t].unsigned_abs();
                                if w > big {
                                    (big, place) = (w, (g, t));
                                }
                            }
                        }
                        take(raw, place.0, place.1);
                        sum -= u32::from(big);
                    }
                }
                if fix > 0 {
                    lanes = Lanes::of((0..len).map(|g| &raw[g * panels + p]));
                }
                for (b, total) in bias[p].0.as_chunks_mut::<2>().0.iter_mut().zip(lanes.total) {
                    *b = total.wrapping_mul(-128).to_ne_bytes().map(|b| b as i8);
                }
            }
            self.data.extend_from_slice(raw);
            self.data.extend_from_slice(&bias[..panels]);
        }
        self.data.extend_from_slice(&extras);
        self.strips.push(Strip {
            first,
            panels,
            block,
            data,
            extra: extra0..self.extra.len(),
        });
    }

    /// Extra vectors and vectors of B, and the bytes the packed matrix takes.
    #[cfg(any(test, feature = "kernel-bench"))]
    pub(crate) fn size(&self) -> (usize, usize, usize) {
        let vectors = self.n.div_ceil(P) * self.groups;
        let bytes = std::mem::size_of_val(&self.data[..])
            + std::mem::size_of_val(&self.extra[..])
            + std::mem::size_of_val(&self.strips[..])
            + std::mem::size_of_val(&self.lift[..]);
        (self.extra.len(), vectors, bytes)
    }

    /// Calls `f(j, kk, w)` for every stored weight, the extras after the stream: a weight of B is
    /// the sum of what is stored for its place.
    fn for_each(&self, mut f: impl FnMut(usize, usize, i8)) {
        for s in &self.strips {
            let mut v = s.data;
            let mut vector = |g: usize, p: usize, v: usize| {
                for (i, &w) in self.data[v].0.iter().enumerate() {
                    f((s.first + p) * P + i / 4, 4 * g + i % 4, w);
                }
            };
            for g in 0..self.groups {
                for p in 0..s.panels {
                    vector(g, p, v);
                    v += 1;
                }
                if (g + 1) % s.block == 0 || g + 1 == self.groups {
                    v += s.panels; // the biases
                }
            }
            for e in &self.extra[s.extra.clone()] {
                vector(e.group as usize, e.panel as usize, v);
                v += 1;
            }
        }
    }

    /// Column `j`'s value at `kk`.
    #[cfg(any(test, feature = "kernel-bench"))]
    pub(crate) fn get(&self, j: usize, kk: usize) -> i8 {
        let (p, g, i) = (j / P, kk / 4, j % P * 4 + kk % 4);
        let s = self
            .strips
            .iter()
            .find(|s| (s.first..s.first + s.panels).contains(&p))
            .expect("a strip for every column");
        let p = p - s.first;
        let mut w = self.data[s.data + (g + g / s.block) * s.panels + p].0[i];
        let extra = s.data + (self.groups + self.groups.div_ceil(s.block)) * s.panels;
        for (e, v) in self.extra[s.extra.clone()].iter().zip(&self.data[extra..]) {
            if (e.group as usize, e.panel as usize) == (g, p) {
                w += v.0[i];
            }
        }
        w
    }
}

/// What the 16-bit lanes of one panel meet in a block (vectorised by the compiler).
struct Lanes {
    /// The sum of the weights, modulo 2^16.
    total: [i16; 2 * P],
    /// The sum of their magnitudes, at most 65535.
    size: [u16; 2 * P],
    /// The largest `|w0 + w1|` of a pair.
    pair: [i16; 2 * P],
}

impl Lanes {
    fn of<'a>(vectors: impl Iterator<Item = &'a Bytes>) -> Lanes {
        let mut m = Lanes {
            total: [0; 2 * P],
            size: [0; 2 * P],
            pair: [0; 2 * P],
        };
        for v in vectors {
            for (l, w) in v.0.as_chunks::<2>().0.iter().enumerate() {
                let (w0, w1) = (i16::from(w[0]), i16::from(w[1]));
                m.total[l] = m.total[l].wrapping_add(w0 + w1);
                m.size[l] = m.size[l].saturating_add((w0.abs() + w1.abs()) as u16);
                m.pair[l] = m.pair[l].max((w0 + w1).abs());
            }
        }
        m
    }

    /// Whether both conditions hold in every lane.
    fn fits(&self) -> bool {
        self.pair.iter().all(|&p| p <= 128) && self.size.iter().all(|&s| s <= LANE_MAX)
    }
}

/// The block length with the least [`cost`] for a strip.
fn best_block(raw: &[Bytes], groups: usize, panels: usize) -> usize {
    // Each pair's magnitude, and how many pairs break condition 1.
    let mut pairs = 0;
    let mut mags = vec![[0u16; 2 * P]; raw.len()];
    for (m, v) in mags.iter_mut().zip(raw) {
        let mut wide = 0u16;
        for (m, w) in m.iter_mut().zip(v.0.as_chunks::<2>().0) {
            let (w0, w1) = (i16::from(w[0]), i16::from(w[1]));
            *m = (w0.abs() + w1.abs()) as u16;
            wide += u16::from((w0 + w1).abs() > 128);
        }
        pairs += usize::from(wide);
    }
    // One extra vector for every pair or lane that breaks a condition, about.
    let extras = |block: usize| {
        let mut over = 0usize;
        for chunk in mags.chunks(block * panels) {
            for p in 0..panels {
                let mut sum = [0u16; 2 * P];
                for m in chunk[p..].iter().step_by(panels) {
                    for (s, &m) in sum.iter_mut().zip(m) {
                        *s += m;
                    }
                }
                let n: u16 = sum.iter().map(|&s| u16::from(s > LANE_MAX)).sum();
                over += usize::from(n);
            }
        }
        // (a pair of 256 breaks condition 1 and, alone in its block, the limit too)
        pairs.max(over)
    };
    BLOCKS
        .into_iter()
        .min_by_key(|&b| cost(groups, panels, b, extras(b)))
        .unwrap_or(1)
}

/// The portable twin: the packed weights multiplied one by one.
pub(crate) fn gemm_plain(
    a: &[i8],
    m: usize,
    b: &Blocks,
    sums: &[i32],
    out: &mut [i32],
    ldo: usize,
    off: i32,
) {
    for r in 0..m {
        for j in 0..b.n {
            out[r * ldo + j] = off.wrapping_mul(sums[j]);
        }
    }
    let kp = 4 * b.groups;
    b.for_each(|j, kk, w| {
        if j < b.n && w != 0 {
            for r in 0..m {
                let u = a[r / P * P * kp + (kk / 4) * P * 4 + (r % P) * 4 + kk % 4] as u8;
                let o = &mut out[r * ldo + j];
                *o = o.wrapping_add((i32::from(u) - 128) * i32::from(w));
            }
        }
    });
}

/// `R` rows by the `C` panels of a strip. `pa` is row 0's first group inside its A panel, `start`
/// the sums' starting values, `out` row 0's first column, `cols` how many columns are stored.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
#[allow(clippy::too_many_arguments)]
unsafe fn tile<V: super::x86::Simd, const R: usize, const C: usize>(
    pa: *const u8,
    b: &Blocks,
    s: &Strip,
    start: &[Sums; MAX_STRIP],
    out: *mut i32,
    ldo: usize,
    cols: usize,
) {
    debug_assert_eq!(C, s.panels);
    let mut sums = [[Sums([0; P]); C]; R];
    for row in sums.iter_mut() {
        row.copy_from_slice(&start[..C]);
    }
    let mut pb = b.data.as_ptr().add(s.data).cast::<u8>();
    let mut a = pa;
    let mut left = b.groups;
    while left > 0 {
        let len = s.block.min(left);
        left -= len;
        let z = V::zero_i();
        let mut acc = [[z; C]; R];
        // (a macro, not a closure: a closure would not inherit the CPU features)
        macro_rules! group {
            ($into:expr) => {
                let mut bv = [z; C];
                for (c, v) in bv.iter_mut().enumerate() {
                    *v = V::loadu_i(pb.add(32 * c));
                }
                for (r, row) in acc.iter_mut().enumerate() {
                    let av = V::set1_i32(a.add(4 * r).cast::<i32>().read_unaligned());
                    for (x, &v) in row.iter_mut().zip(&bv) {
                        let product = V::maddubs(av, v);
                        *x = if $into {
                            V::add_i16(*x, product)
                        } else {
                            product
                        };
                    }
                }
                pb = pb.add(32 * C);
                a = a.add(4 * P);
            };
        }
        group!(false);
        for _ in 1..len {
            group!(true);
        }
        let ones = V::set1_i16(1);
        for c in 0..C {
            let bias = V::loadu_i(pb.add(32 * c));
            for r in 0..R {
                let sum = V::madd_i16(V::add_i16(acc[r][c], bias), ones);
                let p = sums[r][c].0.as_mut_ptr().cast::<u8>();
                V::storeu_i(p, V::add_i32(V::loadu_i(p), sum));
            }
        }
        pb = pb.add(32 * C);
    }
    if !s.extra.is_empty() {
        let ones = V::set1_i16(1);
        for e in &b.extra[s.extra.clone()] {
            let w = V::loadu_i(pb);
            pb = pb.add(32);
            let a = pa.add(e.group as usize * 4 * P);
            for (r, row) in sums.iter_mut().enumerate() {
                let av = V::set1_i32(a.add(4 * r).cast::<i32>().read_unaligned());
                let sum = V::madd_i16(V::maddubs(av, w), ones);
                let p = row
                    .as_mut_ptr()
                    .cast::<u8>()
                    .add(e.panel as usize * std::mem::size_of::<Sums>());
                V::storeu_i(p, V::add_i32(V::loadu_i(p), sum));
            }
        }
    }
    for (r, row) in sums.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            let dst = out.add(r * ldo + c * P);
            if cols >= (c + 1) * P {
                V::storeu_i(dst.cast(), V::loadu_i(v.0.as_ptr().cast()));
            } else {
                std::ptr::copy_nonoverlapping(v.0.as_ptr(), dst, cols - c * P);
            }
        }
    }
}

/// The kernel, generic over `super::x86`: the hardware in [`gemm_avx2`], the lane model in the
/// tests. `out[i][j] = sum_k (a[i][k] + off) * b[j][k]` modulo 2^32, with A packed as `a + 128`
/// (the module's comment says why that is exact) and `sums` each column's sum, padded to whole
/// panels: a tile's sums start at `off * sums[j] + lift[j]`.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn gemm_x86<V: super::x86::Simd>(
    a: &[i8],
    m: usize,
    b: &Blocks,
    sums: &[i32],
    out: &mut [i32],
    ldo: usize,
    off: i32,
) {
    let kp = 4 * b.groups;
    assert!(a.len() >= super::igemm::a_len(m, kp));
    assert!(m == 0 || b.n == 0 || (ldo >= b.n && out.len() >= (m - 1) * ldo + b.n));
    for s in &b.strips {
        let j0 = s.first * P;
        let cols = (s.panels * P).min(b.n - j0);
        let mut start = [Sums([0; P]); MAX_STRIP];
        let (sums, lift) = (&sums[j0..], &b.lift[j0..]);
        for (i, x) in start[..s.panels]
            .iter_mut()
            .flat_map(|s| s.0.iter_mut())
            .enumerate()
        {
            *x = off.wrapping_mul(sums[i]).wrapping_add(lift[i]);
        }
        let mut r = 0;
        while r < m {
            let left = (m - r).min(P - r % P);
            let pa = a.as_ptr().add(r / P * P * kp + r % P * 4).cast::<u8>();
            let po = out.as_mut_ptr().add(r * ldo + j0);
            macro_rules! rows {
                ($r:literal) => {{
                    match s.panels {
                        1 => tile::<V, $r, 1>(pa, b, s, &start, po, ldo, cols),
                        2 => tile::<V, $r, 2>(pa, b, s, &start, po, ldo, cols),
                        _ => tile::<V, $r, 3>(pa, b, s, &start, po, ldo, cols),
                    }
                    r += $r;
                }};
            }
            match left {
                4.. => rows!(4),
                2.. => rows!(2),
                _ => rows!(1),
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub(crate) unsafe fn gemm_avx2(
    a: &[i8],
    m: usize,
    b: &Blocks,
    sums: &[i32],
    out: &mut [i32],
    ldo: usize,
    off: i32,
) {
    gemm_x86::<super::x86::Avx2>(a, m, b, sums, out, ldo, off)
}

#[cfg(test)]
mod tests {
    use super::super::igemm::{a_len, gemm_with_offset, pack_u8, Layout, PackedB};
    use super::*;
    use crate::ops::simd::features;

    fn rng(seed: u32) -> impl FnMut() -> u8 {
        let mut s = seed;
        move || {
            s = s.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (s >> 16) as u8
        }
    }

    /// What the packing promises, read from the packed bytes: both conditions, the biases, and
    /// that stream and extras together are B.
    fn check_packing(
        b: &Blocks,
        n: usize,
        kp: usize,
        get: impl Fn(usize, usize) -> i8,
        what: &str,
    ) {
        let pairs_fit = |v: &Bytes| v.0.chunks(2).all(|w| pair_fits(w[0], w[1]));
        let mut end = 0;
        for s in &b.strips {
            assert_eq!(s.data, end, "{what}");
            let mut v = s.data;
            for g0 in (0..b.groups).step_by(s.block) {
                let len = s.block.min(b.groups - g0);
                let (stream, bias) = b.data[v..].split_at(len * s.panels);
                assert!(stream.iter().all(pairs_fit), "{what}");
                for p in 0..s.panels {
                    for lane in 0..2 * P {
                        let ws = || {
                            (0..len)
                                .flat_map(|g| &stream[g * s.panels + p].0[2 * lane..2 * lane + 2])
                                .map(|&w| i64::from(w))
                        };
                        assert!(ws().map(i64::abs).sum::<i64>() <= 255, "{what}");
                        let b = &bias[p].0[2 * lane..2 * lane + 2];
                        let b = i16::from_ne_bytes([b[0] as u8, b[1] as u8]);
                        assert_eq!(b, (-128 * ws().sum::<i64>()) as i16, "{what}");
                    }
                }
                v += (len + 1) * s.panels;
            }
            let extras = &b.data[v..v + s.extra.len()];
            assert!(extras.iter().all(pairs_fit), "{what}");
            end = v + s.extra.len();
        }
        assert_eq!(b.data.len(), end, "{what}");
        let mut all = vec![0i32; n.div_ceil(P) * P * kp];
        b.for_each(|j, kk, w| all[j * kp + kk] += i32::from(w));
        for j in 0..n.div_ceil(P) * P {
            for kk in 0..kp {
                let w = if j < n { get(j, kk) } else { 0 };
                assert_eq!(all[j * kp + kk], i32::from(w), "{what} column {j} k {kk}");
                assert_eq!(b.get(j, kk), w, "{what} column {j} k {kk}");
            }
        }
    }

    fn shapes() -> Vec<(usize, usize, usize)> {
        let mut v = vec![(13usize, 17usize, 47usize), (16, 64, 256), (9, 3, 1024)];
        v.extend((1..=17).map(|m| (m, 1 + m * 5 % 19, 1 + m * 3 % 14)));
        v.extend((1..=58).step_by(3).map(|n| (1 + n % 11, n, 1 + n % 71)));
        v.extend([
            (8, 48, 4),
            (24, 96, 260),
            (0, 5, 4),
            (3, 0, 4),
            (5, 9, 0),
            (1, 1, 1),
        ]);
        v
    }

    /// The kernel on the lane model (every machine) and on the hardware (x86-64 with AVX2), and
    /// the portable twin, against sums taken in 64 bits straight from the operands: weights as
    /// small as a trained matrix's, random over all of int8, and at the extremes in every
    /// combination (which need an extra vector for every vector), A at 0 and 255, every block
    /// length and strip width, offsets for every zero point and up to the ends of i32, every row
    /// and column remainder, K not a multiple of 4 and K = 0, and guard values around the output.
    #[test]
    fn kernels_match_the_exact_sums() {
        println!(
            "int8 vpmaddubsw kernel on the hardware: {}",
            if features().avx2 { "run" } else { "SKIPPED" }
        );
        let mut rnd = rng(99);
        for (case, &(m, n, k)) in shapes().iter().enumerate() {
            for fill in 0..10 {
                let r: Vec<u8> = (0..n * k).map(|_| rnd()).collect();
                let bt: Vec<i8> = (0..n * k)
                    .map(|i| match fill {
                        0 => (r[i] as i8) / 5,
                        1 => (r[i] as i8) / 2,
                        2 => r[i] as i8,
                        3 => -128,
                        4 => 127,
                        5 => [-128, 127][i % 2],
                        6 => [-128, 0, 127, 127, -1, -128, -128][i % 7],
                        // rows and columns of A and B at opposite ends for whole blocks
                        7 => [127, -128][i / 5 % 2],
                        // pairs just inside condition 1 and just outside it
                        8 => {
                            const PAIRS: [[i8; 2]; 8] = [
                                [64, 64],
                                [-64, -64],
                                [127, 1],
                                [-128, 0],
                                [65, 64],
                                [-64, -65],
                                [2, 127],
                                [-1, -128],
                            ];
                            PAIRS[r[i % k / 2 + i / k] as usize % 8][i % k % 2]
                        }
                        // mostly small, a few large: the case the extras are for
                        _ => [(r[i] as i8) / 8, r[i] as i8][usize::from(i % 23 == 0)],
                    })
                    .collect();
                let x: Vec<u8> = (0..m * k)
                    .map(|i| match (fill + case) % 5 {
                        0 | 1 => rnd(),
                        2 => 255,
                        3 => 0,
                        _ => [255, 0, 0, 255, 128][i % 5],
                    })
                    .collect();
                let get = |j: usize, kk: usize| if kk < k { bt[j * k + kk] } else { 0 };
                let kp = Layout::Blocks.kp(k);
                let mut sums = vec![0i32; n.div_ceil(P) * P];
                for (j, s) in sums.iter_mut().enumerate().take(n) {
                    *s = (0..k).map(|kk| i32::from(get(j, kk))).sum();
                }
                // stale bytes wherever packing writes nothing must not matter
                let mut ap = vec![0x55i8; a_len(m, kp)];
                pack_u8(&x, k, m, k, Layout::Blocks, kp, &mut ap);
                let ldo = n + 3;
                for (o, off) in [0, 128, -127, 7, i32::MIN, i32::MAX]
                    .into_iter()
                    .enumerate()
                {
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
                    let forced = [5, BLOCKS[(case + fill + o) % BLOCKS.len()], 1000];
                    for block in [None, Some(forced[o % 3])] {
                        for strip in 1..=MAX_STRIP {
                            let shape = Shape {
                                strip,
                                block,
                                any: true,
                            };
                            let what = format!("{m}x{n}x{k} fill {fill} off {off} {shape:?}");
                            let b = Blocks::pack(shape, n, kp, get).unwrap();
                            if o < 3 {
                                check_packing(&b, n, kp, get, &what);
                            }
                            let mut plain = vec![7i32; m * ldo];
                            gemm_plain(&ap, m, &b, &sums, &mut plain, ldo, off);
                            assert_eq!(plain, want, "plain {what}");
                            let mut got = vec![7i32; m * ldo];
                            // SAFETY: the lane model touches only the buffers, sizes asserted
                            // inside.
                            unsafe {
                                gemm_x86::<crate::ops::x86::Emu>(
                                    &ap, m, &b, &sums, &mut got, ldo, off,
                                )
                            };
                            assert_eq!(got, want, "model {what}");
                            #[cfg(target_arch = "x86_64")]
                            if features().avx2 {
                                let mut hw = vec![7i32; m * ldo];
                                // SAFETY: AVX2 was detected; sizes asserted inside.
                                unsafe { gemm_avx2(&ap, m, &b, &sums, &mut hw, ldo, off) };
                                assert_eq!(hw, want, "avx2 {what}");
                            }
                        }
                    }
                }
            }
        }
    }

    /// Every zero point, and rows cut between threads at panel boundaries, through the entry
    /// points the operators use.
    #[test]
    fn every_zero_point_and_several_threads() {
        let (m, n, k) = (29usize, 37usize, 91usize);
        let mut rnd = rng(5);
        let x: Vec<u8> = (0..m * k).map(|_| rnd()).collect();
        let bt: Vec<i8> = (0..n * k).map(|_| rnd() as i8 / 4).collect();
        let pb = PackedB::with_layout(Layout::Blocks, n, k, |j, kk| bt[j * k + kk]);
        assert_eq!(pb.layout, Layout::Blocks);
        for zero in 0..=255i32 {
            let want: Vec<i32> = (0..m * n)
                .map(|i| {
                    let (r, j) = (i / n, i % n);
                    (0..k)
                        .map(|kk| (i32::from(x[r * k + kk]) - zero) * i32::from(bt[j * k + kk]))
                        .sum()
                })
                .collect();
            let mut got = vec![0i32; m * n];
            std::thread::scope(|s| {
                for (x, out) in x.chunks(P * k).zip(got.chunks_mut(P * n)) {
                    let pb = &pb;
                    s.spawn(move || {
                        let r = out.len() / n;
                        let mut ap = vec![0i8; a_len(r, pb.kp)];
                        pack_u8(x, k, r, k, pb.layout, pb.kp, &mut ap);
                        assert!(gemm_with_offset(&ap, r, pb, out, n, 128 - zero));
                    });
                }
            });
            assert_eq!(got, want, "zero point {zero}");
        }
    }

    /// A matrix that needs an extra vector for every vector is packed for `vpmaddwd` instead; one
    /// with trained weights' sizes is not, and takes about the memory of its values.
    #[test]
    fn a_hostile_matrix_falls_back() {
        for w in [-128i8, 127] {
            assert!(Blocks::pack(Shape::default(), 24, 64, |_, _| w).is_none());
            let pb = PackedB::with_layout(Layout::Blocks, 24, 63, |_, _| w);
            assert_eq!(pb.layout, Layout::Dot4);
        }
        let mut rnd = rng(1);
        let mut w = || (0..4).map(|_| i32::from(rnd() as i8)).sum::<i32>() / 10;
        let bt: Vec<i8> = (0..256 * 256).map(|_| w() as i8).collect();
        let b = Blocks::pack(Shape::default(), 256, 256, |j, kk| bt[j * 256 + kk]).unwrap();
        let (_, vectors, bytes) = b.size();
        assert_eq!(vectors * 32, 256 * 256);
        assert!(bytes < 256 * 256 * 3 / 2, "{bytes}");
    }
}
