// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
//
// Derived from Signalsmith DSP 1.7.0 `filters.h` (BiquadStatic),
// Copyright (c) 2021 Geraint Luff / Signalsmith Audio Ltd.
// MIT License (see the crate README for the full notice).

//! The biquad the equalizer is built from: a port of Signalsmith's `BiquadStatic<double>` for the
//! two designs the equalizer uses (peak and low shelf, Q form, dB gain), with the same operation
//! order so the coefficients and the output are the C++'s to the bit.
//!
//! Ported: `FreqSpec` (incl. the one-sided Q compensation), `configure` for peak and low shelf in
//! the `bilinear` / `cookbook` / `oneSided` designs, `peakDbQ`, `lowShelfDbQ`, `operator()`,
//! `reset`, `copyFrom`, `responseDb`. Not ported (unused by the app): the other filter types, the
//! octave-bandwidth forms and the `vicanek` design.

use std::f64::consts::PI;

/// How the bandwidth is warped near Nyquist (Signalsmith's `BiquadDesign`, minus `vicanek`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BiquadDesign {
    /// Bilinear transform, adjusting for centre frequency but not bandwidth.
    Bilinear,
    /// RBJ's Audio EQ Cookbook (the scaled frequency is also capped at 0.45).
    Cookbook,
    /// Bilinear, with the bandwidth adjusted to keep the lower band edge.
    OneSided,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    LowShelf,
    Peak,
}

struct FreqSpec {
    scaled_freq: f64,
    sin_w0: f64,
    cos_w0: f64,
    inv_2q: f64,
}

impl FreqSpec {
    fn new(freq: f64, design: BiquadDesign) -> Self {
        // std::max(1e-6, std::min(0.4999, freq)): NaN propagates as in the C++ (min/max keep the
        // first argument unless the comparison holds).
        let mut scaled_freq = cpp_max(1e-6, cpp_min(0.4999, freq));
        if design == BiquadDesign::Cookbook {
            scaled_freq = cpp_min(0.45, scaled_freq);
        }
        let w0 = 2.0 * PI * scaled_freq;
        FreqSpec {
            scaled_freq,
            sin_w0: w0.sin(),
            cos_w0: w0.cos(),
            inv_2q: 0.0,
        }
    }

    fn one_sided_comp_q(&mut self) {
        let f1_factor = (self.inv_2q * self.inv_2q + 1.0).sqrt() - self.inv_2q;
        let ct_f1 = (PI * self.scaled_freq * f1_factor).tan();
        let inv_ct_f0 = (1.0 + self.cos_w0) / self.sin_w0;
        let ct_f1_factor = ct_f1 * inv_ct_f0;
        self.inv_2q = 0.5 / ct_f1_factor - 0.5 * ct_f1_factor;
    }

    fn q_spec(scaled_freq: f64, q: f64, design: BiquadDesign) -> Self {
        let mut spec = FreqSpec::new(scaled_freq, design);
        spec.inv_2q = 0.5 / q;
        if design == BiquadDesign::OneSided {
            spec.one_sided_comp_q();
        }
        spec
    }
}

/// `std::min(a, b)`: `b < a ? b : a`.
#[inline(always)]
pub(crate) fn cpp_min(a: f64, b: f64) -> f64 {
    if b < a {
        b
    } else {
        a
    }
}

/// `std::max(a, b)`: `a < b ? b : a`.
#[inline(always)]
pub(crate) fn cpp_max(a: f64, b: f64) -> f64 {
    if a < b {
        b
    } else {
        a
    }
}

/// A direct-form-I biquad in `f64` (Signalsmith `BiquadStatic<double>`). The default is the
/// identity filter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Biquad {
    a1: f64,
    a2: f64,
    b0: f64,
    b1: f64,
    b2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
    /// Operands at least this large (or zero) cannot make any product or sum of `process`
    /// subnormal, so flush-to-zero cannot change it; below, `process` flushes every operation.
    tiny: f64,
}

/// `f64::MIN_POSITIVE * 2^54 / (smallest nonzero |coefficient|)`: every product of an operand of
/// at least this size with a coefficient is >= MIN_POSITIVE * 2^54, so every partial sum is a
/// multiple of >= 4 * MIN_POSITIVE: zero or normal.
fn tiny_threshold(c: [f64; 5]) -> f64 {
    let smallest = c
        .iter()
        .map(|v| v.abs())
        .filter(|v| *v > 0.0)
        .fold(f64::INFINITY, f64::min);
    if smallest.is_finite() {
        f64::MIN_POSITIVE * (1u64 << 54) as f64 / smallest
    } else {
        0.0
    }
}

