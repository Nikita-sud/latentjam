// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! NEON kernels for 32-bit Arm (`armeabi-v7a`), the twins of the plain loops that dominate there.
//!
//! Stable Rust has neither the NEON intrinsics nor `target_feature(enable = "neon")` on this
//! architecture, so each kernel is one `asm!` block (unified syntax, assembled as Thumb-2 for
//! Android) that owns its whole inner loop. The operators run them only when the kernel reports
//! NEON (see [`super::simd`]).
//!
//! Arithmetic:
//! * integer kernels are exact, as their plain twins;
//! * Advanced SIMD on ARMv7 rounds to nearest even but flushes subnormal operands and results to
//!   zero. The kernels that round to a byte take only parameters for which a flushed value cannot
//!   change that byte ([`tame`]); the float product ([`sgemm`]) flushes, which its description
//!   covers;
//! * a fused step is `vfma.f32` where the CPU has VFPv4 (`fused`), the same single rounding as
//!   `f32::mul_add`. Without VFPv4 (Cortex-A8 and A9) it is `vmla.f32`: the product and the sum are
//!   rounded separately.

use super::requant::Requant;

/// `asm!` with the NEON assembler enabled and every vector register clobbered. The `d` names
/// matter: a `q4` to `q7` clobber does not make this target save the callee-saved `d8` to `d15`.
macro_rules! neon_asm {
    ([$($line:expr),+ $(,)?] $($operand:tt)*) => {
        core::arch::asm!(
            ".fpu neon-vfpv4",
            $($line,)+
            $($operand)*
            out("d0") _, out("d1") _, out("d2") _, out("d3") _,
            out("d4") _, out("d5") _, out("d6") _, out("d7") _,
            out("d8") _, out("d9") _, out("d10") _, out("d11") _,
            out("d12") _, out("d13") _, out("d14") _, out("d15") _,
            out("d16") _, out("d17") _, out("d18") _, out("d19") _,
            out("d20") _, out("d21") _, out("d22") _, out("d23") _,
            out("d24") _, out("d25") _, out("d26") _, out("d27") _,
            out("d28") _, out("d29") _, out("d30") _, out("d31") _,
            options(nostack)
        )
    };
}

/// Zero, or a size in [2^-40, 2^40]. With such factors a value that ARMv7 NEON flushes to zero
/// (below 2^-126) stays far below half a unit of the rounded byte whatever follows, so the plain
/// code, which keeps subnormals, gives the same byte.
pub(crate) fn tame(v: f32) -> bool {
    v == 0.0 || (f32::from_bits(0x2b80_0000)..=f32::from_bits(0x5380_0000)).contains(&v.abs())
}

/// Whether [`requant_row`] takes these parameters: a uint8 zero point (as `requant::x86_ok`) and
/// a [`tame`] factor. The per-column scales and biases may hold anything.
pub(crate) fn requant_ok(p: &Requant) -> bool {
    (0..=255).contains(&p.zp) && tame(p.inverse)
}

/// The two 32-bit words after the clamp bounds: 1.5 * 2^23, whose sum with a value in
/// [-512, 512] rounds it half to even into the low mantissa bits, and what turns the bits of that
/// sum into the integer plus the zero point.
const MAGIC: f32 = 12_582_912.0;

fn magic_zp(zp: i32) -> i32 {
    zp.wrapping_sub(MAGIC.to_bits() as i32)
}

/// Two vectors of floats (in `$a`, `$b`) to eight bytes in `$d`: clamp to [-512, 512] (with
/// `0 <= zp <= 255` nothing beyond changes the byte), NaN to 0, round half to even, add the zero
/// point, narrow with saturation. q12: 512, q13: -512, q14: [`MAGIC`], q15: [`magic_zp`].
macro_rules! to_bytes {
    ($a:literal, $b:literal, $ta:literal, $tb:literal, $da:literal, $db:literal, $q:literal, $d:literal) => {
        concat!(
            "vceq.f32 ",
            $ta,
            ", ",
            $a,
            ", ",
            $a,
            "\n",
            "vceq.f32 ",
            $tb,
            ", ",
            $b,
            ", ",
            $b,
            "\n",
            "vmin.f32 ",
            $a,
            ", ",
            $a,
            ", q12\n",
            "vmin.f32 ",
            $b,
            ", ",
            $b,
            ", q12\n",
            "vmax.f32 ",
            $a,
            ", ",
            $a,
            ", q13\n",
            "vmax.f32 ",
            $b,
            ", ",
            $b,
            ", q13\n",
            "vand ",
            $a,
            ", ",
            $a,
            ", ",
            $ta,
            "\n",
            "vand ",
            $b,
            ", ",
            $b,
            ", ",
            $tb,
            "\n",
            "vadd.f32 ",
            $a,
            ", ",
            $a,
            ", q14\n",
            "vadd.f32 ",
            $b,
            ", ",
            $b,
            ", q14\n",
            "vadd.i32 ",
            $a,
            ", ",
            $a,
            ", q15\n",
            "vadd.i32 ",
            $b,
            ", ",
            $b,
            ", q15\n",
            "vqmovun.s32 ",
            $da,
            ", ",
            $a,
            "\n",
            "vqmovun.s32 ",
            $db,
            ", ",
            $b,
            "\n",
            "vqmovn.u16 ",
            $d,
            ", ",
            $q
        )
    };
}

/// Twin of `requant::row_plain`: per value `(acc + add) * mul` modulo 2^32, the conversion, the
/// product with the scale, the sum with the bias and the product with `inverse`, each rounded on
/// its own, then [`to_bytes`].
///
/// # Safety
/// The CPU must have NEON.
pub(crate) unsafe fn requant_row(acc: &[i32], p: &Requant, dst: &mut [u8]) {
    let n = dst.len();
    assert!(acc.len() >= n && p.add.len() >= n && p.scale.len() >= n && p.bias.len() >= n);
    assert!(requant_ok(p));
    let blocks = n / 8;
    if blocks > 0 {
        let c = [
            512.0f32.to_bits(),
            (-512.0f32).to_bits(),
            MAGIC.to_bits(),
            magic_zp(p.zp) as u32,
        ];
        neon_asm!([
            "vld1.32 {{d0, d1}}, [{c}]",
            "vdup.32 q12, d0[0]",
            "vdup.32 q13, d0[1]",
            "vdup.32 q14, d1[0]",
            "vdup.32 q15, d1[1]",
            "vdup.32 q10, {mul}",
            "vdup.32 q11, {inv}",
            "2:",
            "vld1.32 {{d0-d3}}, [{acc}]!",
            "vld1.32 {{d4-d7}}, [{add}]!",
            "vld1.32 {{d8-d11}}, [{scale}]!",
            "vld1.32 {{d12-d15}}, [{bias}]!",
            "vadd.i32 q0, q0, q2",
            "vadd.i32 q1, q1, q3",
            "vmul.i32 q0, q0, q10",
            "vmul.i32 q1, q1, q10",
            "vcvt.f32.s32 q0, q0",
            "vcvt.f32.s32 q1, q1",
            "vmul.f32 q0, q0, q4",
            "vmul.f32 q1, q1, q5",
            "vadd.f32 q0, q0, q6",
            "vadd.f32 q1, q1, q7",
            "vmul.f32 q0, q0, q11",
            "vmul.f32 q1, q1, q11",
            to_bytes!("q0", "q1", "q8", "q9", "d0", "d1", "q0", "d0"),
            "subs {n}, {n}, #1",
            "vst1.8 {{d0}}, [{dst}]!",
            "bne 2b",
        ]
            c = in(reg) c.as_ptr(),
            mul = in(reg) p.mul,
            inv = in(reg) p.inverse.to_bits(),
            acc = inout(reg) acc.as_ptr() => _,
            add = inout(reg) p.add.as_ptr() => _,
            scale = inout(reg) p.scale.as_ptr() => _,
            bias = inout(reg) p.bias.as_ptr() => _,
            dst = inout(reg) dst.as_mut_ptr() => _,
            n = inout(reg) blocks => _,
        );
    }
    for j in blocks * 8..n {
        dst[j] = super::requant::one(
            acc[j], p.add[j], p.mul, p.scale[j], p.bias[j], p.inverse, p.zp,
        );
    }
}

