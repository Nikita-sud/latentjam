// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Test-only helpers shared by the ported Kotlin tests: Kotlin's seeded `Random` (`XorWowRandom`,
//! as `lj-playback`'s copy, which this dependency-free crate cannot use) and
//! `MapScaleReplay.hierarchicalFixture` (`core/smart/src/androidHostTest/.../cluster`).

use super::layout_progress::{no_progress, Control, LayoutProgress};

/// Kotlin's `XorWowRandom` (`kotlin.random.Random(seed)`).
#[derive(Clone, Debug)]
pub(crate) struct KotlinRandom {
    x: i32,
    y: i32,
    z: i32,
    w: i32,
    v: i32,
    addend: i32,
}

impl KotlinRandom {
    /// `Random(seed: Int)`.
    pub(crate) fn new(seed: i32) -> KotlinRandom {
        let (seed1, seed2) = (seed, seed >> 31);
        let mut random = KotlinRandom {
            x: seed1,
            y: seed2,
            z: 0,
            w: 0,
            v: !seed1,
            addend: (seed1 << 10) ^ ((seed2 as u32) >> 4) as i32,
        };
        for _ in 0..64 {
            random.next_int();
        }
        random
    }

    /// `nextInt()`.
    pub(crate) fn next_int(&mut self) -> i32 {
        let mut t = self.x;
        t ^= ((t as u32) >> 2) as i32;
        self.x = self.y;
        self.y = self.z;
        self.z = self.w;
        let v0 = self.v;
        self.w = v0;
        t = (t ^ (t << 1)) ^ v0 ^ (v0 << 4);
        self.v = t;
        self.addend = self.addend.wrapping_add(362437);
        t.wrapping_add(self.addend)
    }

    fn next_bits(&mut self, bit_count: i32) -> i32 {
        let value = self.next_int();
        (((value as u32) >> (32 - bit_count)) as i32) & ((-bit_count) >> 31)
    }

    /// `nextFloat()`.
    pub(crate) fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 / (1 << 24) as f32
    }

    /// `nextDouble()`.
    pub(crate) fn next_double(&mut self) -> f64 {
        let hi = self.next_bits(26) as i64;
        let lo = self.next_bits(27) as i64;
        ((hi << 27) + lo) as f64 / (1_i64 << 53) as f64
    }

    /// `nextLong()`: `nextInt().toLong().shl(32) + nextInt()`.
    pub(crate) fn next_long(&mut self) -> i64 {
        let high = i64::from(self.next_int()) << 32;
        high.wrapping_add(i64::from(self.next_int()))
    }

    /// `nextInt(until)` for `until > 0`.
    pub(crate) fn next_int_until(&mut self, n: i32) -> i32 {
        assert!(n > 0);
        if (n as u32).is_power_of_two() {
            self.next_bits(31 - n.leading_zeros() as i32)
        } else {
            loop {
                let bits = ((self.next_int() as u32) >> 1) as i32;
                let v = bits % n;
                if bits.wrapping_sub(v).wrapping_add(n - 1) >= 0 {
                    break v;
                }
            }
        }
    }
}

/// `MapScaleReplay.Fixture`.
pub(crate) struct Fixture {
    pub ids: Vec<String>,
    pub rows: Vec<f32>,
    pub dim: usize,
}

/// `MapScaleReplay.hierarchicalFixture`: 8 families of 6 styles each, Zipf-like style weights,
/// 15% scattered tracks, unit rows; ids `scale-<i>`. (The Kotlin's `cos` is the JVM's; this one
/// the platform's, so the rows can differ in the last bits: the tests built on it assert
/// behaviour, not bits.)
pub(crate) fn hierarchical_fixture(n: usize, seed: i32, dim: usize) -> Fixture {
    let mut random = KotlinRandom::new(seed);
    fn gaussian(random: &mut KotlinRandom) -> f32 {
        let mut u = random.next_double();
        while u <= 1e-12 {
            u = random.next_double();
        }
        ((-2.0 * super::fdlibm::log(u)).sqrt()
            * (2.0 * std::f64::consts::PI * random.next_double()).cos()) as f32
    }
    fn unit(mut v: Vec<f32>) -> Vec<f32> {
        let norm = v
            .iter()
            .map(|&x| f64::from(x) * f64::from(x))
            .sum::<f64>()
            .sqrt() as f32;
        for x in v.iter_mut() {
            *x /= norm;
        }
        v
    }
    let sqrt_dim = (dim as f32).sqrt();
    let families: Vec<Vec<f32>> = (0..8)
        .map(|_| unit((0..dim).map(|_| gaussian(&mut random)).collect()))
        .collect();
    let styles: Vec<Vec<f32>> = (0..48)
        .map(|style| {
            let family = &families[style / 6];
            unit(
                (0..dim)
                    .map(|i| family[i] + 0.9 * gaussian(&mut random) / sqrt_dim * 2.0)
                    .collect(),
            )
        })
        .collect();
    let weights: Vec<f64> = (0..48).map(|i| 1.0 / (1 + i % 12) as f64).collect();
    let total: f64 = weights.iter().sum();
    let mut rows = vec![0.0f32; n * dim];
    for i in 0..n {
        let scattered = random.next_double() < 0.15;
        let mut pick = random.next_double() * total;
        let mut style = 0;
        while pick > weights[style] {
            pick -= weights[style];
            style += 1;
        }
        let spread = if scattered {
            0.0
        } else {
            0.55 + 0.3 * (style % 4) as f32 / 3.0
        };
        let row: Vec<f32> = (0..dim)
            .map(|d| {
                let base = if scattered { 0.0 } else { styles[style][d] };
                base + (if scattered { 1.0 } else { spread }) * gaussian(&mut random) / sqrt_dim
                    * 2.0
            })
            .collect();
        rows[i * dim..(i + 1) * dim].copy_from_slice(&unit(row));
    }
    Fixture {
        ids: (0..n).map(|i| format!("scale-{i}")).collect(),
        rows,
        dim,
    }
}

/// A [`Control`] that is always active and reports nowhere.
pub(crate) fn with_control<R>(run: impl FnOnce(&mut Control) -> R) -> R {
    let mut active = || true;
    let mut progress = no_progress;
    let mut control = Control::new(&mut active, &mut progress);
    run(&mut control)
}

/// A [`Control`] over `is_active`, reporting nowhere.
pub(crate) fn with_active<R>(
    is_active: &mut dyn FnMut() -> bool,
    run: impl FnOnce(&mut Control) -> R,
) -> R {
    let mut progress = |_: LayoutProgress| {};
    let mut control = Control::new(is_active, &mut progress);
    run(&mut control)
}
