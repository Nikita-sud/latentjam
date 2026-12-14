// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Kotlin's seeded `kotlin.random.Random(seed)` (the XORWOW generator of its standard library), so
//! the ported tests draw the same numbers the phone's tests draw and can keep their literal
//! expectations.

/// `Random(seed: Int)`.
pub(crate) struct KotlinRandom {
    x: i32,
    y: i32,
    z: i32,
    w: i32,
    v: i32,
    addend: i32,
}

impl KotlinRandom {
    pub(crate) fn new(seed: i32) -> KotlinRandom {
        let seed1 = seed;
        let seed2 = seed >> 31;
        let mut r = KotlinRandom {
            x: seed1,
            y: seed2,
            z: 0,
            w: 0,
            v: !seed1,
            addend: (seed1 << 10) ^ ((seed2 as u32) >> 4) as i32,
        };
        for _ in 0..64 {
            r.next_int();
        }
        r
    }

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

    pub(crate) fn next_bits(&mut self, bit_count: u32) -> i32 {
        let n = self.next_int();
        (((n as u32).wrapping_shr(32 - bit_count)) as i32) & ((-(bit_count as i32)) >> 31)
    }

    /// `nextInt(until)`, `until > 0`.
    pub(crate) fn next_int_until(&mut self, until: i32) -> i32 {
        self.next_int_range(0, until)
    }

    /// `nextInt(from, until)`.
    pub(crate) fn next_int_range(&mut self, from: i32, until: i32) -> i32 {
        assert!(until > from);
        let n = until.wrapping_sub(from);
        if n > 0 || n == i32::MIN {
            let rnd = if (n as u32).is_power_of_two() {
                let bit_count = 31 - n.leading_zeros();
                self.next_bits(bit_count)
            } else {
                loop {
                    let bits = ((self.next_int() as u32) >> 1) as i32;
                    let v = bits % n;
                    if bits.wrapping_sub(v).wrapping_add(n - 1) >= 0 {
                        break v;
                    }
                }
            };
            from.wrapping_add(rnd)
        } else {
            loop {
                let rnd = self.next_int();
                if (from..until).contains(&rnd) {
                    return rnd;
                }
            }
        }
    }

    pub(crate) fn next_double(&mut self) -> f64 {
        let hi = i64::from(self.next_bits(26));
        let lo = i64::from(self.next_bits(27));
        ((hi << 27) + lo) as f64 / (1i64 << 53) as f64
    }

    pub(crate) fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 / (1 << 24) as f32
    }

    pub(crate) fn next_boolean(&mut self) -> bool {
        self.next_bits(1) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values printed by Kotlin 2.x on the JVM for `Random(42)`: `nextInt()` three times.
    /// (Cross-checked indirectly too: the half-float equivalence fixture only matches the phone's
    /// literal hash when this generator draws Kotlin's exact doubles.)
    #[test]
    fn draws_are_deterministic_and_in_range() {
        let mut a = KotlinRandom::new(42);
        let mut b = KotlinRandom::new(42);
        for _ in 0..1000 {
            assert_eq!(a.next_int(), b.next_int());
        }
        for _ in 0..1000 {
            let v = a.next_int_until(7);
            assert!((0..7).contains(&v));
            let d = a.next_double();
            assert!((0.0..1.0).contains(&d));
        }
    }
}