// ---- Q4Conv1x1, blocks of 32 ----

const GROUP: usize = 32;

/// Rows (an even number) that go through one weight panel before the next: rows and panel stay in
/// the first-level cache.
const ROWS: usize = 8;

/// Whether every block scale of these B32 weights is 0 or has a size in [2^-60, 2^60].
///
/// Then the ordered sum `sum = fma(float(acc), scale, sum)` needs no fused instruction: `acc` is a
/// sum of 32 products of a value in [-128, 127] and one in [-8, 7], so at most 2^15 in size, and
/// `scale` is a bfloat16 with 8 significant bits. Their product has at most 23 significant bits
/// and is exact in f32, which leaves one rounding, that of the sum. All terms are multiples of
/// 2^-67, so no sum is subnormal either.
pub(crate) fn b32_scales_ok(w: &[u8], n: usize) -> bool {
    let stride = match (n / 8, n % 8) {
        (panels, 0) if panels > 0 && w.len() % panels == 0 => w.len() / panels,
        _ => return false,
    };
    if stride < 64 || !(stride - 64).is_multiple_of(144) {
        return false;
    }
    w.chunks_exact(stride).all(|panel| {
        panel[..stride - 64].chunks_exact(144).all(|g| {
            g[128..].chunks_exact(2).all(|b| {
                let e = (u16::from_le_bytes([b[0], b[1]]) & 0x7fff) >> 7;
                (67..=187).contains(&e) || u16::from_le_bytes([b[0], b[1]]) & 0x7fff == 0
            })
        })
    })
}

/// Two columns of one group by two rows. In: q12 the columns' bytes 0..7 (nibbles of K 0..7 and
/// 16..23), q14 bytes 8..15 (K 8..15 and 24..31); the centred rows in q0-q1 and q2-q3. Out: the
/// exact sums of the two columns, in `$r0` for row 0 and `$r1` for row 1. Each 16-bit lane takes
/// four products of at most 1024, then the pairwise sums stay within 2^14 until the last one
/// widens. `$l0` and `$l1` load the next q12 and q14 as soon as those are free.
macro_rules! b32_pair {
    ($r0:literal, $r1:literal, $l0:literal, $l1:literal) => {
        concat!(
            "vshl.i8 q13, q12, #4\n",
            "vshl.i8 q15, q14, #4\n",
            "vshr.s8 q12, q12, #4\n",
            "vshr.s8 q13, q13, #4\n",
            "vshr.s8 q14, q14, #4\n",
            "vshr.s8 q15, q15, #4\n",
            "vmull.s8 q8, d26, d0\n",
            "vmull.s8 q9, d27, d0\n",
            "vmull.s8 q10, d26, d4\n",
            "vmull.s8 q11, d27, d4\n",
            "vmlal.s8 q8, d24, d2\n",
            "vmlal.s8 q9, d25, d2\n",
            "vmlal.s8 q10, d24, d6\n",
            "vmlal.s8 q11, d25, d6\n",
            $l0,
            "\n",
            "vmlal.s8 q8, d30, d1\n",
            "vmlal.s8 q9, d31, d1\n",
            "vmlal.s8 q10, d30, d5\n",
            "vmlal.s8 q11, d31, d5\n",
            "vmlal.s8 q8, d28, d3\n",
            "vmlal.s8 q9, d29, d3\n",
            "vmlal.s8 q10, d28, d7\n",
            "vmlal.s8 q11, d29, d7\n",
            $l1,
            "\n",
            "vpadd.i16 d16, d16, d17\n",
            "vpadd.i16 d18, d18, d19\n",
            "vpadd.i16 d20, d20, d21\n",
            "vpadd.i16 d22, d22, d23\n",
            "vpadd.i16 d16, d16, d18\n",
            "vpadd.i16 d20, d20, d22\n",
            "vpaddl.s16 ",
            $r0,
            ", d16\n",
            "vpaddl.s16 ",
            $r1,
            ", d20"
        )
    };
}

/// `sums[r][c]` over the groups of one eight-column panel for two rows (`x`: per group 32 centred
/// bytes of row 0, then of row 1).
unsafe fn b32_sums(w: *const u8, x: *const u8, groups: usize, sums: &mut [f32; 16]) {
    neon_asm!([
        "vmov.i32 q8, #0",
        "vmov.i32 q9, #0",
        "vst1.32 {{d16-d19}}, [{s}]",
        "add {t}, {s}, #32",
        "vst1.32 {{d16-d19}}, [{t}]",
        "add {w1}, {w}, #64",
        "vld1.8 {{d24, d25}}, [{w}]!",
        "vld1.8 {{d28, d29}}, [{w1}]!",
        "2:",
        "vld1.8 {{d0-d3}}, [{x}]!",
        "vld1.8 {{d4-d7}}, [{x}]!",
        b32_pair!("d8", "d12", "vld1.8 {{d24, d25}}, [{w}]!", "vld1.8 {{d28, d29}}, [{w1}]!"),
        b32_pair!("d9", "d13", "vld1.8 {{d24, d25}}, [{w}]!", "vld1.8 {{d28, d29}}, [{w1}]!"),
        b32_pair!("d10", "d14", "vld1.8 {{d24, d25}}, [{w}]!", "vld1.8 {{d28, d29}}, [{w1}]!"),
        // after the fourth pair: this group's scales
        b32_pair!("d11", "d15", "vld1.16 {{d24, d25}}, [{w1}]!", "vld1.32 {{d0-d3}}, [{s}]"),
        "vld1.32 {{d4-d7}}, [{t}]",
        "vshll.i16 q14, d24, #16",
        "vshll.i16 q15, d25, #16",
        "vcvt.f32.s32 q4, q4",
        "vcvt.f32.s32 q5, q5",
        "vcvt.f32.s32 q6, q6",
        "vcvt.f32.s32 q7, q7",
        "subs {g}, {g}, #1",
        "vmla.f32 q0, q4, q14",
        "vmla.f32 q1, q5, q15",
        "vmla.f32 q2, q6, q14",
        "vmla.f32 q3, q7, q15",
        "mov {w}, {w1}",
        "add {w1}, {w}, #64",
        "vst1.32 {{d0-d3}}, [{s}]",
        "vst1.32 {{d4-d7}}, [{t}]",
        "beq 3f",
        "vld1.8 {{d24, d25}}, [{w}]!",
        "vld1.8 {{d28, d29}}, [{w1}]!",
        "b 2b",
        "3:",
    ]
        w = inout(reg) w => _,
        w1 = out(reg) _,
        x = inout(reg) x => _,
        g = inout(reg) groups => _,
        s = in(reg) sums.as_mut_ptr(),
        t = out(reg) _,
    );
}

