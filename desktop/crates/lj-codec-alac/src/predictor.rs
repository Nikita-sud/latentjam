// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from Apple Lossless Audio Codec sources (dp_dec.c, dplib.h), Copyright (c) 2001-2011
// Apple Inc., Apache License 2.0.

//! ALAC's adaptive linear predictor ("unpc_block"): a sign-LMS filter whose coefficients follow
//! the sign of each residual. All arithmetic wraps at 32 bits and coefficients at 16 bits, as in
//! Apple's C code on every real machine.
//!
//! Apple's code has hand-unrolled versions for 4 and 8 coefficients; they compute exactly what
//! the general loop does. Here orders 1 to 16 have a loop without branches for the streams
//! encoders write, instantiated for each so the compiler can unroll it (on aarch64 the `neon`
//! module's instead); anything else takes the general loop.
//!
//! Deviations, all for input no encoder writes: a `denshift` of 0 uses a rounding term of 0
//! (Apple's `1 << -1` is undefined); a channel of 32 or more bits is not truncated (Apple's shift
//! by `32 - chanbits` is undefined there); warm-up samples beyond the frame are not written (Apple
//! writes past its buffers when a frame is shorter than the predictor order).

/// Sign-extends the low `bits` bits of `v` (`bits` >= 32 leaves it as is).
#[inline(always)]
pub(crate) fn sext(v: i32, bits: u32) -> i32 {
    if bits >= 32 {
        v
    } else {
        let s = 32 - bits;
        v.wrapping_shl(s).wrapping_shr(s)
    }
}

/// Apple's `sign_of_int`.
#[inline(always)]
fn sign(v: i32) -> i32 {
    v.signum()
}

#[inline(always)]
pub(crate) fn denhalf(denshift: u32) -> i32 {
    if denshift == 0 {
        0
    } else {
        1i32.wrapping_shl(denshift - 1)
    }
}

/// First-order integration in place (`numactive == 31`): `buf[j] = sext(buf[j] + buf[j-1])`.
pub(crate) fn integrate(buf: &mut [i32], chanbits: u32) {
    if buf.is_empty() {
        return;
    }
    let mut prev = buf[0];
    for v in &mut buf[1..] {
        prev = sext(v.wrapping_add(prev), chanbits);
        *v = prev;
    }
}

/// Where the predictor gets its residuals. The long loops work on a copy, which stays in
/// registers.
pub(crate) trait Source: Copy {
    fn next(&mut self) -> i32;
}

/// Residuals that are there already; zeros after the last.
#[derive(Clone, Copy)]
pub(crate) struct Ready<'a>(pub &'a [i32]);

impl Source for Ready<'_> {
    #[inline(always)]
    fn next(&mut self) -> i32 {
        self.0.split_off_first().copied().unwrap_or(0)
    }
}

/// Runs the predictor: `out.len()` residuals, asked from `source` in order, become the samples
/// `out`.
pub(crate) fn unpc_block(
    source: &mut impl Source,
    out: &mut [i32],
    coefs: &mut [i16],
    numactive: usize,
    chanbits: u32,
    denshift: u32,
) {
    let num = out.len();
    if num == 0 {
        return;
    }
    if numactive == 0 {
        out.iter_mut().for_each(|v| *v = source.next());
        return;
    }
    if numactive == 31 {
        out.iter_mut().for_each(|v| *v = source.next());
        integrate(out, chanbits);
        return;
    }
    out[0] = source.next();
    let warm = numactive.min(num - 1);
    for j in 1..=warm {
        out[j] = sext(source.next().wrapping_add(out[j - 1]), chanbits);
    }
    let coefs = &mut coefs[..numactive];
    if numactive > 16 || !steady(out, coefs, chanbits, denshift) {
        lpc_any(source, out, coefs, chanbits, denshift);
        return;
    }
    #[cfg(target_arch = "aarch64")]
    {
        use crate::neon;
        // The vectors hold 4, 8 or 16 samples, all but the newest; the first samples have less
        // behind them.
        let vectors = match numactive {
            0..=5 => 1,
            6..=9 => 2,
            _ => 4,
        };
        let start = num.min(neon::start(vectors));
        lpc_any(source, &mut out[..start], coefs, chanbits, denshift);
        match vectors {
            1 => neon::lpc_steady::<1>(source, out, coefs, chanbits, denshift),
            2 => neon::lpc_steady::<2>(source, out, coefs, chanbits, denshift),
            _ => neon::lpc_steady::<4>(source, out, coefs, chanbits, denshift),
        }
    }
    #[cfg(not(target_arch = "aarch64"))]
    steady_order(source, out, coefs, chanbits, denshift);
}

