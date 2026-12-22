// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The polyphase synthesis filterbank all three layers end with (ISO/IEC 11172-3 Annex A,
//! figure A.2): 32 subband samples in, 32 PCM samples out, with a 1024-value history. The
//! matrixing step is a 32-point DCT-II computed with Lee's even/odd split, in `f64`.

use std::sync::OnceLock;

use crate::pair::{zip, Lanes, Pair};

/// The synthesis window D[0..=256] of 11172-3 Table B.3, in units of 2^-16 (every entry of
/// the table is an integer multiple of 2^-16 given to nine decimals). The other half follows
/// from the window's symmetry, see [`window`]. Lines break where the sign pattern flips: the
/// prototype lowpass is D times (-1)^(i / 64), so a correct table is smooth across them once
/// that is undone (checked by `analysis_then_synthesis_reconstructs`).
const WINDOW_HALF: [i32; 257] = [
    0, -1, -1, -1, -1, -1, -1, -2, -2, -2, -2, -3, -3, -4, -4, -5, -5, -6, -7, -7, -8, -9, -10,
    -11, -13, -14, -16, -17, -19, -21, -24, -26, //
    -29, -31, -35, -38, -41, -45, -49, -53, -58, -63, -68, -73, -79, -85, -91, -97, -104, -111,
    -117, -125, -132, -139, -147, -154, -161, -169, -176, -183, -190, -196, -202, -208, //
    213, 218, 222, 225, 227, 228, 228, 227, 224, 221, 215, 208, 200, 189, 177, 163, 146, 127, 106,
    83, 57, 29, -2, -36, -72, -111, -153, -197, -244, -294, -347, -401, //
    -459, -519, -581, -645, -711, -779, -848, -919, -991, -1064, -1137, -1210, -1283, -1356, -1428,
    -1498, -1567, -1634, -1698, -1759, -1817, -1870, -1919, -1962, -2001, -2032, -2057, -2075,
    -2085, -2087, -2080, -2063, //
    2037, 2000, 1952, 1893, 1822, 1739, 1644, 1535, 1414, 1280, 1131, 970, 794, 605, 402, 185, -45,
    -288, -545, -814, -1095, -1388, -1692, -2006, -2330, -2663, -3004, -3351, -3705, -4063, -4425,
    -4788, //
    -5153, -5517, -5879, -6237, -6589, -6935, -7271, -7597, -7910, -8209, -8491, -8755, -8998,
    -9219, -9416, -9585, -9727, -9838, -9916, -9959, -9966, -9935, -9863, -9750, -9592, -9389,
    -9139, -8840, -8492, -8092, -7640, -7134, //
    6574, 5959, 5288, 4561, 3776, 2935, 2037, 1082, 70, -998, -2122, -3300, -4533, -5818, -7154,
    -8540, -9975, -11455, -12980, -14548, -16155, -17799, -19478, -21189, -22929, -24694, -26482,
    -28289, -30112, -31947, -33791, -35640, //
    -37489, -39336, -41176, -43006, -44821, -46617, -48390, -50137, -51853, -53534, -55178, -56778,
    -58333, -59838, -61289, -62684, -64019, -65290, -66494, -67629, -68692, -69679, -70590, -71420,
    -72169, -72835, -73415, -73908, -74313, -74630, -74856, -74992, 75038,
];

/// The full 512-entry window. The prototype filter is symmetric about entry 256; the table's
/// sign convention makes D[512 - i] = -D[i] except at multiples of 64, where the signs agree.
pub(crate) fn window() -> &'static [f64; 512] {
    static W: OnceLock<[f64; 512]> = OnceLock::new();
    W.get_or_init(|| {
        let mut d = [0f64; 512];
        for (i, &v) in WINDOW_HALF.iter().enumerate() {
            d[i] = v as f64 / 65536.0;
        }
        for i in 257..512 {
            let m = 512 - i;
            d[i] = if m % 64 == 0 { d[m] } else { -d[m] };
        }
        d
    })
}

