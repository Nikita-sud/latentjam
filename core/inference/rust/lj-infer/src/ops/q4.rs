// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `latentjam:Q4Conv1x1`: a 1x1 convolution (a GEMM over the channel axis) with 4-bit weights in
//! KleidiAI's packed layout, uint8 activations and outputs.
//!
//! This follows the portable path of the app's own C++ operator (`core/ort-ops/.../ljq4.cc`),
//! whose float steps repeat KleidiAI's, so the result is the same on every path it has:
//!
//! * per channel (`block = 0`): `total = sum (x - 128) q + (128 - x_zp) sum q` (exact);
//!   `value = float(16 total) * (scale_x16 * 0.0625 * x_scale) + bias` (two roundings);
//! * per block of 32 (`block = 32`): `sum = fma(float(acc_g), scale_g, sum)` over the blocks, then
//!   `value = fma(zp_sum, 128 - x_zp, sum) * x_scale + bias`;
//! * then `y = clamp(round_half_even(value * (1 / y_scale)) + y_zp, 0, 255)`.

use std::sync::{Arc, Mutex};

use super::igemm::{self, PackedB};
use super::simd::fma;
use super::Ctx;
use crate::error::{rt, Error, Result};
use crate::tensor::{Data, Tensor};

const NR: usize = 8;
const GROUP: usize = 32;
const CHUNK: usize = 64;

fn round_up(a: usize, b: usize) -> usize {
    a.div_ceil(b) * b
}

/// Packed weight bytes for `n` outputs over `k` inputs.
pub fn weight_bytes(n: usize, k: usize, block: usize) -> usize {
    if block == 0 {
        round_up(n, NR) * (round_up(k, GROUP) / 2 + 12)
    } else {
        round_up(n, NR) / NR * (round_up(k, GROUP) / GROUP * NR * 18 + NR * 8)
    }
}

/// bf16 bits to float.
pub fn bf16_to_f32(b: u16) -> f32 {
    f32::from_bits(u32::from(b) << 16)
}

/// Float to bf16, round to nearest, ties to even.
pub fn f32_to_bf16(v: f32) -> u16 {
    let bits = v.to_bits();
    ((bits.wrapping_add(0x7FFF).wrapping_add((bits >> 16) & 1)) >> 16) as u16
}

/// Weights decoded for one K.
#[derive(Debug)]
struct Unpacked {
    k: usize,
    /// Padded row length of `values` (16 for the dot kernels).
    kp: usize,
    values: Vec<i8>,
    /// block 0: per-channel sum of values; unused for blocks.
    sums: Vec<i32>,
    /// block 0: per channel (x16, as the C++ keeps it); blocks: per channel and group.
    scales: Vec<f32>,
    bias: Vec<f32>,
    /// blocks: the stored zero-point sums.
    block_sums: Vec<f32>,
    /// block 0: the values packed for the int8 GEMM (then `values` is empty).
    packed: Option<PackedB>,
}

/// The node's weights. Little-endian I8MM expands B32 panels during model loading.
/// Remaining paths keep the original blob for decoding on first use.
#[derive(Debug)]
pub(crate) struct Prepared {
    n: usize,
    block: usize,
    blob: Vec<u8>,
    cache: Mutex<Option<Arc<Unpacked>>>,
    /// The weights suit `super::neon32::b32`.
    #[cfg(target_arch = "arm")]
    neon32: bool,
    source_bytes: usize,
}

impl Prepared {
    pub(crate) fn new(w: &Tensor, n: usize, block: usize) -> Result<Prepared> {
        let Data::U8(b) = &w.data else {
            return Err(Error::Invalid("Q4Conv1x1 weights must be uint8".into()));
        };
        #[cfg(not(all(target_arch = "aarch64", target_endian = "little")))]
        let expanded = false;
        #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
        let expanded = block == 32 && n > 0 && n % NR == 0 && super::simd::features().i8mm;
        let blob = if expanded {
            expand_b32(b, n)?
        } else {
            b.clone()
        };
        Ok(Prepared {
            n,
            block,
            #[cfg(target_arch = "arm")]
            neon32: block == GROUP && super::neon32::b32_scales_ok(b, n),
            blob,
            source_bytes: b.len(),
            cache: Mutex::new(None),
        })
    }

    fn unpacked(&self, k: usize) -> Result<Arc<Unpacked>> {
        if self.source_bytes != self.blob.len() {
            return rt("Q4Conv1x1: expected native I8MM B32 dispatch");
        }
        let mut c = self
            .cache
            .lock()
            .map_err(|_| Error::Runtime("Q4Conv1x1 weight cache poisoned".into()))?;
        if let Some(u) = c.as_ref() {
            if u.k == k {
                return Ok(u.clone());
            }
        }
        let u = Arc::new(if self.block == 0 {
            unpack_channels(&self.blob, self.n, k)
        } else {
            unpack_blocks(&self.blob, self.n, k)
        });
        *c = Some(u.clone());
        Ok(u)
    }
}