/// The last steps for one row of eight outputs: `v = ((fma(z, offset, sum) * xs) + bias) * inverse`
/// and [`to_bytes`]. `zb`: the panel's 8 zero-point sums, then its 8 biases. `c`: the four words
/// of [`requant_row`], then offset, xs, inverse.
macro_rules! b32_finish {
    ($name:ident, $fma:literal) => {
        unsafe fn $name(sums: *const f32, zb: *const u8, c: &[u32; 8], dst: *mut u8) {
            neon_asm!([
                "vld1.32 {{d8-d11}}, [{c}]",
                "vdup.32 q12, d8[0]",
                "vdup.32 q13, d8[1]",
                "vdup.32 q14, d9[0]",
                "vdup.32 q15, d9[1]",
                "vdup.32 q8, d10[0]",
                "vdup.32 q9, d10[1]",
                "vdup.32 q10, d11[0]",
                "vld1.32 {{d0-d3}}, [{s}]",
                "vld1.8 {{d4-d7}}, [{z}]!",
                "vld1.8 {{d12-d15}}, [{z}]",
                concat!($fma, " q0, q2, q8"),
                concat!($fma, " q1, q3, q8"),
                "vmul.f32 q0, q0, q9",
                "vmul.f32 q1, q1, q9",
                "vadd.f32 q0, q0, q6",
                "vadd.f32 q1, q1, q7",
                "vmul.f32 q0, q0, q10",
                "vmul.f32 q1, q1, q10",
                to_bytes!("q0", "q1", "q2", "q3", "d0", "d1", "q0", "d0"),
                "vst1.8 {{d0}}, [{d}]",
            ]
                c = in(reg) c.as_ptr(),
                s = in(reg) sums,
                z = inout(reg) zb => _,
                d = in(reg) dst,
            );
        }
    };
}
b32_finish!(b32_finish_fused, "vfma.f32");
b32_finish!(b32_finish_split, "vmla.f32");

/// The scalars of a [`b32`] call.
pub(crate) struct B32 {
    pub xs: f32,
    pub xz: i32,
    pub inverse: f32,
    pub yz: i32,
}

impl B32 {
    /// Whether [`b32`] takes these scalars (see [`tame`]).
    pub(crate) fn ok(&self) -> bool {
        tame(self.xs)
            && tame(self.inverse)
            && (0..=255).contains(&self.xz)
            && (0..=255).contains(&self.yz)
    }
}

/// Twin of `q4::blocks_body` on the packed weights themselves, two rows by eight columns at a time.
/// With `fused` every output is the plain code's. Without VFPv4 one step per output (the
/// zero-point term) is rounded twice, which can move an output by one where it lies on the edge
/// between two bytes.
///
/// # Safety
/// The CPU must have NEON, and VFPv4 for `fused`.
pub(crate) unsafe fn b32(
    fused: bool,
    w: &[u8],
    x: &[u8],
    k: usize,
    n: usize,
    p: &B32,
    y: &mut [u8],
) {
    let m = y.len() / n;
    let groups = k.div_ceil(GROUP);
    let kp = groups * GROUP;
    let stride = groups * 144 + 64;
    assert!(k > 0 && n.is_multiple_of(8) && y.len() == m * n && x.len() == m * k);
    assert!(w.len() == n / 8 * stride && p.ok());
    let c = [
        512.0f32.to_bits(),
        (-512.0f32).to_bits(),
        MAGIC.to_bits(),
        magic_zp(p.yz) as u32,
        ((128 - p.xz) as f32).to_bits(),
        p.xs.to_bits(),
        p.inverse.to_bits(),
        0,
    ];
    let finish = if fused {
        b32_finish_fused
    } else {
        b32_finish_split
    };
    // x - 128, zero past K; a missing second row is computed from stale bytes and not stored
    let mut rows = vec![0u8; ROWS * kp];
    let mut sums = [0.0f32; 16];
    for (x, y) in x.chunks(ROWS * k).zip(y.chunks_mut(ROWS * n)) {
        let cnt = y.len() / n;
        for (r, src) in x.chunks_exact(k).enumerate() {
            let pair = &mut rows[r / 2 * 2 * kp..(r / 2 + 1) * 2 * kp];
            for (d, s) in pair.chunks_exact_mut(2 * GROUP).zip(src.chunks(GROUP)) {
                centre(&mut d[r % 2 * GROUP..][..s.len()], s);
            }
        }
        for (ci, panel) in w.chunks_exact(stride).enumerate() {
            let zb = &panel[groups * 144..];
            for r in (0..cnt).step_by(2) {
                b32_sums(
                    panel.as_ptr(),
                    rows[r * kp..(r + 2) * kp].as_ptr(),
                    groups,
                    &mut sums,
                );
                for t in 0..2.min(cnt - r) {
                    let out = &mut y[(r + t) * n + ci * 8..][..8];
                    finish(sums[8 * t..].as_ptr(), zb.as_ptr(), &c, out.as_mut_ptr());
                }
            }
        }
    }
}

/// `d = s - 128` as int8 bits, four bytes at a time (without NEON in the compiler's sight a byte
/// loop stays one).
fn centre(d: &mut [u8], s: &[u8]) {
    let (dw, dt) = d.as_chunks_mut::<4>();
    let (sw, st) = s.as_chunks::<4>();
    for (d, s) in dw.iter_mut().zip(sw) {
        *d = (u32::from_ne_bytes(*s) ^ 0x8080_8080).to_ne_bytes();
    }
    for (d, &s) in dt.iter_mut().zip(st) {
        *d = s ^ 0x80;
    }
}

// ---- int8 matrix product, the `Dot4` layout ----

/// Two rows by four columns over two K groups. `$l0` is the group's first load; q6, q7: the rows'
/// four values of the two groups (`d12`, `d13` row 0; `d14`, `d15` row 1). `$pair` finishes the
/// 16-bit lanes with the second group.
macro_rules! dot4_half {
    ($pair:ident, $step:literal, $a0:literal, $a1:literal, $a2:literal, $a3:literal) => {
        concat!(
            "vld1.8 {{d0, d1}}, [{b}], {s32}\n",
            "vld1.8 {{d2, d3}}, [{b}]",
            $step,
            "\n",
            "vmull.s8 q2, d0, d12\n",
            "vmull.s8 q3, d1, d12\n",
            "vmull.s8 q4, d0, d14\n",
            "vmull.s8 q5, d1, d14\n",
            $pair!($a0, $a1, $a2, $a3),
            "vpadal.s16 ",
            $a0,
            ", q2\n",
            "vpadal.s16 ",
            $a1,
            ", q3\n",
            "vpadal.s16 ",
            $a2,
            ", q4\n",
            "vpadal.s16 ",
            $a3,
            ", q5"
        )
    };
}