/// Lee's factors 1 / (2 cos((2i + 1) pi / 2N)) for N = 32, 16, 8, 4, 2, stored back to back.
fn lee_factors() -> &'static [f64; 62] {
    static F: OnceLock<[f64; 62]> = OnceLock::new();
    F.get_or_init(|| {
        let mut f = [0f64; 62];
        let mut at = 0;
        let mut n = 32;
        while n >= 2 {
            for i in 0..n / 2 {
                let a = std::f64::consts::PI * (2 * i + 1) as f64 / (2 * n) as f64;
                f[at + i] = 0.5 / a.cos();
            }
            at += n / 2;
            n /= 2;
        }
        f
    })
}

/// One level of Lee's split: DCT-II of size `$n` from two of size `$h`, for two time slots at
/// once (each lane exactly the scalar arithmetic). `out[2k] = even[k]` and
/// `out[2k + 1] = odd[k] + odd[k + 1]`, where `odd` past its end is zero; `$at` is where the
/// level's factors start in [`lee_factors`].
macro_rules! dct2_level {
    ($name:ident, $half:ident, $n:literal, $h:literal, $at:literal) => {
        #[inline(always)]
        fn $name(x: &[Pair; $n], f: &[f64; 62]) -> [Pair; $n] {
            let mut even = [Pair::splat(0.0); $h];
            let mut odd = even;
            for i in 0..$h {
                let (a, b) = (x[i], x[$n - 1 - i]);
                let f = f[$at + i];
                even[i] = a.add(b);
                odd[i] = a.sub(b).mul(Pair::splat(f));
            }
            let even = $half(&even, f);
            let odd = $half(&odd, f);
            let mut out = [Pair::splat(0.0); $n];
            for k in 0..$h {
                out[2 * k] = even[k];
                out[2 * k + 1] = if k + 1 < $h {
                    odd[k].add(odd[k + 1])
                } else {
                    odd[k]
                };
            }
            out
        }
    };
}

#[inline(always)]
fn dct2_1(x: &[Pair; 1], _: &[f64; 62]) -> [Pair; 1] {
    *x
}

dct2_level!(dct2_2, dct2_1, 2, 1, 30);
dct2_level!(dct2_4, dct2_2, 4, 2, 28);
dct2_level!(dct2_8, dct2_4, 8, 4, 24);
dct2_level!(dct2_16, dct2_8, 16, 8, 16);
dct2_level!(dct2_32, dct2_16, 32, 16, 0);

/// Slots the history holds: the 15 older ones a sample still reaches back to, and room for two
/// granules before those are moved to the end again.
const ROWS: usize = 15 + 36;

/// The part of one slot's transform X the window reads. The flow chart's V vector is
/// V[i] = sum_k cos((16 + i)(2k + 1) pi / 64) s[k] = X[16 + i], extended past 31 with X[32] = 0,
/// X[64 - m] = -X[m] and X[m + 64] = -X[m]: 64 values, but only 32 different ones and their
/// negatives. The signs are in [`Factors`] instead: (-x) * d and x * (-d) are the same bits.
#[derive(Clone, Copy)]
struct Row {
    /// X[16 + j]: V[j], and V[32 - j] negated.
    upper: [f64; 16],
    /// X[16 - j]: V[32 + j] and V[64 - j], both negated. X[0] is in [`Synth::first`].
    lower: [f64; 16],
}

const SILENT: Row = Row {
    upper: [0.0; 16],
    lower: [0.0; 16],
};

/// The window in the order [`sums`] reads it.
struct Factors {
    /// Per half of the sixteen lanes j and per age of the slot: the factors of sample j and
    /// those of sample 32 - j, which are taken with the same values of X.
    lanes: [[[[f64; 8]; 2]; 16]; 2],
    /// The factors of sample 16 for the odd ages (for the even ones V is X[32] = 0).
    middle: [f64; 8],
}

fn factors() -> &'static Factors {
    static F: OnceLock<Factors> = OnceLock::new();
    F.get_or_init(|| {
        let d = window();
        let mut f = Factors {
            lanes: [[[[0.0; 8]; 2]; 16]; 2],
            middle: std::array::from_fn(|a| -d[64 * a + 48]),
        };
        for (half, ages) in f.lanes.iter_mut().enumerate() {
            for (age, [near, far]) in ages.iter_mut().enumerate() {
                let d = &d[32 * age..32 * age + 32];
                for i in 0..8 {
                    let j = half * 8 + i;
                    near[i] = if age % 2 == 0 { d[j] } else { -d[j] };
                    // There is no sample 32: its lane is computed and dropped.
                    far[i] = if j == 0 { 0.0 } else { -d[32 - j] };
                }
            }
        }
        f
    })
}