/// [`lpc_steady`] for an order known only now.
#[cfg(any(test, not(target_arch = "aarch64")))]
fn steady_order(
    source: &mut impl Source,
    out: &mut [i32],
    coefs: &mut [i16],
    chanbits: u32,
    denshift: u32,
) {
    macro_rules! orders {
        ($($n:literal)*) => {
            match coefs.len() {
                $($n => {
                    if let Some(c) = coefs.first_chunk_mut::<$n>() {
                        lpc_steady(source, out, c, chanbits, denshift);
                    }
                })*
                _ => {}
            }
        };
    }
    orders!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16);
}

/// True when nothing in [`lpc_steady`] can pass its width. Sums of the adaptation stay below 31
/// bits: every sample has at most `chanbits` bits (the first ones, not yet cut to them,
/// included), so a difference is below 2^chanbits, and for order n the terms add up to at most
/// n (n + 1) / 2 times that, shifted down. Coefficients stay in 16 bits: each moves by at most
/// one per sample.
fn steady(out: &[i32], coefs: &[i16], chanbits: u32, denshift: u32) -> bool {
    if chanbits > 30 || denshift > 30 {
        return false;
    }
    let n = coefs.len();
    let most = ((1u64 << chanbits >> denshift) + 1) * (n * (n + 1) / 2) as u64;
    most < 1 << 31
        && out.iter().take(n + 1).all(|&v| sext(v, chanbits) == v)
        && coefs
            .iter()
            .all(|&c| c.unsigned_abs() as usize + out.len() <= i16::MAX as usize)
}

/// [`lpc_any`] for order `N` without its unpredictable branches.
///
/// The general loop adapts coefficients from the oldest sample on until the residual, less a
/// growing sum, is used up. Here the sum before every coefficient is formed first and says
/// whether that coefficient still moves. The terms are never negative (see [`steady`]), so the
/// sum only grows and "used up" stays so, as leaving the loop does. A negative residual is the
/// positive case mirrored: `(-d) >> s` is `-((d + 2^s - 1) >> s)`.
#[cfg(any(test, not(target_arch = "aarch64")))]
fn lpc_steady<const N: usize>(
    source: &mut impl Source,
    out: &mut [i32],
    coefs: &mut [i16; N],
    chanbits: u32,
    denshift: u32,
) {
    let mut residuals = *source;
    let half = denhalf(denshift) as i64;
    let mirror = (1i64 << denshift) - 1;
    let cut = 32 - chanbits;
    // Oldest first, as the samples lie.
    let mut c = coefs.map(i64::from);
    c.reverse();
    let mut newest = out.get(N).copied().unwrap_or(0) as i64;
    for j in N + 1..out.len() {
        // The base of the differences, the N samples after it, and the one to come.
        let Some((&mut top, rest)) = out.get_mut(j - N - 1..=j).and_then(|w| w.split_first_mut())
        else {
            return;
        };
        let (top, residual) = (top as i64, residuals.next() as i64);
        let mut d = [0i64; N];
        let mut sum = 0i64;
        for k in 0..N {
            // The newest sample is still in a register.
            let h = if k + 1 < N { rest[k] as i64 } else { newest };
            d[k] = h - top;
            sum += c[k] * d[k];
        }
        // The general loop's sum is this one's low 32 bits.
        let v = residual + top + ((sum + half) as i32 >> denshift) as i64;
        let v = (v as i32) << cut >> cut;
        rest[N] = v;
        newest = v as i64;
        let left = residual.abs();
        let negative = residual >> 63;
        let round = mirror & negative;
        let mut before = 0i64;
        for k in 0..N {
            // The sample lies above the base: the coefficient follows the residual's sign.
            let step = (((d[k] > 0) as i64 - (d[k] < 0) as i64) ^ negative) - negative;
            c[k] += if before < left { step } else { 0 };
            before += ((d[k].abs() + round) >> denshift) * (k as i64 + 1);
        }
    }
    c.reverse();
    *coefs = c.map(|c| c as i16);
    *source = residuals;
}