/// Two products to a 16-bit lane: at most 2 * 128 * 127 in size when no weight is -128.
macro_rules! two_products {
    ($a0:literal, $a1:literal, $a2:literal, $a3:literal) => {
        "vmlal.s8 q2, d2, d13\nvmlal.s8 q3, d3, d13\nvmlal.s8 q4, d2, d15\nvmlal.s8 q5, d3, d15\n"
    };
}

/// One product to a 16-bit lane, for weights that hold -128 (-128 * -128 twice is 2^15).
macro_rules! one_product {
    ($a0:literal, $a1:literal, $a2:literal, $a3:literal) => {
        concat!(
            "vpadal.s16 ", $a0, ", q2\n",
            "vpadal.s16 ", $a1, ", q3\n",
            "vpadal.s16 ", $a2, ", q4\n",
            "vpadal.s16 ", $a3, ", q5\n",
            "vmull.s8 q2, d2, d13\nvmull.s8 q3, d3, d13\nvmull.s8 q4, d2, d15\nvmull.s8 q5, d3, d15\n"
        )
    };
}

/// `a`: the first of two neighbouring rows in a packed panel, `b`: a panel of eight columns,
/// `groups > 0` K groups of four. Exact sums; the 32-bit ones wrap like the plain twin's.
macro_rules! dot4_2x8 {
    ($name:ident, $pair:ident) => {
        unsafe fn $name(a: *const i8, b: *const i8, groups: usize, out: &mut [i32; 16]) {
            neon_asm!([
                "vmov.i32 q8, #0",
                "vmov.i32 q9, #0",
                "vmov.i32 q10, #0",
                "vmov.i32 q11, #0",
                "vmov.i32 q12, #0",
                "vmov.i32 q13, #0",
                "vmov.i32 q14, #0",
                "vmov.i32 q15, #0",
                "subs {g}, {g}, #2",
                "blt 3f",
                "2:",
                "vld1.32 {{d12[]}}, [{a}], {s32}",
                "vld1.32 {{d13[]}}, [{a}], {s32}",
                "vld1.32 {{d14[]}}, [{a1}], {s32}",
                "vld1.32 {{d15[]}}, [{a1}], {s32}",
                dot4_half!($pair, ", {m16}", "q8", "q9", "q12", "q13"),
                "subs {g}, {g}, #2",
                dot4_half!($pair, "!", "q10", "q11", "q14", "q15"),
                "bge 2b",
                "3:",
                "adds {g}, {g}, #2",
                "beq 4f",
                // an odd last group
                "vld1.32 {{d12[]}}, [{a}]",
                "vld1.32 {{d14[]}}, [{a1}]",
                "vld1.8 {{d0-d3}}, [{b}]",
                "vmull.s8 q2, d0, d12",
                "vmull.s8 q3, d1, d12",
                "vmull.s8 q4, d0, d14",
                "vmull.s8 q5, d1, d14",
                "vpadal.s16 q8, q2",
                "vpadal.s16 q9, q3",
                "vpadal.s16 q12, q4",
                "vpadal.s16 q13, q5",
                "vmull.s8 q2, d2, d12",
                "vmull.s8 q3, d3, d12",
                "vmull.s8 q4, d2, d14",
                "vmull.s8 q5, d3, d14",
                "vpadal.s16 q10, q2",
                "vpadal.s16 q11, q3",
                "vpadal.s16 q14, q4",
                "vpadal.s16 q15, q5",
                "4:",
                "vpadd.i32 d0, d16, d17",
                "vpadd.i32 d1, d18, d19",
                "vpadd.i32 d2, d20, d21",
                "vpadd.i32 d3, d22, d23",
                "vpadd.i32 d4, d24, d25",
                "vpadd.i32 d5, d26, d27",
                "vpadd.i32 d6, d28, d29",
                "vpadd.i32 d7, d30, d31",
                "vst1.32 {{d0-d3}}, [{o}]!",
                "vst1.32 {{d4-d7}}, [{o}]",
            ]
                a = inout(reg) a => _,
                a1 = inout(reg) a.add(4) => _,
                b = inout(reg) b => _,
                g = inout(reg) groups => _,
                s32 = in(reg) 32,
                m16 = in(reg) -16,
                o = inout(reg) out.as_mut_ptr() => _,
            );
        }
    };
}
dot4_2x8!(dot4_2x8_two, two_products);
dot4_2x8!(dot4_2x8_one, one_product);

/// Twin of `igemm::gemm_plain` for the `Dot4` layout: `a` holds whole panels of eight rows, `b`
/// of eight columns, of `kp` values each. `no_min`: no value of `b` is -128.
///
/// # Safety
/// The CPU must have NEON.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn gemm_dot4(
    a: &[i8],
    m: usize,
    b: &[i8],
    n: usize,
    kp: usize,
    no_min: bool,
    out: &mut [i32],
    ldo: usize,
) {
    if kp == 0 {
        for r in 0..m {
            out[r * ldo..r * ldo + n].fill(0);
        }
        return;
    }
    assert!(
        kp.is_multiple_of(4)
            && a.len() >= m.div_ceil(8) * 8 * kp
            && b.len() >= n.div_ceil(8) * 8 * kp
    );
    let kernel = if no_min { dot4_2x8_two } else { dot4_2x8_one };
    let mut t = [0i32; 16];
    // one panel of A at a time, so that it stays in the first-level cache
    for p0 in (0..m).step_by(8) {
        let pa = &a[p0 * kp..(p0 + 8) * kp];
        for j0 in (0..n).step_by(8) {
            let pb = &b[j0 * kp..(j0 + 8) * kp];
            let nr = 8.min(n - j0);
            for r in (0..8.min(m - p0)).step_by(2) {
                kernel(pa[r * 4..].as_ptr(), pb.as_ptr(), kp / 4, &mut t);
                for h in 0..2.min(m - p0 - r) {
                    let o = (p0 + r + h) * ldo + j0;
                    out[o..o + nr].copy_from_slice(&t[8 * h..8 * h + nr]);
                }
            }
        }
    }
}

// ---- depthwise convolution ----

/// Most taps [`dw_run`] takes.
const MAX_TAPS: usize = 64;