/// What a sum becomes: `f32`, or for the tests the sum itself.
trait Sample: Copy {
    const ZERO: Self;
    /// The lanes of `v` into the first places of `out`.
    fn put<L: Lanes>(v: L, out: &mut [Self]);
}

impl Sample for f32 {
    const ZERO: f32 = 0.0;
    #[inline(always)]
    fn put<L: Lanes>(v: L, out: &mut [f32]) {
        v.write_f32(out);
    }
}

/// The 32 samples the newest slot (`rows[0]`) completes. Each is the flow chart's sum of 16
/// products, taken in its order from the newest slot to the oldest, starting at +0; sixteen
/// samples are summed side by side. A sum that starts at +0 never becomes -0, so it does not
/// matter which sign a zero among the products has, nor whether it is added at all.
#[inline(always)]
fn sums<L: Lanes, T: Sample>(rows: &[Row; 16], first: &[f64; 16], f: &Factors, out: &mut [T; 32]) {
    // One place more, for the lane of the sample that is none.
    let mut samples = [T::ZERO; 33];
    let mut middle = Pair::splat(0.0);
    for (x, &d) in first.as_chunks::<2>().0.iter().zip(&f.middle) {
        middle = middle.add(Pair::read(x).mul(Pair::splat(d)));
    }
    // The second lane, the odd ages, is sample 16; the other one goes to the place of sample 17,
    // which comes later.
    T::put(middle.reversed(), &mut samples[16..]);
    for (half, ages) in f.lanes.iter().enumerate() {
        // As many as eight lanes take.
        let mut near = [L::splat(0.0); 4];
        let mut far = near;
        for (age, [near_f, far_f]) in ages.iter().enumerate() {
            let v = match age % 2 {
                0 => &rows[age].upper,
                _ => &rows[age].lower,
            };
            for i in 0..8 / L::N {
                let v = L::read(&v[half * 8 + i * L::N..]);
                near[i] = near[i].add(v.mul(L::read(&near_f[i * L::N..])));
                far[i] = far[i].add(v.mul(L::read(&far_f[i * L::N..])));
            }
        }
        for i in 0..8 / L::N {
            let j = half * 8 + i * L::N;
            T::put(near[i], &mut samples[j..]);
            T::put(far[i].reversed(), &mut samples[33 - L::N - j..]);
        }
    }
    out.copy_from_slice(&samples[..32]);
}

/// One channel's synthesis state.
#[derive(Clone)]
pub(crate) struct Synth {
    /// The transforms of the last slots: the newest at `off`, older ones after it.
    rows: Box<[Row; ROWS]>,
    /// X[0] of the same slots.
    first: [f64; ROWS],
    off: usize,
}

impl Default for Synth {
    fn default() -> Self {
        Synth {
            rows: Box::new([SILENT; ROWS]),
            first: [0.0; ROWS],
            off: ROWS - 15,
        }
    }
}

impl Synth {
    pub(crate) fn reset(&mut self) {
        self.rows.fill(SILENT);
        self.first.fill(0.0);
        self.off = ROWS - 15;
    }

    /// Two time slots of 32 subband samples each into 32 PCM samples each.
    pub(crate) fn run_pair(&mut self, s: [&[f64; 32]; 2], out: &mut [[f32; 32]; 2]) {
        self.run(out, |_| {
            std::array::from_fn(|k| Pair::read(&[s[0][k], s[1][k]]))
        });
    }

    /// A Layer III granule: `xr[sb * 18 + slot]` into 18 slots of 32 PCM samples.
    pub(crate) fn run_granule(&mut self, xr: &[f64; 576], out: &mut [[f32; 32]; 18]) {
        let subbands = xr.as_chunks::<18>().0;
        self.run(out, |t| {
            std::array::from_fn(|k| Pair::read(&subbands[k][2 * t..]))
        });
    }

