// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `ArtistAdapter.kt` (`core/smart/.../text/ArtistAdapter.kt`): the knowledge-pack descriptor
//! guessed from a track's trusted-text vector, `normalize(x + W2 · gelu(W1 · x + b1) + b2)`, for
//! artists the pack does not cover. Both file versions: 1 (dense fp16) and 2 (CQ codes over a
//! Walsh-Hadamard rotation).
//!
//! Written here as golden test support so descriptors can be rebuilt for the journey check; it
//! should move next to `lj_analysis::text::ArtistKnowledge` (the descriptor glue lives there).

use lj_analysis::text::knowledge::half_to_float;

const MAGIC: &[u8; 8] = b"LJADPT1\0";
const VERSION: u32 = 1;
const VERSION_CQ: u32 = 2;
const HEADER_SIZE: usize = 16;
const SQRT_2_OVER_PI: f32 = 0.797_884_6;

/// A weight matrix `[rows, inputs]`.
#[derive(Debug, Clone)]
enum Weights {
    /// `DenseWeights`.
    Dense { w: Vec<f32>, inputs: usize },
    /// `PackedWeights`: CQ codes as stored.
    Packed {
        inputs: usize,
        bits: usize,
        group: usize,
        levels: Vec<f32>,
        codes: Vec<u8>,
        lengths: Vec<f32>,
    },
}

impl Weights {
    /// `accumulate(row, x, start)`: `start + Σ w[row][i] · x[i]`, `i` ascending, in float.
    fn accumulate(&self, row: usize, x: &[f32], start: f32) -> f32 {
        match self {
            Weights::Dense { w, inputs } => {
                let mut sum = start;
                let base = row * inputs;
                for i in 0..*inputs {
                    sum += w[base + i] * x[i];
                }
                sum
            }
            Weights::Packed {
                inputs,
                bits,
                group,
                levels,
                codes,
                lengths,
            } => {
                let groups = inputs / group;
                let per_byte = 8 / bits;
                let mask = (1usize << bits) - 1;
                let mut sum = start;
                let mut scaled = vec![0f32; levels.len()];
                for g in 0..groups {
                    let length = lengths[row * groups + g];
                    for (s, l) in scaled.iter_mut().zip(levels) {
                        *s = l * length;
                    }
                    let k = row * inputs + g * group;
                    let mut i = g * group;
                    let stop = i + group;
                    if *bits == 4 {
                        let mut at = k / 2;
                        while i < stop {
                            let byte = codes[at] as usize;
                            at += 1;
                            sum += scaled[byte & 15] * x[i];
                            i += 1;
                            sum += scaled[(byte >> 4) & 15] * x[i];
                            i += 1;
                        }
                    } else {
                        let mut at = k / per_byte;
                        while i < stop {
                            let mut byte = codes[at] as usize;
                            at += 1;
                            for _ in 0..per_byte {
                                sum += scaled[byte & mask] * x[i];
                                i += 1;
                                byte >>= bits;
                            }
                        }
                    }
                }
                sum
            }
        }
    }
}

/// `class ArtistAdapter`.
#[derive(Debug, Clone)]
pub struct ArtistAdapter {
    /// `width`: the text vector's width.
    pub width: usize,
    hidden: usize,
    w1: Weights,
    b1: Vec<f32>,
    w2: Weights,
    b2: Vec<f32>,
    /// Version 2's Hadamard group size; 0 for plain weights.
    rotation: usize,
}

fn u8_at(bytes: &[u8], at: usize) -> usize {
    bytes[at] as usize
}

fn u16_at(bytes: &[u8], at: usize) -> usize {
    u8_at(bytes, at) | (u8_at(bytes, at + 1) << 8)
}

/// `gelu`, the tanh form; `kotlin.math.tanh(Float)` is `Math.tanh` on the widened value.
pub fn gelu(x: f32) -> f32 {
    let inner = SQRT_2_OVER_PI * (x + 0.044715f32 * x * x * x);
    0.5f32 * x * (1f32 + ((inner as f64).tanh() as f32))
}

/// `rotate`: each run of `group` values times the normalised Sylvester-Hadamard matrix, in place.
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