/// Four pixels by eight channels over all taps. `taps`: byte offsets into the image (from `x`) and
/// into the weights (from `w`). `x - xzp` is exact in 16 bits, the products in 32, and the sums
/// wrap like the plain twin's.
#[allow(clippy::too_many_arguments)]
unsafe fn dw_4x8(
    x: *const u8,
    step: usize,
    w: *const i16,
    taps: &[[usize; 2]],
    bias: *const i32,
    xzp: u8,
    acc: *mut i32,
    row: usize,
) {
    neon_asm!([
        "vld1.32 {{d16-d19}}, [{bias}]",
        "vdup.8 d14, {z}",
        "vmov q10, q8",
        "vmov q11, q9",
        "vmov q12, q8",
        "vmov q13, q9",
        "vmov q14, q8",
        "vmov q15, q9",
        "2:",
        "ldr {p}, [{t}], #4",
        "ldr {q}, [{t}], #4",
        "add {p}, {p}, {x}",
        "add {q}, {q}, {w}",
        "vld1.8 {{d2}}, [{p}], {step}",
        "vld1.8 {{d4}}, [{p}], {step}",
        "vld1.8 {{d6}}, [{p}], {step}",
        "vld1.8 {{d8}}, [{p}]",
        "vld1.16 {{d0, d1}}, [{q}]",
        "vsubl.u8 q1, d2, d14",
        "vsubl.u8 q2, d4, d14",
        "vsubl.u8 q3, d6, d14",
        "vsubl.u8 q4, d8, d14",
        "vmlal.s16 q8, d2, d0",
        "vmlal.s16 q9, d3, d1",
        "vmlal.s16 q10, d4, d0",
        "vmlal.s16 q11, d5, d1",
        "subs {n}, {n}, #1",
        "vmlal.s16 q12, d6, d0",
        "vmlal.s16 q13, d7, d1",
        "vmlal.s16 q14, d8, d0",
        "vmlal.s16 q15, d9, d1",
        "bne 2b",
        "vst1.32 {{d16-d19}}, [{o}], {row}",
        "vst1.32 {{d20-d23}}, [{o}], {row}",
        "vst1.32 {{d24-d27}}, [{o}], {row}",
        "vst1.32 {{d28-d31}}, [{o}]",
    ]
        x = in(reg) x,
        step = in(reg) step,
        w = in(reg) w,
        t = inout(reg) taps.as_ptr() => _,
        n = inout(reg) taps.len() => _,
        bias = in(reg) bias,
        z = in(reg) u32::from(xzp),
        p = out(reg) _,
        q = out(reg) _,
        o = inout(reg) acc => _,
        row = in(reg) row * 4,
    );
}

/// One pixel by eight channels, as [`dw_4x8`].
unsafe fn dw_1x8(
    x: *const u8,
    w: *const i16,
    taps: &[[usize; 2]],
    bias: *const i32,
    xzp: u8,
    acc: *mut i32,
) {
    neon_asm!([
        "vld1.32 {{d16-d19}}, [{bias}]",
        "vdup.8 d14, {z}",
        "2:",
        "ldr {p}, [{t}], #4",
        "ldr {q}, [{t}], #4",
        "add {p}, {p}, {x}",
        "add {q}, {q}, {w}",
        "vld1.8 {{d2}}, [{p}]",
        "vld1.16 {{d0, d1}}, [{q}]",
        "subs {n}, {n}, #1",
        "vsubl.u8 q1, d2, d14",
        "vmlal.s16 q8, d2, d0",
        "vmlal.s16 q9, d3, d1",
        "bne 2b",
        "vst1.32 {{d16-d19}}, [{o}]",
    ]
        x = in(reg) x,
        w = in(reg) w,
        t = inout(reg) taps.as_ptr() => _,
        n = inout(reg) taps.len() => _,
        bias = in(reg) bias,
        z = in(reg) u32::from(xzp),
        p = out(reg) _,
        q = out(reg) _,
        o = in(reg) acc,
    );
}

/// The accumulators of a run of depthwise pixels (`acc`: `bias.len()` per pixel), as the plain
/// kernel sums them; `false`, with nothing written, when there are no taps or too many. Pixel `i`
/// reads its channel vectors at `base + i * step + rel` for each `(rel, tap)`.
///
/// # Safety
/// The CPU must have NEON.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn dw_run(
    acc: &mut [i32],
    img: &[u8],
    base: usize,
    step: usize,
    taps: &[(usize, usize)],
    w: &[i16],
    bias: &[i32],
    xzp: i32,
) -> bool {
    let m = bias.len();
    if m == 0
        || acc.is_empty()
        || taps.is_empty()
        || taps.len() > MAX_TAPS
        || !(0..=255).contains(&xzp)
    {
        return false;
    }
    let cnt = acc.len() / m;
    assert_eq!(acc.len(), cnt * m);
    let last = base + (cnt - 1) * step;
    let mut table = [[0usize; 2]; MAX_TAPS];
    for (e, &(rel, t)) in table.iter_mut().zip(taps) {
        assert!(last + rel + m <= img.len() && (t + 1) * m <= w.len());
        *e = [rel, 2 * t * m];
    }
    let table = &table[..taps.len()];
    let m8 = m / 8 * 8;
    let mut i = 0;
    while i < cnt {
        let four = i + 4 <= cnt;
        let px = base + i * step;
        for c in (0..m8).step_by(8) {
            let (x, wc) = (img.as_ptr().add(px + c), w.as_ptr().add(c));
            let (b, o) = (bias.as_ptr().add(c), acc.as_mut_ptr().add(i * m + c));
            if four {
                dw_4x8(x, step, wc, table, b, xzp as u8, o, m);
            } else {
                dw_1x8(x, wc, table, b, xzp as u8, o);
            }
        }
        let next = i + if four { 4 } else { 1 };
        // channels past the last eight: the plain arithmetic
        for (j, row) in acc[i * m..next * m].chunks_exact_mut(m).enumerate() {
            for c in m8..m {
                row[c] = taps.iter().fold(bias[c], |a, &(rel, t)| {
                    let v = i32::from(img[px + j * step + rel + c]) - xzp;
                    a.wrapping_add(v * i32::from(w[t * m + c]))
                });
            }
        }
        i = next;
    }
    true
}

// ---- QLinearAdd ----

/// The parameters of `quant::QlAdd`, in the order the kernel loads them.
#[repr(C)]
pub(crate) struct QlAdd {
    pub ma: i32,
    pub mb: i32,
    pub neg_shift: i32,
    pub zc: i32,
    pub za: u32,
    pub zb: u32,
}

/// Twin of `quant::qladd_run_plain` for whole blocks of eight; returns how many values it wrote.
/// The steps are those of the 64-bit NEON kernel: wrapping products and sum, one less for
/// negative sums, a rounding shift on the unbounded value, the zero point, two saturations.
///
/// # Safety
/// The CPU must have NEON.
pub(crate) unsafe fn qladd_run(q: &QlAdd, a: &[u8], b: &[u8], out: &mut [u8]) -> usize {
    let blocks = out.len().min(a.len()).min(b.len()) / 8;
    if blocks == 0 {
        return 0;
    }
    neon_asm!([
        "vld1.32 {{d0-d2}}, [{q}]",
        "vdup.32 q12, d0[0]",
        "vdup.32 q13, d0[1]",
        "vdup.32 q14, d1[0]",
        "vdup.32 q15, d1[1]",
        "vdup.8 d14, d2[0]",
        "vdup.8 d15, d2[4]",
        "2:",
        "vld1.8 {{d0}}, [{a}]!",
        "vld1.8 {{d2}}, [{b}]!",
        "vsubl.u8 q0, d0, d14",
        "vsubl.u8 q1, d2, d15",
        "vmovl.s16 q8, d0",
        "vmovl.s16 q9, d1",
        "vmovl.s16 q10, d2",
        "vmovl.s16 q11, d3",
        "vmul.i32 q8, q8, q12",
        "vmul.i32 q9, q9, q12",
        "vmla.i32 q8, q10, q13",
        "vmla.i32 q9, q11, q13",
        "vsra.s32 q8, q8, #31",
        "vsra.s32 q9, q9, #31",
        "vrshl.s32 q8, q8, q14",
        "vrshl.s32 q9, q9, q14",
        "vadd.i32 q8, q8, q15",
        "vadd.i32 q9, q9, q15",
        "vqmovn.s32 d0, q8",
        "vqmovn.s32 d1, q9",
        "subs {n}, {n}, #1",
        "vqmovun.s16 d0, q0",
        "vst1.8 {{d0}}, [{o}]!",
        "bne 2b",
    ]
        q = in(reg) q,
        a = inout(reg) a.as_ptr() => _,
        b = inout(reg) b.as_ptr() => _,
        o = inout(reg) out.as_mut_ptr() => _,
        n = inout(reg) blocks => _,
    );
    blocks * 8
}