    #[inline(always)]
    fn run(&mut self, out: &mut [[f32; 32]], slots: impl Fn(usize) -> [Pair; 32]) {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has AVX2, which is all the function asks for.
            unsafe { self.run_avx2(out, slots) };
            return;
        }
        self.run_with::<Pair, f32>(out, slots);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn run_avx2(&mut self, out: &mut [[f32; 32]], slots: impl Fn(usize) -> [Pair; 32]) {
        self.run_with::<crate::pair::Quad, f32>(out, slots);
    }

    /// Synthesis of `out.len()` slots, an even number up to 36: `slots(t)` gives the subband
    /// samples of slots 2t and 2t + 1.
    #[inline(always)]
    fn run_with<L: Lanes, T: Sample>(
        &mut self,
        out: &mut [[T; 32]],
        slots: impl Fn(usize) -> [Pair; 32],
    ) {
        let (lee, f) = (lee_factors(), factors());
        let n = out.len();
        if self.off < n {
            let kept = self.off..self.off + 15;
            self.rows.copy_within(kept.clone(), ROWS - 15);
            self.first.copy_within(kept, ROWS - 15);
            self.off = ROWS - 15;
        }
        self.off -= n;
        let (rows, first) = (&mut self.rows[self.off..], &mut self.first[self.off..]);
        for t in 0..n / 2 {
            let x = dct2_32(&slots(t), lee);
            // The newest slot goes first.
            let at = n - 2 - 2 * t;
            let [newer, older] = &mut rows.as_chunks_mut::<2>().0[at / 2];
            for j in (0..16).step_by(2) {
                let [a, b] = zip(x[16 + j], x[17 + j]);
                a.write(&mut older.upper[j..]);
                b.write(&mut newer.upper[j..]);
                let [a, b] = zip(x[16 - j], x[15 - j]);
                a.write(&mut older.lower[j..]);
                b.write(&mut newer.lower[j..]);
            }
            x[0].reversed().write(&mut first[at..]);
        }
        for ((out, rows), first) in out
            .iter_mut()
            .rev()
            .zip(rows.array_windows::<16>())
            .zip(first.array_windows::<16>())
        {
            sums::<L, T>(rows, first, f, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    impl Sample for f64 {
        const ZERO: f64 = 0.0;
        fn put<L: Lanes>(v: L, out: &mut [f64]) {
            v.write(out);
        }
    }

    /// The filterbank written plainly: one slot, one sample, one product at a time. What the
    /// lanes must repeat bit for bit.
    mod plain {
        use super::super::{lee_factors, window};

        /// Offset of size `n`'s factors in [`lee_factors`].
        fn factor_offset(n: usize) -> usize {
            match n {
                32 => 0,
                16 => 16,
                8 => 24,
                4 => 28,
                _ => 30,
            }
        }

        /// DCT-II: `out[k] = sum x[i] cos(pi (2i + 1) k / 2N)`, N a power of two up to 32.
        pub(crate) fn dct2(x: &[f64], out: &mut [f64]) {
            let n = x.len();
            if n == 1 {
                out[0] = x[0];
                return;
            }
            let h = n / 2;
            let f = &lee_factors()[factor_offset(n)..];
            let mut even = [0f64; 16];
            let mut odd = [0f64; 16];
            for i in 0..h {
                let a = x[i];
                let b = x[n - 1 - i];
                even[i] = a + b;
                odd[i] = (a - b) * f[i];
            }
            let mut ge = [0f64; 16];
            let mut go = [0f64; 16];
            dct2(&even[..h], &mut ge[..h]);
            dct2(&odd[..h], &mut go[..h]);
            for k in 0..h {
                out[2 * k] = ge[k];
                let next = if k + 1 < h { go[k + 1] } else { 0.0 };
                out[2 * k + 1] = go[k] + next;
            }
        }

        pub(crate) struct Synth {
            pub v: Vec<f64>,
            pub off: usize,
        }

        impl Synth {
            pub(crate) fn run(&mut self, s: &[f64; 32], out: &mut [f64]) {
                let mut x = [0f64; 32];
                dct2(s, &mut x);
                self.off = (self.off + 1024 - 64) % 1024;
                let off = self.off;
                // V[i] = sum_k cos((16 + i)(2k + 1) pi / 64) s[k] = X[16 + i], extended past 31 with
                // X[32] = 0, X[64 - m] = -X[m] and X[m + 64] = -X[m].
                let mut nv = [0f64; 64];
                nv[..16].copy_from_slice(&x[16..32]);
                nv[16] = 0.0;
                for i in 17..49 {
                    nv[i] = -x[48 - i];
                }
                for i in 49..64 {
                    nv[i] = -x[i - 48];
                }
                self.v[off..off + 64].copy_from_slice(&nv);
                self.v[off + 1024..off + 1088].copy_from_slice(&nv);
                let d = window();
                let v = &self.v[off..off + 1024];
                for (j, o) in out.iter_mut().enumerate().take(32) {
                    let mut acc = 0.0;
                    for a in 0..8 {
                        acc += v[128 * a + j] * d[64 * a + j];
                        acc += v[128 * a + 96 + j] * d[64 * a + 32 + j];
                    }
                    *o = acc;
                }
            }
        }
    }

    /// Random values with silence, denormals, large values and zeros of both signs mixed in.
    fn slot(seed: &mut u64, kind: u64) -> f64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        let v = (*seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5;
        match (kind, *seed % 7) {
            (0, _) => v,
            (1, 0..=4) => 0.0,
            (1, 5) => -0.0,
            (2, 0) => v * 1e300,
            (2, 1) => v * 1e-310,
            (2, 2) => v * 1e9,
            (3, _) => 0.0,
            _ => v * 1e-3,
        }
    }

    #[test]
    fn lanes_give_the_bits_of_the_plain_filterbank() {
        let mut seed = 0x0123_4567_89AB_CDEF_u64;
        let mut plain = plain::Synth {
            v: vec![0.0; 2048],
            off: 0,
        };
        let mut pairs = Synth::default();
        let mut granule = Synth::default();
        let mut plain_out = Synth::default();
        for round in 0..60 {
            let mut xr = [0f64; 576];
            for v in xr.iter_mut() {
                *v = slot(&mut seed, round % 5);
            }
            let slots: [[f64; 32]; 18] =
                std::array::from_fn(|t| std::array::from_fn(|sb| xr[sb * 18 + t]));
            let two = |t: usize| {
                std::array::from_fn(|k| Pair::read(&[slots[2 * t][k], slots[2 * t + 1][k]]))
            };
            // The sums before they become `f32`: every bit of them (two lanes, which is also what
            // runs where there is no AVX2).
            let mut got = [[0f64; 32]; 18];
            plain_out.run_with::<Pair, f64>(&mut got, two);
            // What the decoder calls (on x86-64 with AVX2, where there is AVX2).
            let mut samples = [[0f32; 32]; 18];
            granule.run_granule(&xr, &mut samples);
            for t in 0..18 {
                let mut want = [0f64; 32];
                plain.run(&slots[t], &mut want);
                for j in 0..32 {
                    assert_eq!(
                        want[j].to_bits(),
                        got[t][j].to_bits(),
                        "round {round} {t} {j}"
                    );
                    let want = (want[j] as f32).to_bits();
                    assert_eq!(want, samples[t][j].to_bits(), "round {round} {t} {j}");
                }
            }
            // Two slots at a time, as Layers I and II go.
            for (t, s) in slots.as_chunks::<2>().0.iter().enumerate() {
                let mut out = [[0f32; 32]; 2];
                pairs.run_pair([&s[0], &s[1]], &mut out);
                assert_eq!(out[0], samples[2 * t], "round {round} {t}");
                assert_eq!(out[1], samples[2 * t + 1], "round {round} {t}");
            }
        }
    }

    #[test]
    fn fast_dct_matches_definition() {
        for n in [1usize, 2, 4, 8, 16, 32] {
            let x: Vec<f64> = (0..n).map(|i| ((i * 7 + 3) % 11) as f64 - 5.0).collect();
            let mut out = vec![0.0; n];
            plain::dct2(&x, &mut out);
            for (k, &o) in out.iter().enumerate() {
                let want: f64 = (0..n)
                    .map(|i| x[i] * (PI * (2 * i + 1) as f64 * k as f64 / (2 * n) as f64).cos())
                    .sum();
                assert!((o - want).abs() < 1e-12, "n {n} k {k}: {o} vs {want}");
            }
        }
    }

    /// The synthesis written exactly as the standard's flow chart: shift V by 64, matrix with
    /// N[i][k], build U from V, window, sum.
    struct Direct {
        v: Vec<f64>,
    }
    impl Direct {
        fn run(&mut self, s: &[f64; 32]) -> [f64; 32] {
            self.v.copy_within(0..960, 64);
            for (i, v) in self.v.iter_mut().enumerate().take(64) {
                *v = (0..32)
                    .map(|k| ((16 + i) as f64 * (2 * k + 1) as f64 * PI / 64.0).cos() * s[k])
                    .sum();
            }
            let mut u = [0f64; 512];
            for i in 0..8 {
                for j in 0..32 {
                    u[i * 64 + j] = self.v[i * 128 + j];
                    u[i * 64 + 32 + j] = self.v[i * 128 + 96 + j];
                }
            }
            let d = window();
            let mut out = [0f64; 32];
            for (j, o) in out.iter_mut().enumerate() {
                *o = (0..16).map(|i| u[j + 32 * i] * d[j + 32 * i]).sum();
            }
            out
        }
    }

    #[test]
    fn matches_the_flow_chart() {
        let mut fast = Synth::default();
        let mut direct = Direct { v: vec![0.0; 1024] };
        let mut seed = 12345u64;
        for _ in 0..20 {
            let mut s = [[0f64; 32]; 2];
            for v in s.as_flattened_mut() {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                *v = ((seed >> 33) as f64 / (1u64 << 31) as f64) - 0.5;
            }
            let mut a = [[0f64; 32]; 2];
            let two = |_| std::array::from_fn(|k| Pair::read(&[s[0][k], s[1][k]]));
            fast.run_with::<Pair, f64>(&mut a, two);
            for (s, a) in s.iter().zip(&a) {
                let b = direct.run(s);
                for j in 0..32 {
                    assert!((a[j] - b[j]).abs() < 1e-12);
                }
            }
        }
    }

    #[test]
    fn window_shape() {
        let d = window();
        assert_eq!(d[0], 0.0);
        assert!((d[256] - 1.144989014).abs() < 5e-10);
        // The largest magnitude is the centre.
        let peak = d.iter().fold(0f64, |m, &x| m.max(x.abs()));
        assert_eq!(peak, d[256]);
        for i in 1..256 {
            assert_eq!(d[512 - i].abs(), d[i].abs());
        }
    }

    /// The analysis filterbank of 11172-3 Annex C (window C = D / 32) followed by this
    /// synthesis must give back the input, delayed by 481 samples, within the filterbank's
    /// design ripple. A wrong window entry or sign shows up here.
    #[test]
    fn analysis_then_synthesis_reconstructs() {
        let d = window();
        let mut x = vec![0f64; 512];
        let mut synth = plain::Synth {
            v: vec![0.0; 2048],
            off: 0,
        };
        let n = 32 * 400;
        let input: Vec<f64> = (0..n)
            .map(|t| {
                let t = t as f64;
                0.4 * (t * 0.031).sin() + 0.3 * (t * 0.91).sin() + 0.2 * (t * 2.7).cos()
            })
            .collect();
        let mut output = Vec::with_capacity(n);
        for block in input.chunks(32) {
            for i in (32..512).rev() {
                x[i] = x[i - 32];
            }
            for (i, &smp) in block.iter().enumerate() {
                x[31 - i] = smp;
            }
            let mut y = [0f64; 64];
            for (i, yv) in y.iter_mut().enumerate() {
                *yv = (0..8).map(|j| d[i + 64 * j] / 32.0 * x[i + 64 * j]).sum();
            }
            let mut s = [0f64; 32];
            for (k, sv) in s.iter_mut().enumerate() {
                *sv = (0..64)
                    .map(|i| ((2 * k + 1) as f64 * (i as f64 - 16.0) * PI / 64.0).cos() * y[i])
                    .sum();
            }
            let mut out = [0f64; 32];
            synth.run(&s, &mut out);
            output.extend_from_slice(&out);
        }
        let delay = 481;
        let mut worst = 0f64;
        for t in 2000..n - 1000 {
            worst = worst.max((output[t] - input[t - delay]).abs());
        }
        assert!(worst < 1e-4, "reconstruction error {worst}");
    }
}