fn lpc_any(
    source: &mut impl Source,
    out: &mut [i32],
    coefs: &mut [i16],
    chanbits: u32,
    denshift: u32,
) {
    let n = coefs.len();
    let num = out.len();
    let lim = n + 1;
    let half = denhalf(denshift);
    for j in lim..num {
        let top = out[j - lim];
        let mut sum1 = 0i32;
        for k in 0..n {
            sum1 =
                sum1.wrapping_add((coefs[k] as i32).wrapping_mul(out[j - 1 - k].wrapping_sub(top)));
        }
        let mut del = source.next();
        let mut del0 = del;
        let sg = sign(del);
        del = del
            .wrapping_add(top)
            .wrapping_add(sum1.wrapping_add(half) >> denshift);
        out[j] = sext(del, chanbits);
        if sg > 0 {
            for k in (0..n).rev() {
                let dd = top.wrapping_sub(out[j - 1 - k]);
                let sgn = sign(dd);
                coefs[k] = coefs[k].wrapping_sub(sgn as i16);
                del0 = del0
                    .wrapping_sub(((n - k) as i32).wrapping_mul(sgn.wrapping_mul(dd) >> denshift));
                if del0 <= 0 {
                    break;
                }
            }
        } else if sg < 0 {
            for k in (0..n).rev() {
                let dd = top.wrapping_sub(out[j - 1 - k]);
                let sgn = sign(dd);
                coefs[k] = coefs[k].wrapping_add(sgn as i16);
                del0 = del0.wrapping_sub(
                    ((n - k) as i32).wrapping_mul((-sgn).wrapping_mul(dd) >> denshift),
                );
                if del0 >= 0 {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain transcription of Apple's general loop (no warm-up clamp needed for long input),
    /// to check that the instantiated versions match it.
    fn reference(pc: &[i32], coefs: &mut [i16], chanbits: u32, den: u32) -> Vec<i32> {
        let n = coefs.len();
        let mut out = vec![0i32; pc.len()];
        out[0] = pc[0];
        for j in 1..=n {
            out[j] = sext(pc[j].wrapping_add(out[j - 1]), chanbits);
        }
        lpc_any(&mut Ready(&pc[n + 1..]), &mut out, coefs, chanbits, den);
        out
    }

    #[test]
    fn fixed_orders_match_the_general_loop() {
        let mut seed = 99u64;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut fast = 0;
        for round in 0..40 {
            for order in 1..=16usize {
                for bits in [8u32, 16, 17, 24, 25, 32] {
                    let den = [9, 9, 9, 0, 1, 4, 15][(rnd() % 7) as usize];
                    let len = [500, 500, 17, order + 1, order + 2][(rnd() % 5) as usize];
                    let loud = [24, 8, 1][round % 3];
                    let pc: Vec<i32> = (0..len.max(order + 1))
                        .map(|i| {
                            let v = match rnd() % 9 {
                                0 => 0,
                                1 if round % 4 == 1 => i32::MIN,
                                2 if round % 4 == 1 => i32::MAX,
                                _ => (rnd() as i32) >> (rnd() % loud) as u32,
                            };
                            // The first sample is taken as it comes, however wide it is.
                            if i == 0 && round % 4 == 2 {
                                v
                            } else {
                                sext(v, bits)
                            }
                        })
                        .collect();
                    let near = [i16::MAX, i16::MIN, 0, 0][round % 4];
                    let mut c1: Vec<i16> = (0..order)
                        .map(|_| near.wrapping_add(rnd() as i16 >> [4, 14][round % 2]))
                        .collect();
                    let start = c1.clone();
                    let mut c2 = c1.clone();
                    let want = reference(&pc, &mut c1, bits, den);
                    let mut got = vec![0; pc.len()];
                    unpc_block(&mut Ready(&pc), &mut got, &mut c2, order, bits, den);
                    assert_eq!(got, want, "order {order}, {bits} bits, shift {den}");
                    assert_eq!(c1, c2, "order {order}, {bits} bits, shift {den}");
                    if steady(&want, &start, bits, den) {
                        // The loop of the other processors as well.
                        let mut got = want.clone();
                        got[order + 1..].fill(0);
                        let mut c3 = start.clone();
                        steady_order(&mut Ready(&pc[order + 1..]), &mut got, &mut c3, bits, den);
                        assert_eq!(got, want, "order {order}, {bits} bits, shift {den}");
                        assert_eq!(c1, c3, "order {order}, {bits} bits, shift {den}");
                    }
                    fast += steady(&want, &start, bits, den) as u32;
                }
            }
        }
        assert!(fast > 1000, "{fast}");
    }

    #[test]
    fn short_frames_and_special_orders() {
        // Frame shorter than the order: only first-order warm-up, nothing written past the end.
        let pc = [5, 1, -2];
        let mut out = [0; 3];
        unpc_block(&mut Ready(&pc), &mut out, &mut [1; 8], 8, 16, 9);
        assert_eq!(out, [5, 6, 4]);
        // Order 31 is a pure integrator, whatever the coefficients.
        let mut out = [0; 3];
        unpc_block(&mut Ready(&pc), &mut out, &mut [77; 31], 31, 16, 9);
        assert_eq!(out, [5, 6, 4]);
        // Order 0 copies.
        let mut out = [0; 3];
        unpc_block(&mut Ready(&pc), &mut out, &mut [], 0, 16, 9);
        assert_eq!(out, pc);
        // Integration wraps at the channel width.
        let mut b = [32767, 1, 1];
        integrate(&mut b, 16);
        assert_eq!(b, [32767, -32768, -32767]);
        assert_eq!(sext(0x1_8000, 16), -32768);
        assert_eq!(sext(-1, 33), -1);
    }
}