/// One operation's result under flush-to-zero.
#[inline(always)]
fn fz(x: f64) -> f64 {
    crate::ftz::flush64(x)
}

impl Default for Biquad {
    fn default() -> Self {
        Biquad {
            a1: 0.0,
            a2: 0.0,
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
            tiny: tiny_threshold([1.0, 0.0, 0.0, 0.0, 0.0]),
        }
    }
}

impl Biquad {
    /// Normalised coefficients `[b0, b1, b2, a1, a2]` (a0 = 1).
    pub fn coefficients(&self) -> [f64; 5] {
        [self.b0, self.b1, self.b2, self.a1, self.a2]
    }

    /// Builds a filter from normalised coefficients `[b0, b1, b2, a1, a2]`, state cleared.
    pub fn from_coefficients(c: [f64; 5]) -> Self {
        Biquad {
            b0: c[0],
            b1: c[1],
            b2: c[2],
            a1: c[3],
            a2: c[4],
            tiny: tiny_threshold(c),
            ..Biquad::default()
        }
    }

    /// `pow(10, db*0.025)`: the square root of the linear gain.
    fn db_to_sqrt_gain(db: f64) -> f64 {
        10f64.powf(db * 0.025)
    }

    fn configure(&mut self, kind: Kind, calc: FreqSpec, sqrt_gain: f64) -> &mut Self {
        let alpha = calc.sin_w0 * calc.inv_2q;
        let a = sqrt_gain;
        let sqrt_a2alpha = 2.0 * a.sqrt() * alpha;
        let cos_w0 = calc.cos_w0;
        let a0;
        match kind {
            Kind::LowShelf => {
                self.b0 = a * ((a + 1.0) - (a - 1.0) * cos_w0 + sqrt_a2alpha);
                self.b2 = a * ((a + 1.0) - (a - 1.0) * cos_w0 - sqrt_a2alpha);
                self.b1 = 2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0);
                a0 = (a + 1.0) + (a - 1.0) * cos_w0 + sqrt_a2alpha;
                self.a2 = (a + 1.0) + (a - 1.0) * cos_w0 - sqrt_a2alpha;
                self.a1 = -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0);
            }
            Kind::Peak => {
                self.b0 = 1.0 + alpha * a;
                self.b1 = -2.0 * cos_w0;
                self.b2 = 1.0 - alpha * a;
                a0 = 1.0 + alpha / a;
                self.a1 = self.b1;
                self.a2 = 1.0 - alpha / a;
            }
        }
        let inv_a0 = 1.0 / a0;
        self.b0 *= inv_a0;
        self.b1 *= inv_a0;
        self.b2 *= inv_a0;
        self.a1 *= inv_a0;
        self.a2 *= inv_a0;
        self.tiny = tiny_threshold(self.coefficients());
        self
    }

    /// Peak (bell) filter: `scaled_freq` = Hz / sample rate, gain in dB, Q (`peakDbQ`).
    pub fn peak_db_q(
        &mut self,
        scaled_freq: f64,
        db: f64,
        q: f64,
        design: BiquadDesign,
    ) -> &mut Self {
        self.configure(
            Kind::Peak,
            FreqSpec::q_spec(scaled_freq, q, design),
            Self::db_to_sqrt_gain(db),
        )
    }

    /// Low shelf: `scaled_freq` = Hz / sample rate, gain in dB, Q (`lowShelfDbQ`).
    pub fn low_shelf_db_q(
        &mut self,
        scaled_freq: f64,
        db: f64,
        q: f64,
        design: BiquadDesign,
    ) -> &mut Self {
        self.configure(
            Kind::LowShelf,
            FreqSpec::q_spec(scaled_freq, q, design),
            Self::db_to_sqrt_gain(db),
        )
    }

    /// One sample through the filter (`operator()`), same operation order as the C++.
    #[inline(always)]
    pub fn process(&mut self, x0: f64) -> f64 {
        let t = self.tiny;
        let big = |v: f64| v == 0.0 || v.abs() >= t;
        let y0 = if big(x0) && big(self.x1) && big(self.x2) && big(self.y1) && big(self.y2) {
            x0 * self.b0 + self.x1 * self.b1 + self.x2 * self.b2
                - self.y1 * self.a1
                - self.y2 * self.a2
        } else {
            // The C++ runs under flush-to-zero: every subnormal result becomes a signed zero.
            let mut s = fz(fz(x0 * self.b0) + fz(self.x1 * self.b1));
            s = fz(s + fz(self.x2 * self.b2));
            s = fz(s - fz(self.y1 * self.a1));
            fz(s - fz(self.y2 * self.a2))
        };
        self.y2 = self.y1;
        self.y1 = y0;
        self.x2 = self.x1;
        self.x1 = x0;
        y0
    }

    /// Clears the state, keeps the coefficients.
    pub fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
    }

    /// Takes the other filter's coefficients, keeps this one's state (`copyFrom`).
    pub fn copy_from(&mut self, other: &Biquad) {
        self.b0 = other.b0;
        self.b1 = other.b1;
        self.b2 = other.b2;
        self.a1 = other.a1;
        self.a2 = other.a2;
        self.tiny = other.tiny;
    }

    /// Magnitude response in dB at `scaled_freq` = Hz / sample rate (`responseDb`), evaluated as
    /// the C++'s `std::complex<double>` arithmetic does.
    pub fn response_db(&self, scaled_freq: f64) -> f64 {
        let w = scaled_freq * (2.0 * PI);
        let (re, im) = (w.cos(), -w.sin());
        let (re2, im2) = (re * re - im * im, re * im + im * re);
        let n_re = self.b0 + re * self.b1 + re2 * self.b2;
        let n_im = im * self.b1 + im2 * self.b2;
        let d_re = 1.0 + re * self.a1 + re2 * self.a2;
        let d_im = im * self.a1 + im2 * self.a2;
        let energy = (n_re * n_re + n_im * n_im) / (d_re * d_re + d_im * d_im);
        10.0 * energy.log10()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    /// RBJ cookbook peak, written independently from the formulas.
    fn rbj_peak(f: f64, fs: f64, db: f64, q: f64) -> [f64; 5] {
        let a = 10f64.powf(db / 40.0);
        let w0 = 2.0 * PI * f / fs;
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha / a;
        [
            (1.0 + alpha * a) / a0,
            -2.0 * w0.cos() / a0,
            (1.0 - alpha * a) / a0,
            -2.0 * w0.cos() / a0,
            (1.0 - alpha / a) / a0,
        ]
    }

    /// RBJ cookbook low shelf.
    fn rbj_low_shelf(f: f64, fs: f64, db: f64, q: f64) -> [f64; 5] {
        let a = 10f64.powf(db / 40.0);
        let w0 = 2.0 * PI * f / fs;
        let (c, s) = (w0.cos(), w0.sin());
        let alpha = s / (2.0 * q);
        let k = 2.0 * a.sqrt() * alpha;
        let a0 = (a + 1.0) + (a - 1.0) * c + k;
        [
            a * ((a + 1.0) - (a - 1.0) * c + k) / a0,
            2.0 * a * ((a - 1.0) - (a + 1.0) * c) / a0,
            a * ((a + 1.0) - (a - 1.0) * c - k) / a0,
            -2.0 * ((a - 1.0) + (a + 1.0) * c) / a0,
            ((a + 1.0) + (a - 1.0) * c - k) / a0,
        ]
    }

    #[test]
    fn default_is_identity() {
        let mut f = Biquad::default();
        for x in [0.0, 1.0, -0.5, 3.25] {
            assert_eq!(f.process(x), x);
        }
        assert_eq!(f.response_db(0.1), 0.0);
    }

    #[test]
    fn coefficients_match_closed_form() {
        for &(f, fs, db, q) in &[
            (31.0, 44100.0, 12.0, 1.4),
            (1000.0, 48000.0, -15.0, 1.4),
            (16000.0, 48000.0, 7.5, 1.4),
            (250.0, 8000.0, 3.0, 0.7),
        ] {
            let mut p = Biquad::default();
            p.peak_db_q(f / fs, db, q, BiquadDesign::Cookbook);
            let want = rbj_peak(f, fs, db, q);
            for (got, want) in p.coefficients().iter().zip(want) {
                assert!(close(*got, want, 1e-12), "{got} vs {want}");
            }
            let mut s = Biquad::default();
            s.low_shelf_db_q(f / fs, db, 0.5f64.sqrt(), BiquadDesign::Cookbook);
            let want = rbj_low_shelf(f, fs, db, 0.5f64.sqrt());
            for (got, want) in s.coefficients().iter().zip(want) {
                assert!(close(*got, want, 1e-12), "{got} vs {want}");
            }
        }
    }

    #[test]
    fn cookbook_caps_the_frequency() {
        let mut a = Biquad::default();
        let mut b = Biquad::default();
        a.peak_db_q(0.49, 6.0, 1.4, BiquadDesign::Cookbook);
        b.peak_db_q(0.45, 6.0, 1.4, BiquadDesign::Cookbook);
        assert_eq!(a.coefficients(), b.coefficients());
        let mut c = Biquad::default();
        c.peak_db_q(0.0, 6.0, 1.4, BiquadDesign::Bilinear);
        let mut d = Biquad::default();
        d.peak_db_q(1e-6, 6.0, 1.4, BiquadDesign::Bilinear);
        assert_eq!(c.coefficients(), d.coefficients());
    }

    /// Measures the gain at `freq` with a sine through the filter (after it settles).
    fn sine_gain_db(filter: &Biquad, freq: f64, fs: f64) -> f64 {
        let mut f = *filter;
        f.reset();
        let n = (fs * 2.0) as usize;
        let (mut e_in, mut e_out) = (0.0, 0.0);
        for i in 0..n {
            let x = (2.0 * PI * freq * i as f64 / fs).sin();
            let y = f.process(x);
            if i > n / 2 {
                e_in += x * x;
                e_out += y * y;
            }
        }
        10.0 * (e_out / e_in).log10()
    }

    #[test]
    fn sine_response_matches_response_db() {
        let fs = 48000.0;
        let mut p = Biquad::default();
        p.peak_db_q(1000.0 / fs, 9.0, 1.4, BiquadDesign::Cookbook);
        assert!(close(sine_gain_db(&p, 1000.0, fs), 9.0, 0.01));
        assert!(close(p.response_db(1000.0 / fs), 9.0, 1e-9));
        for freq in [100.0, 700.0, 1400.0, 5000.0] {
            assert!(close(
                sine_gain_db(&p, freq, fs),
                p.response_db(freq / fs),
                0.02
            ));
        }
        let mut s = Biquad::default();
        s.low_shelf_db_q(100.0 / fs, 9.0, 0.5f64.sqrt(), BiquadDesign::Cookbook);
        assert!(close(sine_gain_db(&s, 20.0, fs), 9.0, 0.1));
        assert!(close(sine_gain_db(&s, 5000.0, fs), 0.0, 0.01));
        assert!(close(s.response_db(100.0 / fs), 4.5, 0.01)); // shelf midpoint: half the gain
        for freq in [30.0, 100.0, 300.0] {
            assert!(close(
                sine_gain_db(&s, freq, fs),
                s.response_db(freq / fs),
                0.02
            ));
        }
    }

    #[test]
    fn impulse_response_matches_difference_equation() {
        let mut p = Biquad::default();
        p.peak_db_q(0.02, -6.0, 1.4, BiquadDesign::Cookbook);
        let [b0, b1, b2, a1, a2] = p.coefficients();
        let mut f = p;
        let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
        let mut energy = 0.0;
        for i in 0..2000 {
            let x0 = if i == 0 { 1.0 } else { 0.0 };
            let want = x0 * b0 + x1 * b1 + x2 * b2 - y1 * a1 - y2 * a2;
            let got = f.process(x0);
            assert_eq!(got.to_bits(), want.to_bits());
            energy += got * got;
            (x2, x1, y2, y1) = (x1, x0, y1, want);
        }
        assert!(energy.is_finite() && energy > 0.1);
        assert!(f.process(0.0).abs() < 1e-6, "a stable decaying tail");
    }

    #[test]
    fn one_sided_keeps_lower_edge_wider_near_nyquist() {
        let mut a = Biquad::default();
        let mut b = Biquad::default();
        a.peak_db_q(0.4, 6.0, 1.4, BiquadDesign::OneSided);
        b.peak_db_q(0.4, 6.0, 1.4, BiquadDesign::Bilinear);
        assert_ne!(a.coefficients(), b.coefficients());
        assert!(close(a.response_db(0.4), 6.0, 1e-9));
    }
}
