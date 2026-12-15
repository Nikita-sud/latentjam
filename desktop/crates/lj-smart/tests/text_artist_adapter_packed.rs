// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of ArtistAdapterPackedTest.kt (core/smart androidHostTest, `smart.text`): the shipped
//! adapter keeps its CQ weights packed and forms each weight when it multiplies; its outputs must
//! be the eager decode's bit for bit. The reference below is that decode and forward pass, kept
//! as the Kotlin test keeps it. Reads the shipped asset from the repository.

// The reference keeps the Kotlin's index loops.
#![allow(clippy::needless_range_loop)]

mod text_support;

use lj_analysis::text::knowledge::half_to_float;
use lj_playback::random::KotlinRandom;
use lj_smart::text::adapter::gelu;
use lj_smart::text::ArtistAdapter;

struct EagerReference {
    width: usize,
    hidden: usize,
    w1: Vec<f32>,
    b1: Vec<f32>,
    w2: Vec<f32>,
    b2: Vec<f32>,
    rotation: usize,
}

fn rotate(values: &mut [f32], group: usize) {
    let scale = 1f32 / (group as f32).sqrt();
    let mut base = 0;
    while base < values.len() {
        let mut span = 1;
        while span < group {
            let mut start = base;
            while start < base + group {
                for k in start..start + span {
                    let a = values[k];
                    let b = values[k + span];
                    values[k] = a + b;
                    values[k + span] = a - b;
                }
                start += 2 * span;
            }
            span *= 2;
        }
        for v in &mut values[base..base + group] {
            *v *= scale;
        }
        base += group;
    }
}

impl EagerReference {
    fn descriptor(&self, text: &[f32]) -> Option<Vec<f32>> {
        if text.len() != self.width {
            return None;
        }
        let mut x = text.to_vec();
        if self.rotation > 0 {
            rotate(&mut x, self.rotation);
        }
        let mut h: Vec<f32> = (0..self.hidden)
            .map(|j| {
                let mut sum = self.b1[j];
                let row = j * self.width;
                for i in 0..self.width {
                    sum += self.w1[row + i] * x[i];
                }
                gelu(sum)
            })
            .collect();
        if self.rotation > 0 {
            rotate(&mut h, self.rotation);
        }
        let mut out: Vec<f32> = (0..self.width)
            .map(|i| {
                let mut sum = self.b2[i] + text[i];
                let row = i * self.hidden;
                for j in 0..self.hidden {
                    sum += self.w2[row + j] * h[j];
                }
                sum
            })
            .collect();
        let mut norm = 0f64;
        for &v in &out {
            norm += f64::from(v) * f64::from(v);
        }
        if norm <= 0.0 {
            return None;
        }
        let scale = (1.0 / norm.sqrt()) as f32;
        for v in &mut out {
            *v *= scale;
        }
        Some(out)
    }

    fn parse(bytes: &[u8]) -> Option<EagerReference> {
        let u8_at = |o: usize| usize::from(bytes[o]);
        let u16_at = |o: usize| u8_at(o) | (u8_at(o + 1) << 8);
        if u16_at(8) != 2 {
            return None;
        }
        let width = u16_at(12);
        let hidden = u16_at(14);
        let bits = u8_at(16);
        let group = u8_at(17);
        let level_count = u16_at(18);
        let mut offset = 20;
        let levels: Vec<f32> = (0..level_count)
            .map(|i| {
                let at = offset + i * 4;
                f32::from_bits((u16_at(at) | (u16_at(at + 2) << 16)) as u32)
            })
            .collect();
        offset += level_count * 4;
        let mut matrix = |rows: usize, inputs: usize| -> (Vec<f32>, Vec<f32>) {
            let code_bytes = (rows * inputs * bits).div_ceil(8);
            let groups = inputs / group;
            let end = offset + code_bytes + rows * groups * 2 + rows * 2;
            let codes_at = offset;
            let lengths_at = codes_at + code_bytes;
            let mut out = vec![0f32; rows * inputs];
            let mask = (1usize << bits) - 1;
            let per_byte = 8 / bits;
            let mut scaled = vec![0f32; level_count];
            for row in 0..rows {
                for g in 0..groups {
                    let length = half_to_float(u16_at(lengths_at + (row * groups + g) * 2) as u32);
                    for level in 0..level_count {
                        scaled[level] = levels[level] * length;
                    }
                    let mut at = codes_at + (row * inputs + g * group) / per_byte;
                    let mut k = row * inputs + g * group;
                    let stop = k + group;
                    while k < stop {
                        let mut byte = u8_at(at);
                        at += 1;
                        for _ in 0..per_byte {
                            out[k] = scaled[byte & mask];
                            k += 1;
                            byte >>= bits;
                        }
                    }
                }
            }
            let bias_at = lengths_at + rows * groups * 2;
            let bias = (0..rows)
                .map(|i| half_to_float(u16_at(bias_at + 2 * i) as u32))
                .collect();
            offset = end;
            (out, bias)
        };
        let (w1, b1) = matrix(hidden, width);
        let (w2, b2) = matrix(width, hidden);
        Some(EagerReference {
            width,
            hidden,
            w1,
            b1,
            w2,
            b2,
            rotation: group,
        })
    }
}

#[test]
fn packed_weights_give_the_eager_decodes_floats() {
    let bytes = text_support::repo_file("androidApp/src/main/assets/ml/artist_adapter.bin")
        .expect("the shipped adapter");
    let adapter = ArtistAdapter::parse(&bytes).expect("adapter");
    let reference = EagerReference::parse(&bytes).expect("reference");
    let mut random = KotlinRandom::new(20261020);
    for case in 0..200 {
        let mut x: Vec<f32> = (0..reference.width)
            .map(|_| random.next_float() - 0.5f32)
            .collect();
        let mut norm = 0f64;
        for &v in &x {
            norm += f64::from(v) * f64::from(v);
        }
        for v in &mut x {
            *v = (f64::from(*v) / norm.sqrt()) as f32;
        }
        let expected: Vec<u32> = reference
            .descriptor(&x)
            .expect("reference descriptor")
            .iter()
            .map(|v| v.to_bits())
            .collect();
        let actual: Vec<u32> = adapter
            .descriptor(&x)
            .expect("descriptor")
            .iter()
            .map(|v| v.to_bits())
            .collect();
        assert_eq!(expected, actual, "case {case}");
    }
}