impl ArtistAdapter {
    /// `ArtistAdapter.parse`: `None` for a missing, corrupt or newer-format asset.
    pub fn parse(bytes: &[u8]) -> Option<ArtistAdapter> {
        if bytes.len() < HEADER_SIZE || &bytes[..8] != MAGIC {
            return None;
        }
        let version = u16_at(bytes, 8) as u32 | ((u16_at(bytes, 10) as u32) << 16);
        if version == VERSION_CQ {
            return Self::parse_cq(bytes);
        }
        if version != VERSION {
            return None;
        }
        let width = u16_at(bytes, 12);
        let hidden = u16_at(bytes, 14);
        if width == 0 || hidden == 0 {
            return None;
        }
        let sizes = [hidden * width, hidden, width * hidden, width];
        if HEADER_SIZE + 2 * sizes.iter().sum::<usize>() != bytes.len() {
            return None;
        }
        let mut offset = HEADER_SIZE;
        let mut tensors = Vec::with_capacity(4);
        for size in sizes {
            tensors.push(
                (0..size)
                    .map(|i| half_to_float(u16_at(bytes, offset + 2 * i) as u32))
                    .collect::<Vec<f32>>(),
            );
            offset += 2 * size;
        }
        let b2 = tensors.pop()?;
        let w2 = tensors.pop()?;
        let b1 = tensors.pop()?;
        let w1 = tensors.pop()?;
        Some(ArtistAdapter {
            width,
            hidden,
            w1: Weights::Dense {
                w: w1,
                inputs: width,
            },
            b1,
            w2: Weights::Dense {
                w: w2,
                inputs: hidden,
            },
            b2,
            rotation: 0,
        })
    }

    /// `parseCq`.
    fn parse_cq(bytes: &[u8]) -> Option<ArtistAdapter> {
        if bytes.len() < HEADER_SIZE + 4 {
            return None;
        }
        let width = u16_at(bytes, 12);
        let hidden = u16_at(bytes, 14);
        let bits = u8_at(bytes, 16);
        let group = u8_at(bytes, 17);
        let level_count = u16_at(bytes, 18);
        if width == 0 || hidden == 0 || ![2, 4, 8].contains(&bits) || level_count != 1 << bits {
            return None;
        }
        if group == 0
            || group & (group - 1) != 0
            || !width.is_multiple_of(group)
            || !hidden.is_multiple_of(group)
        {
            return None;
        }
        let mut offset = HEADER_SIZE + 4;
        if bytes.len() < offset + level_count * 4 {
            return None;
        }
        let levels: Vec<f32> = (0..level_count)
            .map(|i| {
                let at = offset + i * 4;
                f32::from_bits((u16_at(bytes, at) | (u16_at(bytes, at + 2) << 16)) as u32)
            })
            .collect();
        offset += level_count * 4;
        if levels.iter().any(|l| !l.is_finite()) {
            return None;
        }
        let mut matrix = |rows: usize, inputs: usize| -> Option<(Weights, Vec<f32>)> {
            let code_bytes = (rows * inputs * bits).div_ceil(8);
            let groups = inputs / group;
            let end = offset + code_bytes + rows * groups * 2 + rows * 2;
            if end > bytes.len() {
                return None;
            }
            let codes_at = offset;
            let lengths_at = codes_at + code_bytes;
            let lengths: Vec<f32> = (0..rows * groups)
                .map(|i| half_to_float(u16_at(bytes, lengths_at + i * 2) as u32))
                .collect();
            if lengths.iter().any(|l| !l.is_finite()) {
                return None;
            }
            let codes = bytes[codes_at..lengths_at].to_vec();
            let bias_at = lengths_at + rows * groups * 2;
            let bias: Vec<f32> = (0..rows)
                .map(|i| half_to_float(u16_at(bytes, bias_at + 2 * i) as u32))
                .collect();
            offset = end;
            Some((
                Weights::Packed {
                    inputs,
                    bits,
                    group,
                    levels: levels.clone(),
                    codes,
                    lengths,
                },
                bias,
            ))
        };
        let (w1, b1) = matrix(hidden, width)?;
        let (w2, b2) = matrix(width, hidden)?;
        if offset != bytes.len() {
            return None;
        }
        Some(ArtistAdapter {
            width,
            hidden,
            w1,
            b1,
            w2,
            b2,
            rotation: group,
        })
    }

    /// `descriptor(text)`: the guessed descriptor, unit length; `None` when `text` is not this
    /// adapter's input width or the output's norm is not above zero.
    pub fn descriptor(&self, text: &[f32]) -> Option<Vec<f32>> {
        if text.len() != self.width {
            return None;
        }
        let mut x = text.to_vec();
        if self.rotation > 0 {
            rotate(&mut x, self.rotation);
        }
        let mut h: Vec<f32> = (0..self.hidden)
            .map(|j| gelu(self.w1.accumulate(j, &x, self.b1[j])))
            .collect();
        if self.rotation > 0 {
            rotate(&mut h, self.rotation);
        }
        let mut out: Vec<f32> = (0..self.width)
            .map(|i| self.w2.accumulate(i, &h, self.b2[i] + text[i]))
            .collect();
        let mut norm = 0.0f64;
        for &v in &out {
            norm += v as f64 * v as f64;
        }
        // `norm <= 0.0`: a NaN norm goes on, as in Kotlin.
        if norm <= 0.0 {
            return None;
        }
        let scale = (1.0 / norm.sqrt()) as f32;
        for v in &mut out {
            *v *= scale;
        }
        Some(out)
    }
}