fn f32_at(b: &[u8], i: usize) -> f32 {
    f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

fn unpack_channels(w: &[u8], n: usize, k: usize) -> Unpacked {
    let internal = round_up(k, GROUP);
    let bytes = NR * internal / 2;
    let stride = bytes + NR * 12;
    let kp = round_up(k, 16);
    let mut values = vec![0i8; n * kp];
    let mut scales = vec![0f32; n];
    let mut bias = vec![0f32; n];
    for first in (0..n).step_by(NR) {
        let src = &w[first / NR * stride..];
        for (i, &packed) in src.iter().enumerate().take(bytes) {
            let blk = i / 8;
            let sup = blk / NR;
            let lane = blk % NR;
            let base = i % 8 + sup * 8;
            let k0 = base + base / 16 * 16;
            let k1 = k0 + 16;
            let o = first + lane;
            if o >= n {
                continue;
            }
            let byte = packed ^ 0x88;
            if k0 < k {
                values[o * kp + k0] = (byte & 0x0F) as i8 - 8;
            }
            if k1 < k {
                values[o * kp + k1] = (byte >> 4) as i8 - 8;
            }
        }
        for lane in 0..NR {
            if first + lane >= n {
                break;
            }
            scales[first + lane] = f32_at(src, bytes + NR * 4 + lane * 4) * 16.0;
            bias[first + lane] = f32_at(src, bytes + NR * 8 + lane * 4);
        }
    }
    let sums = (0..n)
        .map(|o| {
            values[o * kp..o * kp + k]
                .iter()
                .map(|&v| i32::from(v))
                .sum()
        })
        .collect();
    let packed = PackedB::new(n, k, |j, kk| values[j * kp + kk]);
    Unpacked {
        k,
        kp,
        values: Vec::new(),
        sums,
        scales,
        bias,
        block_sums: Vec::new(),
        packed: Some(packed),
    }
}

fn unpack_blocks(w: &[u8], n: usize, k: usize) -> Unpacked {
    let groups = round_up(k, GROUP) / GROUP;
    let kp = groups * GROUP;
    let mut values = vec![0i8; n * kp];
    let mut scales = vec![0f32; n * groups];
    let mut bias = vec![0f32; n];
    let mut sums = vec![0f32; n];
    let mut s = 0usize;
    for first in (0..n).step_by(NR) {
        for g in 0..groups {
            for seg in 0..2 {
                for lane in 0..NR {
                    for j in 0..4 {
                        let word = u16::from_le_bytes([w[s], w[s + 1]]) ^ 0x8888;
                        s += 2;
                        let o = first + lane;
                        if o >= n {
                            continue;
                        }
                        let k0 = g * GROUP + seg * 8 + 2 * j;
                        let ks = [k0, k0 + 16, k0 + 1, k0 + 17];
                        for (v, &kk) in ks.iter().enumerate() {
                            if kk < k {
                                values[o * kp + kk] = ((word >> (4 * v)) & 0x0F) as i8 - 8;
                            }
                        }
                    }
                }
            }
            for lane in 0..NR {
                if first + lane < n {
                    scales[(first + lane) * groups + g] =
                        bf16_to_f32(u16::from_le_bytes([w[s], w[s + 1]]));
                }
                s += 2;
            }
        }
        for lane in 0..NR {
            if first + lane < n {
                sums[first + lane] = f32_at(w, s);
            }
            s += 4;
        }
        for lane in 0..NR {
            if first + lane < n {
                bias[first + lane] = f32_at(w, s);
            }
            s += 4;
        }
    }
    Unpacked {
        k,
        kp,
        values,
        sums: Vec::new(),
        scales,
        bias,
        block_sums: sums,
        packed: None,
    }
}

/// Packs weights into the model's layout (the inverse of the unpacking above). Used by tests and
/// tools; `scale` is per channel for block 0 and per channel and group (rounded to bf16) for 32.
pub fn pack_weights(
    n: usize,
    k: usize,
    block: usize,
    q: &[i8],
    scale: &[f32],
    bias: &[f32],
) -> Vec<u8> {
    let mut out = vec![0u8; weight_bytes(n, k, block)];
    let val = |o: usize, c: usize| -> u8 {
        if o < n && c < k {
            (q[o * k + c] + 8) as u8
        } else {
            8
        }
    };
    if block == 0 {
        let internal = round_up(k, GROUP);
        let bytes = NR * internal / 2;
        let stride = bytes + NR * 12;
        for first in (0..n).step_by(NR) {
            let dst = &mut out[first / NR * stride..(first / NR + 1) * stride];
            for (i, d) in dst.iter_mut().enumerate().take(bytes) {
                let blk = i / 8;
                let sup = blk / NR;
                let lane = blk % NR;
                let base = i % 8 + sup * 8;
                let k0 = base + base / 16 * 16;
                let o = first + lane;
                *d = (val(o, k0) | (val(o, k0 + 16) << 4)) ^ 0x88;
            }
            for lane in 0..NR {
                let o = first + lane;
                let (sum, sc, bi) = if o < n {
                    let s: i32 = (0..k).map(|c| i32::from(q[o * k + c])).sum();
                    (s * 16, scale[o] / 16.0, bias[o])
                } else {
                    (0, 0.0, 0.0)
                };
                dst[bytes + lane * 4..bytes + lane * 4 + 4].copy_from_slice(&sum.to_le_bytes());
                dst[bytes + NR * 4 + lane * 4..bytes + NR * 4 + lane * 4 + 4]
                    .copy_from_slice(&sc.to_le_bytes());
                dst[bytes + NR * 8 + lane * 4..bytes + NR * 8 + lane * 4 + 4]
                    .copy_from_slice(&bi.to_le_bytes());
            }
        }
    } else {
        let groups = round_up(k, GROUP) / GROUP;
        let mut s = 0usize;
        for first in (0..n).step_by(NR) {
            for g in 0..groups {
                for seg in 0..2 {
                    for lane in 0..NR {
                        for j in 0..4 {
                            let o = first + lane;
                            let k0 = g * GROUP + seg * 8 + 2 * j;
                            let ks = [k0, k0 + 16, k0 + 1, k0 + 17];
                            let mut word = 0u16;
                            for (v, &kk) in ks.iter().enumerate() {
                                word |= u16::from(val(o, kk)) << (4 * v);
                            }
                            out[s..s + 2].copy_from_slice(&(word ^ 0x8888).to_le_bytes());
                            s += 2;
                        }
                    }
                }
                for lane in 0..NR {
                    let o = first + lane;
                    let b = if o < n {
                        f32_to_bf16(scale[o * groups + g])
                    } else {
                        0
                    };
                    out[s..s + 2].copy_from_slice(&b.to_le_bytes());
                    s += 2;
                }
            }
            for lane in 0..NR {
                let o = first + lane;
                let mut zs = 0.0f32;
                if o < n {
                    for g in 0..groups {
                        let sum: i32 = (g * GROUP..k.min((g + 1) * GROUP))
                            .map(|c| i32::from(q[o * k + c]))
                            .sum();
                        zs += bf16_to_f32(f32_to_bf16(scale[o * groups + g])) * sum as f32;
                    }
                }
                out[s..s + 4].copy_from_slice(&zs.to_le_bytes());
                s += 4;
            }
            for lane in 0..NR {
                let o = first + lane;
                let b = if o < n { bias[o] } else { 0.0 };
                out[s..s + 4].copy_from_slice(&b.to_le_bytes());
                s += 4;
            }
        }
    }
    out
}

#[inline(always)]
fn requant(v: f32, inverse: f32, yz: i32) -> u8 {
    let r = (v * inverse).round_ties_even();
    let r = if r >= 2_147_483_647.0 {
        i32::MAX
    } else if r <= -2_147_483_648.0 {
        i32::MIN
    } else {
        r as i32
    };
    r.saturating_add(yz).clamp(0, 255) as u8
}

struct Params {
    xs: f32,
    xz: i32,
    inverse: f32,
    yz: i32,
}

/// Rows `[0, m)` of one per-channel product.
fn channels(u: &Unpacked, x: &[u8], m: usize, n: usize, p: &Params, y: &mut [u8]) {
    let k = u.k;
    let pb = u.packed.as_ref().expect("per-channel weights are packed");
    let kp = pb.kp;
    let lay = pb.layout;
    let offset = 128 - p.xz;
    let mut rows = vec![0i8; igemm::a_len(CHUNK, kp)];
    let mut acc = vec![0i32; CHUNK * n];
    let mul: Vec<f32> = u.scales.iter().map(|&s| s * 0.0625 * p.xs).collect();
    let add: Vec<i32> = u.sums.iter().map(|&s| offset.wrapping_mul(s)).collect();
    let rq = super::requant::Requant {
        add: &add,
        mul: 16,
        scale: &mul,
        bias: &u.bias,
        inverse: p.inverse,
        zp: p.yz,
    };
    for m0 in (0..m).step_by(CHUNK) {
        let cnt = CHUNK.min(m - m0);
        igemm::pack_u8(&x[m0 * k..], k, cnt, k, lay, kp, &mut rows);
        igemm::gemm(&rows, cnt, pb, &mut acc, n);
        for r in 0..cnt {
            super::requant::row(
                &acc[r * n..(r + 1) * n],
                &rq,
                &mut y[(m0 + r) * n..(m0 + r + 1) * n],
            );
        }
    }
}

/// `out[g] = sum over c in group g of row[c] * w[c]` (exact: at most 32 products of two int8
/// values, below 2^20 in size). The portable twin; `row` and `w` hold `GROUP * out.len()` values
/// (zero past K).
fn group_sums_plain(row: &[i16], w: &[i8], out: &mut [i32]) {
    for (g, o) in out.iter_mut().enumerate() {
        let mut acc = 0i32;
        for c in g * GROUP..(g + 1) * GROUP {
            acc += i32::from(row[c]) * i32::from(w[c]);
        }
        *o = acc;
    }
}

/// x86 twin of [`group_sums_plain`], eight groups at a time. Per group `j`, two `madd_i16` of
/// the 16-bit row values (in [-128, 127]) with the sign-extended weights (`cvt_i8_i16`) give eight
/// 32-bit partial sums of 4 products each (exact, no saturation in `vpmaddwd`). The eight groups'
/// partials are summed with `hadd_i32` in three levels: after `hadd(p0, p1)`, `hadd(p2, p3)`, ...
/// and `hadd(h01, h23)`, `hadd(h45, h67)` each 128-bit half holds four groups' sums over that
/// half's lanes; `permute2x128` `0x20` and `0x31` line up the two halves of the same groups and
/// one `add_i32` finishes the sums in group order. Integer sums are exact in any order.
#[cfg(any(target_arch = "x86_64", test))]
#[inline(always)]
unsafe fn group_sums_x86<V: super::x86::Simd>(row: &[i16], w: &[i8], out: &mut [i32]) {
    let groups = out.len();
    assert!(row.len() >= groups * GROUP && w.len() >= groups * GROUP);
    let (rp, wp) = (row.as_ptr().cast::<u8>(), w.as_ptr().cast::<u8>());
    let mut g0 = 0;
    while g0 < groups {
        let mut p = [V::zero_i(); 8];
        for (j, pj) in p.iter_mut().enumerate() {
            if g0 + j < groups {
                let o = (g0 + j) * GROUP;
                let x0 = V::loadu_i(rp.add(2 * o));
                let x1 = V::loadu_i(rp.add(2 * o + 32));
                let w0 = V::cvt_i8_i16(V::loadu_h(wp.add(o)));
                let w1 = V::cvt_i8_i16(V::loadu_h(wp.add(o + 16)));
                *pj = V::add_i32(V::madd_i16(x0, w0), V::madd_i16(x1, w1));
            }
        }
        let q0 = V::hadd_i32(V::hadd_i32(p[0], p[1]), V::hadd_i32(p[2], p[3]));
        let q1 = V::hadd_i32(V::hadd_i32(p[4], p[5]), V::hadd_i32(p[6], p[7]));
        let r = V::add_i32(
            V::permute2x128::<0x20>(q0, q1),
            V::permute2x128::<0x31>(q0, q1),
        );
        let mut t = [0i32; 8];
        V::storeu_i(t.as_mut_ptr().cast(), r);
        let e = groups.min(g0 + 8);
        out[g0..e].copy_from_slice(&t[..e - g0]);
        g0 += 8;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn group_sums_avx2(row: &[i16], w: &[i8], out: &mut [i32]) {
    group_sums_x86::<super::x86::Avx2>(row, w, out)
}

fn group_sums(row: &[i16], w: &[i8], out: &mut [i32]) {
    #[cfg(target_arch = "x86_64")]
    if super::simd::features().avx2 {
        // SAFETY: AVX2 was detected at run time; the lengths are asserted inside.
        unsafe { group_sums_avx2(row, w, out) };
        return;
    }
    group_sums_plain(row, w, out)
}

super::simd::fma_compiled! {
    /// [`blocks_body`], with fused instructions where the CPU has them.
    fn blocks / blocks_fma = blocks_body(
        u: &Unpacked,
        x: &[u8],
        m: usize,
        n: usize,
        p: &Params,
        y: &mut [u8],
    )
}

#[inline(always)]
fn blocks_body(u: &Unpacked, x: &[u8], m: usize, n: usize, p: &Params, y: &mut [u8]) {
    let (k, kp) = (u.k, u.kp);
    let groups = kp / GROUP;
    let offset = (128 - p.xz) as f32;
    // `x - 128` per channel, zero past K (the weights there are zero too)
    let mut row = vec![0i16; kp];
    let mut acc = vec![0i32; groups];
    for r in 0..m {
        for (d, &v) in row.iter_mut().zip(&x[r * k..(r + 1) * k]) {
            *d = i16::from(v) - 128;
        }
        for o in 0..n {
            group_sums(&row, &u.values[o * kp..(o + 1) * kp], &mut acc);
            let mut sum = 0.0f32;
            for (g, &a) in acc.iter().enumerate() {
                sum = fma(a as f32, u.scales[o * groups + g], sum);
            }
            let scaled = fma(u.block_sums[o], offset, sum) * p.xs;
            y[r * n + o] = requant(scaled + u.bias[o], p.inverse, p.yz);
        }
    }
}

/// Convert once from KleidiAI B32 to the 4x8 I8MM kernel's layout. Each
/// 144-byte group becomes 256 signed bytes and four adjacent f32x4 scales.
/// A scale pair (a,b) is duplicated to match [r0c0, r0c1, r1c0, r1c1].
/// The last 64 bytes of zero-point corrections and biases remain unchanged.
/// Padding belongs to the serialized group, independent of the runtime K.
fn expand_b32(w: &[u8], n: usize) -> Result<Vec<u8>> {
    let panels = n / NR;
    let stride = w.len() / panels;
    if w.len() % panels != 0 || stride <= 64 || (stride - 64) % 144 != 0 {
        return Err(Error::Invalid(
            "Q4Conv1x1: invalid packed B32 length".into(),
        ));
    }
    let groups = (stride - 64) / 144;
    let mut out = vec![0u8; panels * (groups * 320 + 64)];
    for (src, dst) in w
        .chunks_exact(stride)
        .zip(out.chunks_exact_mut(groups * 320 + 64))
    {
        for (g, b) in src[..groups * 144]
            .chunks_exact(144)
            .zip(dst[..groups * 320].chunks_exact_mut(320))
        {
            for (part, expanded) in g[..128]
                .chunks_exact(64)
                .zip(b[..256].chunks_exact_mut(128))
            {
                for i in 0..64 {
                    expanded[i] = ((part[i] << 4) as i8 >> 4) as u8;
                    expanded[i + 64] = (part[i] as i8 >> 4) as u8;
                }
            }
            for (pair, scale) in g[128..].chunks_exact(4).zip(b[256..].chunks_exact_mut(16)) {
                scale[2..4].copy_from_slice(&pair[..2]);
                scale[6..8].copy_from_slice(&pair[2..]);
                scale.copy_within(..8, 8);
            }
        }
        dst[groups * 320..].copy_from_slice(&src[groups * 144..]);
    }
    Ok(out)
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
#[target_feature(enable = "neon,i8mm")]
unsafe fn b32_i8mm(w: &[u8], x: &[u8], k: usize, n: usize, p: &Params, y: &mut [u8]) {
    // Each full tile reuses a packed 8-column panel over three pairs
    // of positions. Use only complete tiles to avoid padded work and stores.
    if (y.len() / n) % 6 == 0 {
        b32_neon::<true, false, 6>(w, x, k, n, p, y)
    } else {
        b32_neon::<true, false, 4>(w, x, k, n, p, y)
    }
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
#[target_feature(enable = "neon,dotprod")]
unsafe fn b32_sdot(w: &[u8], x: &[u8], k: usize, n: usize, p: &Params, y: &mut [u8]) {
    b32_neon::<false, true, 4>(w, x, k, n, p, y)
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
#[target_feature(enable = "neon")]
unsafe fn b32_plain_neon(w: &[u8], x: &[u8], k: usize, n: usize, p: &Params, y: &mut [u8]) {
    b32_neon::<false, false, 4>(w, x, k, n, p, y)
}

/// B32 uses 6x8 or 4x8 I8MM and 4x8 SDOT or plain NEON. Interleave MR rows once
/// per tile. Each group of 32 has its own bfloat16 scale: keep its exact
/// integer dot product separate until the ordered f32 mul_add.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
#[inline(always)]
unsafe fn b32_neon<const MM: bool, const DOT: bool, const MR: usize>(
    w: &[u8],
    x: &[u8],
    k: usize,
    n: usize,
    p: &Params,
    y: &mut [u8],
) {
    use std::arch::aarch64::*;
    let m = y.len() / n;
    assert!(MR == 4 || (MM && MR == 6 && m % 6 == 0));
    let groups = k.div_ceil(GROUP);
    let kp = groups * GROUP;
    let stride = groups * (if MM { 320 } else { 144 }) + 64;
    assert!(n % 8 == 0 && y.len() == m * n && x.len() == m * k && w.len() == (n / 8) * stride);
    let mut rows = vec![128u8; MR * kp];
    let mut panel = vec![vdupq_n_s8(0); groups * (2 * MR)];
    let sign = vdupq_n_u8(128);
    for r in (0..m).step_by(MR) {
        let nr = if MR == 6 { 6 } else { 4.min(m - r) };
        // Pad the last input group with activation zero (x - 128).
        for t in 0..nr {
            rows[t * kp..t * kp + k].copy_from_slice(&x[(r + t) * k..(r + t + 1) * k]);
        }
        // SAFETY: MR is 4 or 6. Each group contains 2*MR vectors.
        for g in 0..groups {
            for rp in 0..MR / 2 {
                let a = rows.as_ptr().add(2 * rp * kp + 32 * g);
                let b = a.add(kp);
                for j in 0..2 {
                    let aa = vreinterpretq_s64_u8(veorq_u8(vld1q_u8(a.add(16 * j)), sign));
                    let bb = vreinterpretq_s64_u8(veorq_u8(vld1q_u8(b.add(16 * j)), sign));
                    if MM {
                        panel[g * (2 * MR) + MR * j + rp] =
                            vreinterpretq_s8_s64(vzip1q_s64(aa, bb));
                        panel[g * (2 * MR) + MR * j + MR / 2 + rp] =
                            vreinterpretq_s8_s64(vzip2q_s64(aa, bb));
                    } else {
                        panel[g * 8 + 2 * rp + 4 * j] = vreinterpretq_s8_s64(aa);
                        panel[g * 8 + 2 * rp + 4 * j + 1] = vreinterpretq_s8_s64(bb);
                    }
                }
            }
        }
        for c in (0..n).step_by(8) {
            // SAFETY: n/8 complete panels. Each group has either 320 expanded
            // bytes or 144 packed bytes. Each panel ends with another 64 bytes.
            let mut wp = w.as_ptr().add(c / 8 * stride);
            let mut sums = [[vdupq_n_f32(0.); 2]; MR];
            for block in panel.chunks_exact(2 * MR) {
                if MM {
                    let mut dots = [[vdupq_n_s32(0); 4]; 3];
                    for seg in 0..2 {
                        for high in 0..2 {
                            for pair in 0..4 {
                                let b = vreinterpretq_s8_u8(vld1q_u8(
                                    wp.add(128 * seg + 64 * high + 16 * pair),
                                ));
                                for rp in 0..MR / 2 {
                                    dots[rp][pair] = igemm::smmla(
                                        dots[rp][pair],
                                        block[MR * high + (MR / 2) * seg + rp],
                                        b,
                                    );
                                }
                            }
                        }
                    }
                    // Keep the native 2x2 order for all groups. Each lane still
                    // uses exactly one f32 FMA per group in ascending group order.
                    for cp in 0..2 {
                        let s0 = vreinterpretq_f32_u8(vld1q_u8(wp.add(256 + 32 * cp)));
                        let s1 = vreinterpretq_f32_u8(vld1q_u8(wp.add(272 + 32 * cp)));
                        for rp in 0..MR / 2 {
                            let a = vcvtq_f32_s32(dots[rp][cp * 2]);
                            let b = vcvtq_f32_s32(dots[rp][cp * 2 + 1]);
                            sums[rp * 2][cp] = vfmaq_f32(sums[rp * 2][cp], a, s0);
                            sums[rp * 2 + 1][cp] = vfmaq_f32(sums[rp * 2 + 1][cp], b, s1);
                        }
                    }
                } else {
                    let bf = vreinterpretq_u16_u8(vld1q_u8(wp.add(128)));
                    let scales = [
                        vreinterpretq_f32_u32(vshll_n_u16::<16>(vget_low_u16(bf))),
                        vreinterpretq_f32_u32(vshll_n_u16::<16>(vget_high_u16(bf))),
                    ];
                    // Reorder pairs of eight-byte channel rows into four channels of
                    // four coefficients for SDOT. k + 16 shares the high nibble.
                    let mut dots = [[vdupq_n_s32(0); 2]; 4];
                    for half in 0..2 {
                        for seg in 0..2 {
                            let pair = wp.add(64 * seg + 32 * half);
                            let l = vreinterpretq_s32_u8(vld1q_u8(pair));
                            let h = vreinterpretq_s32_u8(vld1q_u8(pair.add(16)));
                            let first = vreinterpretq_s8_s32(vuzp1q_s32(l, h));
                            let second = vreinterpretq_s8_s32(vuzp2q_s32(l, h));
                            macro_rules! update {
                                ($lane:literal,$bytes:ident) => {{
                                    let lo = vshrq_n_s8::<4>(vshlq_n_s8::<4>($bytes));
                                    let hi = vshrq_n_s8::<4>($bytes);
                                    for row in 0..4 {
                                        if DOT {
                                            let dot = vdotq_laneq_s32::<$lane>(dots[row][half], lo, block[row]);
                                            dots[row][half] = vdotq_laneq_s32::<$lane>(dot, hi, block[4 + row]);
                                        } else {
                                            // Emulate two dot products on pre-SDOT hardware. Each signed
                                            // nibble times one centered byte fits in i16, even when paired.
                                            let a = vreinterpretq_s8_s32(vdupq_laneq_s32::<$lane>(vreinterpretq_s32_s8(block[row])));
                                            let b = vreinterpretq_s8_s32(vdupq_laneq_s32::<$lane>(vreinterpretq_s32_s8(block[4+row])));
                                            let l = vmlal_s8(vmull_s8(vget_low_s8(lo), vget_low_s8(a)), vget_low_s8(hi), vget_low_s8(b));
                                            let h = vmlal_high_s8(vmull_high_s8(lo, a), hi, b);
                                            let dot = vpaddq_s32(vpaddlq_s16(l),vpaddlq_s16(h));
                                            dots[row][half] = vaddq_s32(dots[row][half],dot);
                                        }
                                    }
                                }};
                            }
                            if seg == 0 {
                                update!(0, first);
                                update!(1, second);
                            } else {
                                update!(2, first);
                                update!(3, second);
                            }
                        }
                        for row in 0..4 {
                            sums[row][half] = vfmaq_f32(
                                sums[row][half],
                                vcvtq_f32_s32(dots[row][half]),
                                scales[half],
                            );
                        }
                    }
                }
                wp = wp.add(if MM { 320 } else { 144 });
            }
            if MM {
                for rp in 0..MR / 2 {
                    for cp in 0..2 {
                        let a = vreinterpretq_s64_f32(sums[rp * 2][cp]);
                        let b = vreinterpretq_s64_f32(sums[rp * 2 + 1][cp]);
                        sums[rp * 2][cp] = vreinterpretq_f32_s64(vzip1q_s64(a, b));
                        sums[rp * 2 + 1][cp] = vreinterpretq_f32_s64(vzip2q_s64(a, b));
                    }
                }
            }
            for t in 0..nr {
                let mut q = [vdupq_n_s32(0); 2];
                for half in 0..2 {
                    let z = vreinterpretq_f32_u8(vld1q_u8(wp.add(16 * half)));
                    let b = vreinterpretq_f32_u8(vld1q_u8(wp.add(32 + 16 * half)));
                    let scale = vfmaq_n_f32(sums[t][half], z, (128 - p.xz) as f32);
                    let v = vaddq_f32(vmulq_n_f32(scale, p.xs), b);
                    q[half] =
                        vqaddq_s32(vcvtnq_s32_f32(vmulq_n_f32(v, p.inverse)), vdupq_n_s32(p.yz));
                }
                let y8 = vqmovn_u16(vcombine_u16(vqmovun_s32(q[0]), vqmovun_s32(q[1])));
                // SAFETY: nr covers only existing rows; n is a multiple of 8.
                vst1_u8(y.as_mut_ptr().add((r + t) * n + c), y8);
            }
        }
    }
}

fn single<'a>(t: &'a Tensor, what: &str) -> Result<&'a Data> {
    if t.len() != 1 {
        return Err(Error::Runtime(format!(
            "Q4Conv1x1: a quantization parameter must hold exactly one element ({what})"
        )));
    }
    Ok(&t.data)
}

pub(crate) fn run(
    p: &Prepared,
    x: &Tensor,
    xs: &Tensor,
    xz: &Tensor,
    ys: &Tensor,
    yz: &Tensor,
    ctx: &mut Ctx,
) -> Result<Tensor> {
    let Data::U8(xv) = &x.data else {
        return rt("Q4Conv1x1: X must be uint8");
    };
    let k = match x.shape.last() {
        Some(&k) if k > 0 => k,
        _ => return rt("Q4Conv1x1: X needs a channel axis"),
    };
    if p.source_bytes != weight_bytes(p.n, k, p.block) {
        return rt("Q4Conv1x1: W does not match n, block and the channels of X");
    }
    let xs = match single(xs, "x_scale")? {
        Data::F32(v) => v[0],
        _ => return rt("Q4Conv1x1: x_scale must be float"),
    };
    let ys = match single(ys, "y_scale")? {
        Data::F32(v) => v[0],
        _ => return rt("Q4Conv1x1: y_scale must be float"),
    };
    let xz = match single(xz, "x_zero_point")? {
        Data::U8(v) => i32::from(v[0]),
        _ => return rt("Q4Conv1x1: x_zero_point must be uint8"),
    };
    let yz = match single(yz, "y_zero_point")? {
        Data::U8(v) => i32::from(v[0]),
        _ => return rt("Q4Conv1x1: y_zero_point must be uint8"),
    };
    // a NaN scale fails too
    if ys.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) || !xs.is_finite() {
        return rt("Q4Conv1x1: bad quantization scales");
    }
    let m = xv.len() / k;
    let n = p.n;
    let mut shape = x.shape.clone();
    if let Some(last) = shape.last_mut() {
        *last = n;
    }
    let mut y = ctx.pool.u8_dirty(m * n);
    if m == 0 {
        return Ok(Tensor {
            shape,
            data: Data::U8(y),
        });
    }
    let par = Params {
        xs,
        xz,
        inverse: 1.0f32 / ys,
        yz,
    };
    let t = super::threads_for(
        ctx.threads,
        m.div_ceil(CHUNK),
        m * n * k,
        super::INT_WORK_PER_THREAD,
    );
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    if p.block == 32 && n > 0 && n % 8 == 0 {
        let cpu = super::simd::features();
        if cpu.neon {
            let kernel = if cpu.i8mm {
                b32_next
            } else if cpu.dotprod {
                b32_sdot
            } else {
                b32_plain_neon
            };
            let run_part = |start: usize, dst: &mut [u8]| {
                let src = &xv[start * k..(start + dst.len() / n) * k];
                // SAFETY: selected only with matching CPU support. Every chunk
                // covers whole rows and has complete eight-channel panels.
                unsafe { kernel(&p.blob, src, k, n, &par, dst) }
            };
            if t <= 1 {
                run_part(0, &mut y)
            } else {
                let rows = m.div_ceil(CHUNK).div_ceil(t) * CHUNK;
                ctx.workers
                    .for_chunks(t, &mut y, rows * n, &|ci, chunk| run_part(ci * rows, chunk));
            }
            return Ok(Tensor {
                shape,
                data: Data::U8(y),
            });
        }
    }
    #[cfg(target_arch = "arm")]
    if p.neon32 && super::simd::features().neon {
        let v = super::neon32::B32 {
            xs: par.xs,
            xz: par.xz,
            inverse: par.inverse,
            yz: par.yz,
        };
        if v.ok() {
            let fused = super::simd::features().vfpv4;
            let run_part = |start: usize, dst: &mut [u8]| {
                let src = &xv[start * k..(start + dst.len() / n) * k];
                // SAFETY: NEON (and VFPv4 for `fused`) was detected at run time; every range is
                // asserted inside.
                unsafe { super::neon32::b32(fused, &p.blob, src, k, n, &v, dst) }
            };
            if t <= 1 {
                run_part(0, &mut y)
            } else {
                let rows = m.div_ceil(CHUNK).div_ceil(t) * CHUNK;
                ctx.workers
                    .for_chunks(t, &mut y, rows * n, &|ci, chunk| run_part(ci * rows, chunk));
            }
            return Ok(Tensor {
                shape,
                data: Data::U8(y),
            });
        }
    }
    let u = p.unpacked(k)?;
    let f = if p.block == 0 { channels } else { blocks };
    if t <= 1 {
        f(&u, xv, m, n, &par, &mut y);
    } else {
        // one part per thread: the rows of a part share the unpacked weights in the cache, and
        // smaller parts cost the audio model 1 to 2 %
        let rows = m.div_ceil(CHUNK).div_ceil(t) * CHUNK;
        let (u, par) = (&u, &par);
        ctx.workers.for_chunks(t, &mut y, rows * n, &|ci, chunk| {
            let r0 = ci * rows;
            let cnt = chunk.len() / n;
            f(u, &xv[r0 * k..(r0 + cnt) * k], cnt, n, par, chunk)
        });
    }
    Ok(Tensor {
        shape,
        data: Data::U8(y),
    })
}

#[cfg(test)]
mod tests {
    //! Ports of `core/ort-ops/src/test/cpp/ljq4_test.cc` (the portable path's cases).
    use super::*;
    use crate::ops::pool::Pool;

    /// std::mt19937 (32-bit Mersenne Twister), to draw the same kind of cases as the C++ test.
    struct Mt {
        s: [u32; 624],
        i: usize,
    }
    impl Mt {
        fn new(seed: u32) -> Mt {
            let mut s = [0u32; 624];
            s[0] = seed;
            for i in 1..624 {
                s[i] = 1_812_433_253u32
                    .wrapping_mul(s[i - 1] ^ (s[i - 1] >> 30))
                    .wrapping_add(i as u32);
            }
            Mt { s, i: 624 }
        }
        fn next(&mut self) -> u32 {
            if self.i >= 624 {
                for i in 0..624 {
                    let y = (self.s[i] & 0x8000_0000) | (self.s[(i + 1) % 624] & 0x7fff_ffff);
                    let mut v = self.s[(i + 397) % 624] ^ (y >> 1);
                    if y & 1 != 0 {
                        v ^= 0x9908_b0df;
                    }
                    self.s[i] = v;
                }
                self.i = 0;
            }
            let mut y = self.s[self.i];
            self.i += 1;
            y ^= y >> 11;
            y ^= (y << 7) & 0x9d2c_5680;
            y ^= (y << 15) & 0xefc6_0000;
            y ^ (y >> 18)
        }
        fn uniform(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (hi - lo) * (self.next() as f32 / 4_294_967_296.0)
        }
        fn normal(&mut self, sd: f32) -> f32 {
            let u1 = (self.next() as f64 + 1.0) / 4_294_967_297.0;
            let u2 = self.next() as f64 / 4_294_967_296.0;
            ((-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()) as f32 * sd
        }
    }

    struct Layer {
        block: usize,
        m: usize,
        k: usize,
        n: usize,
        w: Vec<u8>,
        x: Vec<u8>,
        xs: f32,
        ys: f32,
        xz: u8,
        yz: u8,
        exact: Vec<f64>,
    }

    fn random_layer(block: usize, m: usize, k: usize, n: usize, rng: &mut Mt) -> Layer {
        let groups = if block == 0 {
            1
        } else {
            round_up(k, GROUP) / GROUP
        };
        let span = if block == 0 { k } else { GROUP };
        let q: Vec<i8> = (0..n * k).map(|_| (rng.next() % 16) as i8 - 8).collect();
        let scale: Vec<f32> = (0..n * groups)
            .map(|_| {
                let s = rng.uniform(0.001, 0.021);
                if block != 0 {
                    bf16_to_f32(f32_to_bf16(s))
                } else {
                    s
                }
            })
            .collect();
        let bias: Vec<f32> = (0..n).map(|_| rng.normal(0.5)).collect();
        let w = pack_weights(n, k, block, &q, &scale, &bias);
        let x: Vec<u8> = (0..m * k).map(|_| (rng.next() & 0xFF) as u8).collect();
        let (xs, xz, yz) = (0.02f32, 37u8, 120u8);
        let mut exact = vec![0f64; m * n];
        let mut peak = 0f64;
        for r in 0..m {
            for o in 0..n {
                let mut sum = 0f64;
                for g in 0..groups {
                    let mut acc = 0i64;
                    for c in g * span..k.min((g + 1) * span) {
                        acc += (i64::from(x[r * k + c]) - i64::from(xz)) * i64::from(q[o * k + c]);
                    }
                    sum += f64::from(scale[o * groups + g]) * acc as f64;
                }
                exact[r * n + o] = f64::from(xs) * sum + f64::from(bias[o]);
                peak = peak.max(exact[r * n + o].abs());
            }
        }
        Layer {
            block,
            m,
            k,
            n,
            w,
            x,
            xs,
            ys: (peak / 100.0) as f32,
            xz,
            yz,
            exact,
        }
    }

    fn call(p: &Prepared, l: &Layer) -> Vec<u8> {
        let mut pool = Pool::default();
        let mut ctx = Ctx {
            pool: &mut pool,
            threads: 1,
            workers: &mut crate::workers::Workers::new(1),
        };
        let x = Tensor::new(vec![l.m, l.k], Data::U8(l.x.clone())).unwrap();
        let f = |v: f32| Tensor::from_f32(vec![], vec![v]).unwrap();
        let b = |v: u8| Tensor::new(vec![], Data::U8(vec![v])).unwrap();
        let y = run(p, &x, &f(l.xs), &b(l.xz), &f(l.ys), &b(l.yz), &mut ctx).unwrap();
        y.as_u8().unwrap().to_vec()
    }

    fn check(p: &Prepared, l: &Layer, what: &str) {
        let y = call(p, l);
        let mut wrong = 0;
        for i in 0..l.m * l.n {
            let unrounded = l.exact[i] / f64::from(l.ys) + f64::from(l.yz);
            let expected = unrounded.round_ties_even().clamp(0.0, 255.0) as i32;
            let diff = (i32::from(y[i]) - expected).abs();
            if diff == 0 {
                continue;
            }
            let half = (unrounded - unrounded.floor() - 0.5).abs() < 2e-3;
            if !(diff == 1 && half) {
                wrong += 1;
            }
        }
        assert_eq!(wrong, 0, "{what}: {wrong} wrong");
    }

    fn prepared(l: &Layer) -> Prepared {
        let w = Tensor::new(vec![l.w.len()], Data::U8(l.w.clone())).unwrap();
        Prepared::new(&w, l.n, l.block).unwrap()
    }

    // Packed B32 I8MM vs scalar group sums with the original ordered f32
    // arithmetic. Includes final partial row tiles and padded input groups.
    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    #[test]
    fn b32_i8mm_matches_plain_bytes() {
        if !crate::features().neon {
            return;
        }
        let mut rng = Mt::new(901);
        for (m, k, n) in [
            (1, 1, 8),
            (2, 31, 16),
            (3, 32, 8),
            (4, 33, 32),
            (5, 48, 64),
            (6, 64, 16),
            (6, 1, 8),
            (12, 33, 24),
            (18, 80, 32),
            (24, 160, 48),
            (8, 48, 24),
            (12, 80, 16),
            (12, 96, 16),
            (8, 128, 64),
            (6, 240, 16),
            (8, 256, 8),
            (12, 320, 40),
            (8, 512, 16),
            (7, 65, 24),
            (63, 128, 8),
            (65, 96, 128),
            (137, 960, 32),
            (1, 1280, 384),
        ] {
            let mut l = random_layer(GROUP, m, k, n, &mut rng);
            let weights = prepared(&l);
            let u = unpack_blocks(&l.w, n, k);
            for (xz, yz) in [(0, 255), (127, 128), (255, 0), (37, 120)] {
                for xs in [l.xs, 0., 1e-6, 1e6] {
                    for ys in [l.ys, l.ys * 64., l.ys / 64.] {
                        let p = Params {
                            xs,
                            xz,
                            inverse: 1. / ys,
                            yz,
                        };
                        let mut want = vec![1; m * n];
                        let mut got = vec![2; m * n];
                        blocks_body(&u, &l.x, m, n, &p, &mut want);
                        // SAFETY: same preconditions as run().
                        unsafe { b32_plain_neon(&l.w, &l.x, k, n, &p, &mut got) };
                        assert_eq!(want, got, "NEON M={m} K={k} N={n} xs={xs}");
                        if crate::features().dotprod {
                            unsafe { b32_sdot(&l.w, &l.x, k, n, &p, &mut got) };
                            assert_eq!(want, got, "SDOT M={m} K={k} N={n} xs={xs}");
                        }
                        if crate::features().i8mm {
                            got.fill(2);
                            unsafe { b32_next(&weights.blob, &l.x, k, n, &p, &mut got) };
                        }
                        assert_eq!(
                            want, got,
                            "M={m} K={k} N={n} xs={xs} xz={xz} ys={ys} yz={yz}"
                        );
                    }
                }
                for (i, x) in l.x.iter_mut().enumerate() {
                    *x = if i % 2 == 0 { 0 } else { 255 };
                }
            }
        }
    }

    #[cfg(all(target_arch = "aarch64", target_endian = "little"))]
    #[test]
    fn b32_i8mm_round_ties_even() {
        if !crate::features().neon {
            return;
        }
        let biases = [-128.5, -127.5, -1.5, -0.5, 0.5, 1.5, 126.5, 127.5];
        let weights = pack_weights(8, 32, 32, &[0; 256], &[1.; 8], &biases);
        let p = Params {
            xs: 1.,
            xz: 128,
            inverse: 1.,
            yz: 128,
        };
        let mut got = [0u8; 8];
        unsafe { b32_plain_neon(&weights, &[128; 32], 32, 8, &p, &mut got) };
        assert_eq!(got, [0, 0, 126, 128, 128, 130, 254, 255]);
        if crate::features().dotprod {
            unsafe { b32_sdot(&weights, &[128; 32], 32, 8, &p, &mut got) };
            assert_eq!(got, [0, 0, 126, 128, 128, 130, 254, 255]);
        }
        if crate::features().i8mm {
            got.fill(0);
            unsafe {
                b32_i8mm(
                    &expand_b32(&weights, 8).unwrap(),
                    &[128; 32],
                    32,
                    8,
                    &p,
                    &mut got,
                )
            };
        }
        assert_eq!(got, [0, 0, 126, 128, 128, 130, 254, 255]);
    }

    /// The 32-bit NEON rows on the packed weights against the plain code: partial row tiles, a cut
    /// last group, zero points and scales at their ends, inputs at 0 and 255. With VFPv4 every byte
    /// is equal. The variant for processors without it rounds one step twice and may be one off,
    /// rarely.
    #[cfg(target_arch = "arm")]
    #[test]
    fn neon32_blocks_match_plain() {
        use crate::ops::neon32::{b32, B32};
        let f = crate::features();
        if !f.neon {
            println!("32-bit NEON Q4Conv1x1 SKIPPED");
            return;
        }
        let mut rng = Mt::new(901);
        let (mut total, mut off_by_one) = (0usize, 0usize);
        for (m, k, n) in [
            (1, 1, 8),
            (2, 31, 16),
            (3, 32, 8),
            (4, 33, 32),
            (5, 48, 64),
            (7, 65, 24),
            (8, 64, 16),
            (9, 64, 8),
            (33, 128, 8),
            (21, 96, 128),
            (37, 960, 32),
            (1, 1280, 384),
        ] {
            let mut l = random_layer(GROUP, m, k, n, &mut rng);
            let weights = prepared(&l);
            assert!(weights.neon32);
            let u = weights.unpacked(k).unwrap();
            for (xz, yz) in [(0, 255), (127, 128), (255, 0), (37, 120)] {
                for xs in [l.xs, 0., 1e-6, 1e6] {
                    for ys in [l.ys, l.ys * 64., l.ys / 64.] {
                        let inverse = 1. / ys;
                        let p = Params {
                            xs,
                            xz,
                            inverse,
                            yz,
                        };
                        let v = B32 {
                            xs,
                            xz,
                            inverse,
                            yz,
                        };
                        assert!(v.ok());
                        let mut want = vec![1; m * n];
                        blocks_body(&u, &l.x, m, n, &p, &mut want);
                        let mut got = vec![2; m * n];
                        if f.vfpv4 {
                            // SAFETY: NEON and VFPv4 were detected.
                            unsafe { b32(true, &l.w, &l.x, k, n, &v, &mut got) };
                            assert_eq!(want, got, "M={m} K={k} N={n} xs={xs} xz={xz} ys={ys}");
                        }
                        // SAFETY: NEON was detected.
                        unsafe { b32(false, &l.w, &l.x, k, n, &v, &mut got) };
                        for (a, b) in want.iter().zip(&got) {
                            assert!(a.abs_diff(*b) <= 1, "split M={m} K={k} N={n} xs={xs}");
                            off_by_one += usize::from(a != b);
                        }
                        total += m * n;
                    }
                }
                for (i, x) in l.x.iter_mut().enumerate() {
                    *x = if i % 2 == 0 { 0 } else { 255 };
                }
            }
        }
        println!("without VFPv4: {off_by_one} of {total} bytes one off");
        assert!(off_by_one * 2000 < total);
        // products at the end of their range: every x - 128 is -128 and every weight -8
        let w = pack_weights(8, 64, 32, &[-8; 512], &[0.5; 16], &[0.25; 8]);
        let v = B32 {
            xs: 1.0,
            xz: 128,
            inverse: 1.0 / 512.0,
            yz: 0,
        };
        let mut got = [0u8; 8];
        // SAFETY: NEON was detected.
        unsafe { b32(false, &w, &[0; 64], 64, 8, &v, &mut got) };
        assert_eq!(got, [64; 8]);
    }

    #[test]
    fn layers_against_exact_sums() {
        let mut rng = Mt::new(7);
        let shapes = [
            (197, 48, 192),
            (63, 128, 48),
            (128, 960, 256),
            (1, 960, 1280),
            (15, 80, 50),
            (1, 1280, 960),
            (130, 1024, 256),
            (3, 33, 9),
            (64, 16, 8),
            (5, 7, 3),
        ];
        for block in [0, 32] {
            for &(m, k, n) in &shapes {
                let l = random_layer(block, m, k, n, &mut rng);
                let p = prepared(&l);
                for c in 0..2 {
                    check(&p, &l, &format!("block {block} M={m} K={k} N={n} call {c}"));
                }
            }
        }
    }

    /// The blocked rows as the operator calls them (on x86-64 compiled with FMA) against the same
    /// source compiled without it, where every fused step is a call of `fmaf`.
    #[test]
    fn fma_compiled_blocks_match_the_same_source() {
        let mut rng = Mt::new(11);
        for (m, k, n) in [(9, 16, 8), (5, 48, 24), (3, 33, 9), (2, 960, 64)] {
            let l = random_layer(GROUP, m, k, n, &mut rng);
            let u = unpack_blocks(&l.w, n, k);
            // the output scale of the layer, then coarser and finer ones (halves, the clamp)
            for ys in [l.ys, l.ys * 64.0, l.ys / 64.0] {
                let p = Params {
                    xs: l.xs,
                    xz: i32::from(l.xz),
                    inverse: 1.0 / ys,
                    yz: i32::from(l.yz),
                };
                let (mut want, mut got) = (vec![1u8; m * n], vec![2u8; m * n]);
                blocks_body(&u, &l.x, m, n, &p, &mut want);
                blocks(&u, &l.x, m, n, &p, &mut got);
                assert_eq!(want, got, "M={m} K={k} N={n} ys {ys}");
            }
        }
    }

    /// The x86 group sums on the lane model (every machine) and on the hardware (x86-64 with
    /// AVX2) against the plain loop: the int8 ends in every combination and group counts around
    /// the 8-group step.
    #[test]
    fn x86_group_sums_match_plain() {
        let mut st = 9u32;
        let mut rnd = || {
            st = st.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (st >> 16) as u8
        };
        for groups in [1usize, 7, 8, 9, 30, 40] {
            for fill in 0..4 {
                let row: Vec<i16> = (0..groups * GROUP)
                    .map(|i| match fill {
                        0 => i16::from(rnd()) - 128,
                        1 => -128,
                        2 => 127,
                        _ => [-128, 127, 0, -1][i % 4],
                    })
                    .collect();
                let w: Vec<i8> = (0..groups * GROUP)
                    .map(|i| match fill {
                        0 => rnd() as i8,
                        1 => -128,
                        2 => [-128, 127][i % 2],
                        _ => [-128, -128, 127, 1, -8, 7][i % 6],
                    })
                    .collect();
                let mut want = vec![7i32; groups];
                group_sums_plain(&row, &w, &mut want);
                let mut got = vec![8i32; groups];
                // SAFETY: the lane model touches only the slices, as asserted inside.
                unsafe { group_sums_x86::<crate::ops::x86::Emu>(&row, &w, &mut got) };
                assert_eq!(want, got, "model {groups} fill {fill}");
                #[cfg(target_arch = "x86_64")]
                if crate::ops::simd::features().avx2 {
                    let mut h = vec![9i32; groups];
                    // SAFETY: AVX2 was detected; the lengths are asserted inside.
                    unsafe { group_sums_avx2(&row, &w, &mut h) };
                    assert_eq!(want, h, "avx2 {groups} fill {fill}");
                }
            }
        }
    }

    #[test]
    fn expanded_b32_rejects_truncated_panels() {
        for len in [0, 64, 207, 209, 327, 417] {
            assert!(expand_b32(&vec![0; len], 16).is_err());
        }
        assert_eq!(expand_b32(&[0; 416], 16).unwrap().len(), 768);
    }

    #[test]
    fn cache_is_keyed_on_k() {
        let mut rng = Mt::new(7);
        for block in [0, 32] {
            let narrow = random_layer(block, 64, 48, 64, &mut rng);
            let wide = random_layer(block, 64, 64, 64, &mut rng);
            assert_eq!(narrow.w.len(), wide.w.len());
            // One node, two Ks of the same packed size: the decode must follow K.
            let p = prepared(&narrow);
            check(&p, &narrow, "K 48 first");
            let p2 = prepared(&wide);
            *p2.cache.lock().unwrap() = p.cache.lock().unwrap().clone();
            check(&p2, &wide, "K 64 after 48");
            let p3 = prepared(&narrow);
            *p3.cache.lock().unwrap() = p2.cache.lock().unwrap().clone();
            check(&p3, &narrow, "K 48 again");
        }
    }

    #[test]
    fn pack_unpack_roundtrip() {
        let mut rng = Mt::new(3);
        for block in [0, 32] {
            for &(n, k) in &[(9, 33), (8, 64), (3, 7), (16, 96)] {
                let groups = if block == 0 {
                    1
                } else {
                    round_up(k, GROUP) / GROUP
                };
                let q: Vec<i8> = (0..n * k).map(|_| (rng.next() % 16) as i8 - 8).collect();
                let scale: Vec<f32> = (0..n * groups)
                    .map(|_| bf16_to_f32(f32_to_bf16(rng.uniform(0.001, 0.02))))
                    .collect();
                let bias: Vec<f32> = (0..n).map(|_| rng.normal(1.0)).collect();
                let w = pack_weights(n, k, block, &q, &scale, &bias);
                assert_eq!(w.len(), weight_bytes(n, k, block));
                let u = if block == 0 {
                    unpack_channels(&w, n, k)
                } else {
                    unpack_blocks(&w, n, k)
                };
                for o in 0..n {
                    match &u.packed {
                        Some(pb) => assert!((0..k).all(|c| pb.get(o, c) == q[o * k + c])),
                        None => {
                            assert_eq!(&u.values[o * u.kp..o * u.kp + k], &q[o * k..(o + 1) * k])
                        }
                    }
                    assert_eq!(u.bias[o], bias[o]);
                }
                assert_eq!(u.scales, scale);
            }
        }
    }

    #[test]
    fn bf16_rounding() {
        assert_eq!(f32_to_bf16(1.0), 0x3f80);
        // ties to even: 1 + 2^-8 sits halfway between 1 and 1 + 2^-7
        assert_eq!(f32_to_bf16(f32::from_bits(0x3f80_8000)), 0x3f80);
        assert_eq!(f32_to_bf16(f32::from_bits(0x3f81_8000)), 0x3f82);
        assert_eq!(bf16_to_f32(0x4000), 2.0);
    }

    #[test]
    fn errors() {
        let l = random_layer(0, 4, 32, 8, &mut Mt::new(1));
        let p = prepared(&l);
        let mut pool = Pool::default();
        let mut ctx = Ctx {
            pool: &mut pool,
            threads: 1,
            workers: &mut crate::workers::Workers::new(1),
        };
        let f = |v: f32| Tensor::from_f32(vec![], vec![v]).unwrap();
        let b = |v: u8| Tensor::new(vec![], Data::U8(vec![v])).unwrap();
        let x = Tensor::new(vec![4, 32], Data::U8(l.x.clone())).unwrap();
        assert!(run(&p, &x, &f(0.02), &b(1), &f(0.0), &b(1), &mut ctx).is_err());
        assert!(run(&p, &x, &f(f32::NAN), &b(1), &f(1.0), &b(1), &mut ctx).is_err());
        let two = Tensor::from_f32(vec![2], vec![1.0, 1.0]).unwrap();
        assert!(run(&p, &x, &two, &b(1), &f(1.0), &b(1), &mut ctx).is_err());
        let x96 = Tensor::new(vec![1, 96], Data::U8(vec![0; 96])).unwrap();
        assert!(run(&p, &x96, &f(0.02), &b(1), &f(1.0), &b(1), &mut ctx).is_err());
    }
}

// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Specializations for complete 4/6-row tiles and full 16-byte segments.
// The only partial group considered here has 16 live inputs and 16 zeros.
#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
#[target_feature(enable = "neon,i8mm")]
#[inline(never)]
unsafe fn b32_direct<const R: usize, const G: usize, const HALF: bool, const Y0: bool>(
    w: &[u8],
    x: &[u8],
    k: usize,
    n: usize,
    p: &Params,
    y: &mut [u8],
) {
    use std::arch::aarch64::*;
    let groups = if G > 0 { G } else { k.div_ceil(32) };
    let stride = groups * 320 + 64;
    let m = y.len() / n;
    assert!(k > 0 && k % 16 == 0 && k.div_ceil(32) == groups && HALF == (k % 32 == 16));
    assert!(R == 4 || R == 6);
    assert!(m % R == 0 && n % 8 == 0 && w.len() == n / 8 * stride);
    assert!(y.len() == m * n && x.len() == m * k && (0..=255).contains(&p.yz));
    assert!(!Y0 || p.yz == 0);
    let mut panel = vec![vdupq_n_s8(0); groups * (2 * R)];
    let sign = vdupq_n_u8(128);
    for r in (0..m).step_by(R) {
        // SAFETY: k contains complete 16-byte segments. All R rows are in x.
        for j in 0..k / 16 {
            for rp in 0..R / 2 {
                let a = x.as_ptr().add((r + rp * 2) * k + 16 * j);
                let l = vreinterpretq_s64_u8(veorq_u8(vld1q_u8(a), sign));
                let h = vreinterpretq_s64_u8(veorq_u8(vld1q_u8(a.add(k)), sign));
                panel[j * R + rp] = vreinterpretq_s8_s64(vzip1q_s64(l, h));
                panel[j * R + rp + R / 2] = vreinterpretq_s8_s64(vzip2q_s64(l, h));
            }
        }
        for c in (0..n).step_by(8) {
            // SAFETY: the validated stride covers every group and the final 64 bytes.
            let mut wp = w.as_ptr().add(c / 8 * stride);
            let mut sums = [[vdupq_n_f32(0.); 4]; 3];
            for g in 0..groups {
                let mut dots = [[vdupq_n_s32(0); 4]; 3];
                let block = panel.as_ptr().add(g * (2 * R));
                for seg in 0..2 {
                    for high in 0..2 {
                        if HALF && g + 1 == groups && high == 1 {
                            continue;
                        }
                        for pair in 0..4 {
                            let b = vreinterpretq_s8_u8(vld1q_u8(
                                wp.add(128 * seg + 64 * high + 16 * pair),
                            ));
                            for rp in 0..R / 2 {
                                let a = *block.add(R * high + (R / 2) * seg + rp);
                                dots[rp][pair] = igemm::smmla(dots[rp][pair], a, b);
                            }
                        }
                    }
                }
                for pair in 0..4 {
                    let scale = vreinterpretq_f32_u8(vld1q_u8(wp.add(256 + 16 * pair)));
                    for rp in 0..R / 2 {
                        let a = vcvtq_f32_s32(dots[rp][pair]);
                        sums[rp][pair] = vfmaq_f32(sums[rp][pair], a, scale);
                    }
                }
                wp = wp.add(320);
            }
            for rp in 0..R / 2 {
                let mut q = [[vdupq_n_s32(0); 2]; 2];
                for half in 0..2 {
                    let z = vreinterpretq_f32_u8(vld1q_u8(wp.add(16 * half)));
                    let b = vreinterpretq_f32_u8(vld1q_u8(wp.add(32 + 16 * half)));
                    let l = vreinterpretq_s64_f32(sums[rp][2 * half]);
                    let h = vreinterpretq_s64_f32(sums[rp][2 * half + 1]);
                    let rows = [vzip1q_s64(l, h), vzip2q_s64(l, h)];
                    for t in 0..2 {
                        let s = vreinterpretq_f32_s64(rows[t]);
                        let a = vfmaq_n_f32(s, z, (128 - p.xz) as f32);
                        let v = vaddq_f32(vmulq_n_f32(a, p.xs), b);
                        q[t][half] = vcvtnq_s32_f32(vmulq_n_f32(v, p.inverse));
                    }
                }
                for t in 0..2 {
                    // Saturating first to i16 is exact after the final [0,255] clamp:
                    // even -32768 + 255 < 0 and 32767 + 0 > 255.
                    let s = vcombine_s16(vqmovn_s32(q[t][0]), vqmovn_s32(q[t][1]));
                    let b = if Y0 {
                        vqmovn_u16(vcombine_u16(vqmovun_s32(q[t][0]), vqmovun_s32(q[t][1])))
                    } else {
                        vqmovun_s16(vqaddq_s16(s, vdupq_n_s16(p.yz as i16)))
                    };
                    vst1_u8(y.as_mut_ptr().add((r + rp * 2 + t) * n + c), b);
                }
            }
        }
    }
}

#[cfg(all(target_arch = "aarch64", target_endian = "little"))]
#[target_feature(enable = "neon,i8mm")]
unsafe fn b32_next(w: &[u8], x: &[u8], k: usize, n: usize, p: &Params, y: &mut [u8]) {
    let m = y.len() / n;
    match (k, m % 6, m % 4, p.yz) {
        (48, _, 0, 0) => b32_direct::<4, 2, true, true>(w, x, k, n, p, y),
        (80, _, 0, 0) => b32_direct::<4, 3, true, true>(w, x, k, n, p, y),
        (80, _, 0, _) => b32_direct::<4, 3, true, false>(w, x, k, n, p, y),
        (240, 0, _, _) => b32_direct::<6, 8, true, false>(w, x, k, n, p, y),
        (96, _, 0, _) => b32_direct::<4, 3, false, false>(w, x, k, n, p, y),
        (128, _, 0, _) => b32_direct::<4, 4, false, false>(w, x, k, n, p, y),
        (160, 0, _, 0) => b32_direct::<6, 5, false, true>(w, x, k, n, p, y),
        (256, _, 0, 0) => b32_direct::<4, 8, false, true>(w, x, k, n, p, y),
        (320, _, 0, _) => b32_direct::<4, 10, false, false>(w, x, k, n, p, y),
        (512, _, 0, _) => b32_direct::<4, 16, false, false>(w, x, k, n, p, y),
        _ => b32_i8mm(w, x, k, n, p, y),
    }
}