// ---- float matrix product ----

/// Columns per panel of B (`matmul::NR`) and rows per tile.
const NR: usize = 12;
const MR: usize = 3;

/// One K step of three rows by twelve columns, column block by column block, each operand
/// reloaded (`$l*`) as soon as its last product is issued.
macro_rules! sgemm_step {
    ($fma:literal; $b0:literal, $b1:literal, $a0:literal, $a1:literal, $a2:literal, $b2:literal) => {
        concat!(
            $fma,
            " q7, q0, q3\n",
            $fma,
            " q10, q0, q4\n",
            $fma,
            " q13, q0, q5\n",
            $b0,
            "\n",
            $fma,
            " q8, q1, q3\n",
            $fma,
            " q11, q1, q4\n",
            $fma,
            " q14, q1, q5\n",
            $b1,
            "\n",
            $fma,
            " q9, q2, q3\n",
            $a0,
            "\n",
            $fma,
            " q12, q2, q4\n",
            $a1,
            "\n",
            $fma,
            " q15, q2, q5\n",
            $a2,
            "\n",
            $b2
        )
    };
}

/// `out[r][c] = sum_kk a[r][kk] * b[kk][c]` for `k > 0` steps from +0, in order. Row `r` of A is
/// read at `a[r]`, `step` bytes apart.
macro_rules! sgemm_3x12 {
    ($name:ident, $fma:literal) => {
        unsafe fn $name(a: [*const f32; MR], step: usize, b: *const f32, k: usize, out: &mut [f32; MR * NR]) {
            neon_asm!([
                "vmov.i32 q7, #0",
                "vmov.i32 q8, #0",
                "vmov.i32 q9, #0",
                "vmov.i32 q10, #0",
                "vmov.i32 q11, #0",
                "vmov.i32 q12, #0",
                "vmov.i32 q13, #0",
                "vmov.i32 q14, #0",
                "vmov.i32 q15, #0",
                "vld1.32 {{d0-d3}}, [{b}]!",
                "vld1.32 {{d4, d5}}, [{b}]!",
                "vld1.32 {{d6[], d7[]}}, [{a0}], {step}",
                "vld1.32 {{d8[], d9[]}}, [{a1}], {step}",
                "vld1.32 {{d10[], d11[]}}, [{a2}], {step}",
                "subs {k}, {k}, #1",
                "beq 3f",
                "2:",
                sgemm_step!($fma;
                    "vld1.32 {{d0, d1}}, [{b}]!",
                    "vld1.32 {{d2, d3}}, [{b}]!",
                    "vld1.32 {{d6[], d7[]}}, [{a0}], {step}",
                    "vld1.32 {{d8[], d9[]}}, [{a1}], {step}",
                    "vld1.32 {{d10[], d11[]}}, [{a2}], {step}",
                    "vld1.32 {{d4, d5}}, [{b}]!"),
                "subs {k}, {k}, #1",
                "bne 2b",
                "3:",
                sgemm_step!($fma; "", "", "", "", "", ""),
                "vst1.32 {{d14-d17}}, [{o}]!",
                "vst1.32 {{d18-d21}}, [{o}]!",
                "vst1.32 {{d22-d25}}, [{o}]!",
                "vst1.32 {{d26-d29}}, [{o}]!",
                "vst1.32 {{d30, d31}}, [{o}]",
            ]
                a0 = inout(reg) a[0] => _,
                a1 = inout(reg) a[1] => _,
                a2 = inout(reg) a[2] => _,
                step = in(reg) step,
                b = inout(reg) b => _,
                k = inout(reg) k => _,
                o = inout(reg) out.as_mut_ptr() => _,
            );
        }
    };
}
sgemm_3x12!(sgemm_3x12_fused, "vfma.f32");
sgemm_3x12!(sgemm_3x12_split, "vmla.f32");

