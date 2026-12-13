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
//! the general loop does. Here the general loop is instantiated for each count from 1 to 16 so
//! the compiler can unroll it.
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
fn denhalf(denshift: u32) -> i32 {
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

/// Runs the predictor: residuals `pc` become samples `out` (same length).
pub(crate) fn unpc_block(
    pc: &[i32],
    out: &mut [i32],
    coefs: &mut [i16],
    numactive: usize,
    chanbits: u32,
    denshift: u32,
) {
    let num = pc.len();
    debug_assert_eq!(out.len(), num);
    if num == 0 {
        return;
    }
    out[0] = pc[0];
    if numactive == 0 {
        out[1..].copy_from_slice(&pc[1..]);
        return;
    }
    if numactive == 31 {
        out.copy_from_slice(pc);
        integrate(out, chanbits);
        return;
    }
    let warm = numactive.min(num - 1);
    for j in 1..=warm {
        out[j] = sext(pc[j].wrapping_add(out[j - 1]), chanbits);
    }
    macro_rules! fixed {
        ($($n:literal)*) => {
            match numactive {
                $($n => {
                    let mut c = [0i16; $n];
                    c.copy_from_slice(&coefs[..$n]);
                    lpc::<$n>(pc, out, &mut c, chanbits, denshift);
                    coefs[..$n].copy_from_slice(&c);
                })*
                _ => lpc_any(pc, out, &mut coefs[..numactive], chanbits, denshift),
            }
        };
    }
    fixed!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16);
}

#[inline(always)]
fn lpc<const N: usize>(
    pc: &[i32],
    out: &mut [i32],
    coefs: &mut [i16; N],
    chanbits: u32,
    denshift: u32,
) {
    let num = pc.len();
    let lim = N + 1;
    let half = denhalf(denshift);
    for j in lim..num {
        let top = out[j - lim];
        // hist[k] = out[j - 1 - k]
        let mut hist = [0i32; N];
        for (k, h) in hist.iter_mut().enumerate() {
            *h = out[j - 1 - k];
        }
        let mut sum1 = 0i32;
        for k in 0..N {
            sum1 = sum1.wrapping_add((coefs[k] as i32).wrapping_mul(hist[k].wrapping_sub(top)));
        }
        let mut del = pc[j];
        let mut del0 = del;
        let sg = sign(del);
        del = del
            .wrapping_add(top)
            .wrapping_add(sum1.wrapping_add(half) >> denshift);
        out[j] = sext(del, chanbits);
        if sg > 0 {
            for k in (0..N).rev() {
                let dd = top.wrapping_sub(hist[k]);
                let sgn = sign(dd);
                coefs[k] = coefs[k].wrapping_sub(sgn as i16);
                del0 = del0
                    .wrapping_sub(((N - k) as i32).wrapping_mul(sgn.wrapping_mul(dd) >> denshift));
                if del0 <= 0 {
                    break;
                }
            }
        } else if sg < 0 {
            for k in (0..N).rev() {
                let dd = top.wrapping_sub(hist[k]);
                let sgn = sign(dd);
                coefs[k] = coefs[k].wrapping_add(sgn as i16);
                del0 = del0.wrapping_sub(
                    ((N - k) as i32).wrapping_mul((-sgn).wrapping_mul(dd) >> denshift),
                );
                if del0 >= 0 {
                    break;
                }
            }
        }
    }
}

fn lpc_any(pc: &[i32], out: &mut [i32], coefs: &mut [i16], chanbits: u32, denshift: u32) {
    let n = coefs.len();
    let num = pc.len();
    let lim = n + 1;
    let half = denhalf(denshift);
    for j in lim..num {
        let top = out[j - lim];
        let mut sum1 = 0i32;
        for k in 0..n {
            sum1 =
                sum1.wrapping_add((coefs[k] as i32).wrapping_mul(out[j - 1 - k].wrapping_sub(top)));
        }
        let mut del = pc[j];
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
        lpc_any(pc, &mut out, coefs, chanbits, den);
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
        for order in 1..=16usize {
            for bits in [16u32, 17, 24, 25, 32] {
                let pc: Vec<i32> = (0..500)
                    .map(|_| sext((rnd() as i32) >> (rnd() % 24) as u32, bits))
                    .collect();
                let mut c1: Vec<i16> = (0..order).map(|_| rnd() as i16 >> 4).collect();
                let mut c2 = c1.clone();
                let want = reference(&pc, &mut c1, bits, 9);
                let mut got = vec![0; pc.len()];
                unpc_block(&pc, &mut got, &mut c2, order, bits, 9);
                assert_eq!(got, want, "order {order}, {bits} bits");
                assert_eq!(c1, c2);
            }
        }
    }

    #[test]
    fn short_frames_and_special_orders() {
        // Frame shorter than the order: only first-order warm-up, nothing written past the end.
        let pc = [5, 1, -2];
        let mut out = [0; 3];
        unpc_block(&pc, &mut out, &mut [1; 8], 8, 16, 9);
        assert_eq!(out, [5, 6, 4]);
        // Order 31 is a pure integrator, whatever the coefficients.
        let mut out = [0; 3];
        unpc_block(&pc, &mut out, &mut [77; 31], 31, 16, 9);
        assert_eq!(out, [5, 6, 4]);
        // Order 0 copies.
        let mut out = [0; 3];
        unpc_block(&pc, &mut out, &mut [], 0, 16, 9);
        assert_eq!(out, pc);
        // Integration wraps at the channel width.
        let mut b = [32767, 1, 1];
        integrate(&mut b, 16);
        assert_eq!(b, [32767, -32768, -32767]);
        assert_eq!(sext(0x1_8000, 16), -32768);
        assert_eq!(sext(-1, 33), -1);
    }
}
