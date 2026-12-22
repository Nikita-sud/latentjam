// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Kotlin's default seeded `Random` (`kotlin.random.Random(seed)`, the XorWow generator), to the
//! bit, so a ported test feeds the same samples its Kotlin original fed.
//!
//! The playback rules themselves draw no random numbers; the tests of the equalizer and limiter
//! do, and a caller that shuffles can pass this (or any [`RandomSource`]) in.

/// Where a shuffle draws its numbers. Injected so tests and the app can fix the sequence.
pub trait RandomSource {
    /// A number in `0 until bound` (`bound > 0`), as Kotlin's `Random.nextInt(bound)`.
    fn next_int_below(&mut self, bound: i32) -> i32;
}

/// Kotlin's `XorWowRandom`.
#[derive(Clone, Debug)]
pub struct KotlinRandom {
    x: i32,
    y: i32,
    z: i32,
    w: i32,
    v: i32,
    addend: i32,
}

impl KotlinRandom {
    /// `Random(seed: Int)`.
    pub fn new(seed: i32) -> KotlinRandom {
        KotlinRandom::with_seeds(seed, seed >> 31)
    }

    /// `Random(seed: Long)`.
    pub fn from_long(seed: i64) -> KotlinRandom {
        KotlinRandom::with_seeds(seed as i32, (seed >> 32) as i32)
    }

    fn with_seeds(seed1: i32, seed2: i32) -> KotlinRandom {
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
    pub fn next_int(&mut self) -> i32 {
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

    /// `nextBits(bitCount)`. No bits are asked for where a range holds one number only: the JVM
    /// takes a shift by 32 for one by 0, and the mask then leaves 0.
    pub fn next_bits(&mut self, bit_count: i32) -> i32 {
        let value = self.next_int();
        ((value as u32).wrapping_shr((32 - bit_count) as u32) as i32) & ((-bit_count) >> 31)
    }

    /// `nextFloat()`: 24 random bits over 2^24.
    pub fn next_float(&mut self) -> f32 {
        self.next_bits(24) as f32 / (1 << 24) as f32
    }

    /// `nextDouble()`: 53 random bits over 2^53.
    pub fn next_double(&mut self) -> f64 {
        let hi = self.next_bits(26) as i64;
        let lo = self.next_bits(27) as i64;
        ((hi << 27) + lo) as f64 / (1_i64 << 53) as f64
    }

    /// `nextInt(from, until)`.
    pub fn next_int_in(&mut self, from: i32, until: i32) -> i32 {
        assert!(until > from, "Random range is empty: [{from}, {until}).");
        let n = until.wrapping_sub(from);
        if n > 0 || n == i32::MIN {
            let rnd = if (n as u32).is_power_of_two() {
                let bit_count = 31 - n.leading_zeros() as i32;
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

    /// `nextInt(until)`.
    pub fn next_int_until(&mut self, until: i32) -> i32 {
        self.next_int_in(0, until)
    }

    /// `nextLong()`: `nextInt().toLong().shl(32) + nextInt()` (`kotlin.random.Random.nextLong`).
    pub fn next_long(&mut self) -> i64 {
        let high = i64::from(self.next_int()) << 32;
        high.wrapping_add(i64::from(self.next_int()))
    }

    /// `nextLong(from, until)` (`kotlin.random.Random.nextLong`). Kotlin throws on an empty range;
    /// this returns `from` without drawing instead.
    pub fn next_long_in(&mut self, from: i64, until: i64) -> i64 {
        if until <= from {
            return from;
        }
        let n = until.wrapping_sub(from);
        if n > 0 {
            let rnd = if (n as u64).is_power_of_two() {
                let n_low = n as i32;
                let n_high = ((n as u64) >> 32) as i32;
                if n_low != 0 {
                    let bit_count = 31 - n_low.leading_zeros() as i32;
                    i64::from(self.next_bits(bit_count)) & 0xffff_ffff
                } else if n_high == 1 {
                    i64::from(self.next_int()) & 0xffff_ffff
                } else {
                    let bit_count = 31 - n_high.leading_zeros() as i32;
                    (i64::from(self.next_bits(bit_count)) << 32)
                        .wrapping_add(i64::from(self.next_int()) & 0xffff_ffff)
                }
            } else {
                loop {
                    let bits = ((self.next_long() as u64) >> 1) as i64;
                    let v = bits % n;
                    if bits.wrapping_sub(v).wrapping_add(n - 1) >= 0 {
                        break v;
                    }
                }
            };
            from.wrapping_add(rnd)
        } else {
            loop {
                let rnd = self.next_long();
                if (from..until).contains(&rnd) {
                    return rnd;
                }
            }
        }
    }

    /// `nextLong(until)`: `nextLong(0, until)`.
    pub fn next_long_until(&mut self, until: i64) -> i64 {
        self.next_long_in(0, until)
    }

    /// `nextBoolean()`: `nextBits(1) != 0`.
    pub fn next_boolean(&mut self) -> bool {
        self.next_bits(1) != 0
    }
}

impl RandomSource for KotlinRandom {
    fn next_int_below(&mut self, bound: i32) -> i32 {
        self.next_int_until(bound)
    }
}

/// Kotlin's `MutableList.shuffle(random)`: Fisher-Yates from the end.
pub fn shuffle<T>(items: &mut [T], random: &mut dyn RandomSource) {
    let mut i = items.len();
    while i > 1 {
        i -= 1;
        let j = random.next_int_below(i as i32 + 1) as usize;
        items.swap(i, j);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reference values printed by kotlin-stdlib 2.3.20 on the JVM.
    #[test]
    fn a_range_of_one_number_gives_it_and_takes_one_step() {
        let mut r = KotlinRandom::new(42);
        assert_eq!(r.next_int_in(0, 1), 0);
        assert_eq!(r.next_int_until(1), 0);
        // The two asked the generator once each, as Kotlin does.
        assert_eq!(r.next_int(), -408207414);
        assert_eq!(r.next_bits(0), 0);
    }

    #[test]
    fn the_sequence_is_kotlin_s() {
        let mut r = KotlinRandom::new(42);
        let ints: Vec<i32> = (0..4).map(|_| r.next_int()).collect();
        assert_eq!(ints, [972016666, 1740578880, -408207414, -112774692]);
        let floats: Vec<u32> = (0..3).map(|_| r.next_float().to_bits()).collect();
        assert_eq!(floats, [1049271522, 1041954472, 1064858121]);
        let doubles: Vec<u64> = (0..2).map(|_| r.next_double().to_bits()).collect();
        assert_eq!(doubles, [4606981215041881419, 4589271994568900736]);
        let ranged: Vec<i32> = (0..4).map(|_| r.next_int_until(7)).collect();
        assert_eq!(ranged, [2, 1, 1, 3]);
        assert_eq!(r.next_int_in(-5, 1_000_000), 601133);
        assert_eq!(r.next_int_in(-5, 1_000_000), 618574);
        assert_eq!(r.next_int_until(16), 1);
        let mut s = KotlinRandom::from_long(-3);
        assert_eq!([s.next_int(), s.next_int()], [-1851233331, -882399725]);
        assert_eq!(
            KotlinRandom::from_long((1 << 40) | 5).next_int(),
            -543465871
        );
    }
}