/// Twin of `matmul::sgemm_rows` without SIMD, reading A in place: per output one chain of
/// multiply-adds from +0 inside each block of `bk` steps, then `combine(output, sum, first block,
/// column)` per block in order. `identity`: combining the first block is a copy.
///
/// With `fused` the bits are the plain code's, but for subnormal numbers: NEON reads and writes
/// them as zero, so a product or partial sum below 2^-126 is lost.
///
/// # Safety
/// The CPU must have NEON, and VFPv4 for `fused`.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn sgemm(
    fused: bool,
    a: &[f32],
    lda: usize,
    trans_a: bool,
    bp: &[f32],
    out: &mut [f32],
    m: usize,
    n: usize,
    k: usize,
    bk: usize,
    identity: bool,
    combine: impl Fn(&mut f32, f32, bool, usize),
) {
    if m == 0 || n == 0 {
        return;
    }
    let (row, step) = if trans_a { (1, lda) } else { (lda, 1) };
    assert!(k > 0 && bk > 0 && a.len() > (m - 1) * row + (k - 1) * step);
    assert!(bp.len() >= n.div_ceil(NR) * k * NR && out.len() >= (m - 1) * n + n);
    let kernel = if fused {
        sgemm_3x12_fused
    } else {
        sgemm_3x12_split
    };
    let mut t = [0.0f32; MR * NR];
    for i0 in (0..m).step_by(MR) {
        for (p, panel) in bp.chunks_exact(k * NR).take(n.div_ceil(NR)).enumerate() {
            let j0 = p * NR;
            let nr = NR.min(n - j0);
            for kb in (0..k).step_by(bk) {
                // rows past the last one repeat it and are dropped
                let at = |r: usize| a.as_ptr().add((i0 + r).min(m - 1) * row + kb * step);
                let steps = bk.min(k - kb);
                kernel(
                    [at(0), at(1), at(2)],
                    step * 4,
                    panel[kb * NR..].as_ptr(),
                    steps,
                    &mut t,
                );
                for r in 0..MR.min(m - i0) {
                    let o = (i0 + r) * n + j0;
                    if identity && kb == 0 {
                        out[o..o + nr].copy_from_slice(&t[r * NR..r * NR + nr]);
                        continue;
                    }
                    for (c, (d, &v)) in out[o..o + nr].iter_mut().zip(&t[r * NR..]).enumerate() {
                        combine(d, v, kb == 0, j0 + c);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::simd::features;
    use super::*;

    struct Rng(u32);
    impl Rng {
        fn next(&mut self) -> u32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0
        }
        /// Any size from 2^-20 to 2^20.
        fn float(&mut self) -> f32 {
            let r = self.next();
            f32::from_bits((r & 0x807f_ffff) | ((107 + self.next() % 40) << 23))
        }
    }

    /// The tests of this module compare nothing without NEON: say so, and fail where it is known
    /// to be there (`LJ_INFER_NO_SIMD` turns it off on purpose).
    fn neon() -> bool {
        let on = features().neon;
        let off = std::env::var_os("LJ_INFER_NO_SIMD").is_some_and(|v| v != "0");
        println!("32-bit NEON kernels {}", if on { "run" } else { "SKIPPED" });
        assert!(on || off, "no NEON in AT_HWCAP");
        on
    }

    /// An `asm!` block that forgets a register it writes breaks its caller silently. Every kernel
    /// is called with values alive in all the registers the compiler has, and with the
    /// callee-saved ones checked from outside.
    #[test]
    fn kernels_keep_the_callers_registers() {
        if !neon() {
            return;
        }
        #[inline(never)]
        fn alive(seed: f64, f: &mut dyn FnMut()) -> f64 {
            let v: [f64; 24] = std::array::from_fn(|i| std::hint::black_box(seed + i as f64));
            f();
            v.iter().enumerate().map(|(i, x)| x * (i + 1) as f64).sum()
        }
        /// d8 to d15 before and after `f`.
        #[inline(never)]
        fn saved(f: &mut dyn FnMut()) -> bool {
            let set: [u64; 8] = std::array::from_fn(|i| 0x1111_2222_3333_0000 + i as u64);
            let mut got = [0u64; 8];
            #[inline(never)]
            extern "C" fn call(f: *mut &mut dyn FnMut()) {
                // SAFETY: `saved` passes its own live reference.
                unsafe { (*f)() }
            }
            let mut f = f;
            // SAFETY: loads and stores d8 to d15 around an ordinary call.
            unsafe {
                std::arch::asm!(
                    "vldmia {set}, {{d8-d15}}",
                    "blx {call}",
                    "vstmia {got}, {{d8-d15}}",
                    set = in(reg) set.as_ptr(),
                    got = in(reg) got.as_mut_ptr(),
                    call = in(reg) call as extern "C" fn(*mut &mut dyn FnMut()),
                    in("r0") &mut f as *mut &mut dyn FnMut(),
                    out("d8") _, out("d9") _, out("d10") _, out("d11") _,
                    out("d12") _, out("d13") _, out("d14") _, out("d15") _,
                    clobber_abi("C"),
                );
            }
            got == set
        }
        let ints = vec![3i32; 64];
        let ones = vec![1.0f32; 64];
        let bytes = vec![7u8; 4096];
        let rq = Requant {
            add: &ints,
            mul: 1,
            scale: &ones,
            bias: &ones,
            inverse: 1.0,
            zp: 5,
        };
        let want: f64 = (0..24).map(|i| (0.5 + i as f64) * (i + 1) as f64).sum();
        let fused = features().vfpv4;
        let mut kernels: Vec<(&str, Box<dyn FnMut()>)> = vec![
            (
                "requant",
                Box::new(|| unsafe { requant_row(&ints, &rq, &mut [0; 64]) }),
            ),
            (
                "b32",
                Box::new(|| {
                    let p = B32 {
                        xs: 1.0,
                        xz: 3,
                        inverse: 1.0,
                        yz: 3,
                    };
                    unsafe { b32(fused, &[0; 208], &bytes[..64], 32, 8, &p, &mut [0; 16]) }
                }),
            ),
            (
                "gemm",
                Box::new(|| unsafe {
                    gemm_dot4(&[1; 128], 8, &[1; 128], 8, 16, true, &mut [0; 64], 8);
                    gemm_dot4(&[1; 128], 8, &[1; 128], 8, 16, false, &mut [0; 64], 8)
                }),
            ),
            (
                "depthwise",
                Box::new(|| unsafe {
                    dw_run(
                        &mut [0; 80],
                        &bytes,
                        0,
                        16,
                        &[(0, 0), (16, 1)],
                        &[2; 32],
                        &ints[..16],
                        1,
                    );
                }),
            ),
            (
                "add",
                Box::new(|| unsafe {
                    let q = QlAdd {
                        ma: 1 << 21,
                        mb: 5,
                        neg_shift: -20,
                        zc: 1,
                        za: 2,
                        zb: 3,
                    };
                    qladd_run(&q, &bytes, &bytes, &mut [0; 64]);
                }),
            ),
            (
                "sgemm",
                Box::new(|| unsafe {
                    let copy = |d: &mut f32, v: f32, _: bool, _: usize| *d = v;
                    sgemm(
                        fused,
                        &ones,
                        4,
                        false,
                        &ones,
                        &mut [0.0; 48],
                        4,
                        12,
                        4,
                        4,
                        true,
                        copy,
                    )
                }),
            ),
        ];
        for (name, f) in &mut kernels {
            assert_eq!(alive(0.5, f), want, "{name}");
            assert!(saved(f), "{name}: d8 to d15");
        }
    }

    /// Every edge of the byte rounding, with subnormal and non-finite scales and biases.
    #[test]
    fn requant_matches_plain() {
        if !neon() {
            return;
        }
        let mut g = Rng(77);
        let odd = [
            f32::NAN,
            -f32::NAN,
            f32::INFINITY,
            -f32::INFINITY,
            0.0,
            -0.0,
            1e-42,
            -1e-44,
            f32::MIN_POSITIVE,
            1e30,
            -1e30,
            0.5,
            -0.5,
            3e38,
        ];
        let ends = [
            i32::MIN,
            i32::MAX,
            0,
            1,
            -1,
            511,
            512,
            513,
            -512,
            -513,
            1 << 24,
        ];
        let n = 219;
        let mut compared = 0;
        for case in 0..60u32 {
            let mut acc: Vec<i32> = (0..n).map(|_| g.next() as i32 >> (case % 24)).collect();
            let mut add: Vec<i32> = (0..n).map(|_| g.next() as i32 >> 14).collect();
            let mut scale: Vec<f32> = (0..n).map(|_| g.float() * 1e-3).collect();
            let mut bias: Vec<f32> = (0..n).map(|_| g.float()).collect();
            if case % 4 == 1 {
                // exact halves around every byte
                for j in 0..n {
                    (acc[j], add[j], scale[j], bias[j]) = (g.next() as i32 % 1400, 0, 0.5, 0.0);
                }
            }
            if case % 2 == 0 {
                for j in (0..n).step_by(3) {
                    acc[j] = ends[g.next() as usize % ends.len()];
                    scale[j] = odd[g.next() as usize % odd.len()];
                    bias[(j * 5 + 1) % n] = odd[g.next() as usize % odd.len()];
                }
            }
            for mul in [1, 16, -3, i32::MIN] {
                for inverse in [
                    1.0,
                    0.37,
                    3.0,
                    1e-9,
                    1e12,
                    -0.0,
                    -2.0,
                    f32::NAN,
                    1e-39,
                    1e30,
                ] {
                    for zp in [0, 1, 120, 255, 256, -1] {
                        let p = Requant {
                            add: &add,
                            mul,
                            scale: &scale,
                            bias: &bias,
                            inverse,
                            zp,
                        };
                        if !requant_ok(&p) {
                            continue;
                        }
                        for len in [0, 7, 8, 17, n] {
                            let (mut want, mut got) = (vec![1u8; len], vec![2u8; len]);
                            super::super::requant::row_plain(&acc, &p, &mut want);
                            // SAFETY: NEON was detected above.
                            unsafe { requant_row(&acc, &p, &mut got) };
                            assert_eq!(want, got, "case {case} mul {mul} inv {inverse} zp {zp}");
                            compared += len;
                        }
                    }
                }
            }
        }
        assert!(compared > 100_000);
    }

    /// Both int8 kernels against sums in 64 bits: random operands and the ends of int8 in every
    /// combination, partial panels, odd group counts. The two-products kernel never sees -128.
    #[test]
    fn dot4_matches_the_exact_sums() {
        if !neon() {
            return;
        }
        let mut g = Rng(5);
        for (m, n, k) in [
            (1, 1, 4),
            (2, 8, 8),
            (3, 9, 12),
            (8, 8, 288),
            (9, 17, 20),
            (13, 5, 260),
            (16, 24, 1024),
            (7, 31, 4),
            (64, 40, 36),
            (0, 8, 8),
            (5, 8, 0),
        ] {
            for fill in 0..5 {
                for no_min in [true, false] {
                    let lo = if no_min { -127 } else { -128i8 };
                    let mut pick = |i: usize, lo: i8| match fill {
                        0 => (g.next() as i8).max(lo),
                        1 => lo,
                        2 => 127,
                        3 => [lo, 127, 0, -1][i % 4],
                        _ => [127, lo, lo, 1][(i / 3) % 4],
                    };
                    let a: Vec<i8> = (0..m * k).map(|i| pick(i, -128)).collect();
                    let b: Vec<i8> = (0..n * k).map(|i| pick(i * 7 + 1, lo)).collect();
                    let pack = |v: &[i8], rows: usize| {
                        // rows past the last one hold values that must not matter
                        let mut p = vec![-128i8; rows.div_ceil(8) * 8 * k];
                        for r in 0..rows {
                            for kk in 0..k {
                                p[r / 8 * 8 * k + kk / 4 * 32 + r % 8 * 4 + kk % 4] = v[r * k + kk];
                            }
                        }
                        p
                    };
                    let ldo = n + 3;
                    let mut want = vec![7i32; m * ldo];
                    for r in 0..m {
                        for c in 0..n {
                            let s: i64 = (0..k)
                                .map(|kk| i64::from(a[r * k + kk]) * i64::from(b[c * k + kk]))
                                .sum();
                            want[r * ldo + c] = s as i32;
                        }
                    }
                    let mut got = vec![7i32; m * ldo];
                    // SAFETY: NEON was detected above.
                    unsafe {
                        gemm_dot4(&pack(&a, m), m, &pack(&b, n), n, k, no_min, &mut got, ldo)
                    };
                    assert_eq!(want, got, "{m}x{n}x{k} fill {fill} no_min {no_min}");
                }
            }
        }
    }

    /// The float tiles against their definition: the fused ones bit for bit, the unfused ones
    /// against the same chain with two roundings per step. Both orders of A, partial tiles, several
    /// K blocks, a scale and a bias.
    #[test]
    fn sgemm_matches_the_chain() {
        if !neon() {
            return;
        }
        let mut g = Rng(9);
        for (m, n, k, bk) in [
            (1, 1, 1, 256),
            (3, 12, 1, 256),
            (3, 12, 2, 1),
            (4, 13, 5, 3),
            (32, 34, 64, 256),
            (32, 64, 32, 128),
            (7, 30, 300, 128),
            (2, 27, 384, 256),
            (5, 24, 33, 33),
        ] {
            let a: Vec<f32> = (0..m * k).map(|_| g.float()).collect();
            let at: Vec<f32> = (0..m * k).map(|i| a[i % m * k + i / m]).collect();
            let b: Vec<f32> = (0..k * n).map(|_| g.float()).collect();
            let mut bp = vec![0.0f32; n.div_ceil(12) * 12 * k];
            for kk in 0..k {
                for c in 0..n {
                    bp[c / 12 * 12 * k + kk * 12 + c % 12] = b[kk * n + c];
                }
            }
            let bias: Vec<f32> = (0..n).map(|_| g.float()).collect();
            for (alpha, bias) in [(1.0, None), (0.5, None), (-1.25, Some(&bias[..]))] {
                let combine = |d: &mut f32, v: f32, first: bool, c: usize| {
                    let base = if first {
                        bias.map_or(0.0, |b| b[c])
                    } else {
                        *d
                    };
                    *d = crate::ops::simd::exact_fma(v, alpha, base);
                };
                for fused in [true, false] {
                    if fused && !features().vfpv4 {
                        println!("vfma tiles SKIPPED");
                        continue;
                    }
                    let mut want = vec![1.0f32; m * n];
                    for r in 0..m {
                        for c in 0..n {
                            for kb in (0..k).step_by(bk) {
                                let mut s = 0.0f32;
                                for kk in kb..k.min(kb + bk) {
                                    let (x, y) = (a[r * k + kk], b[kk * n + c]);
                                    s = if fused {
                                        crate::ops::simd::exact_fma(x, y, s)
                                    } else {
                                        s + x * y
                                    };
                                }
                                combine(&mut want[r * n + c], s, kb == 0, c);
                            }
                        }
                    }
                    let identity = alpha == 1.0 && bias.is_none();
                    for (a, lda, trans) in [(&a, k, false), (&at, m, true)] {
                        let mut got = vec![2.0f32; m * n];
                        // SAFETY: NEON was detected above, VFPv4 when `fused`.
                        unsafe {
                            sgemm(
                                fused, a, lda, trans, &bp, &mut got, m, n, k, bk, identity, combine,
                            )
                        };
                        for (x, y) in want.iter().zip(&got) {
                            assert_eq!(x.to_bits(), y.to_bits(), "{m}x{n}x{k} fused {fused}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn unusual_block_scales_are_left_to_the_plain_code() {
        let pack =
            |s: f32| super::super::q4::pack_weights(8, 64, 32, &[1; 512], &[s; 16], &[0.0; 8]);
        for (s, ok) in [
            (0.01, true),
            (-0.01, true),
            (0.0, true),
            (2e-40, false),
            (1e-30, false),
            (1e30, false),
            (f32::NAN, false),
            (f32::INFINITY, false),
        ] {
            assert_eq!(b32_scales_ok(&pack(s), 8), ok, "{s}");
        }
        assert!(!b32_scales_ok(&[0; 100], 8) && !b32_scales_ok(&[0; 208], 9));
    }
}
