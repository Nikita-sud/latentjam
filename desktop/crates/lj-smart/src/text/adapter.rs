// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `ArtistAdapter.kt` (core/smart, `smart.text`): the knowledge-pack descriptor of an
//! artist the pack does not cover, guessed from the track's trusted-text vector:
//! `normalize(x + W2 · gelu(W1 · x + b1) + b2)`.
//!
//! Layout, little endian: magic `LJADPT1\0`, u32 version, u16 input width, u16 hidden width, then
//! (version 1) FP16 `W1 [hidden, input]`, `b1 [hidden]`, `W2 [input, hidden]`, `b2 [input]`; or
//! (version 2) u8 bits, u8 group size, u16 level count, the levels as f32, then per matrix its CQ
//! codes (packed from each byte's low bits up), one fp16 length per group of a row and the fp16
//! bias. Version 2's matrices are stored rotated by the normalised Walsh-Hadamard matrix of the
//! group size, so the inputs are rotated instead. Each weight is formed as `levels[code] * length`
//! when it is used, as the Kotlin does, so every sum is the eager decode's.
//!
//! Where the Kotlin would throw (an out-of-range read through a group smaller than a code byte, an
//! `Int` overflow on absurd widths), this returns `None`.

use lj_analysis::text::knowledge::half_to_float;

use super::fdlibm;

const MAGIC: &[u8; 8] = b"LJADPT1\0";
const VERSION: i64 = 1;
const VERSION_CQ: i64 = 2;
const HEADER_SIZE: usize = 16;
const SQRT_2_OVER_PI: f32 = 0.797_884_6;

/// A weight matrix `[rows, inputs]`: `start + Σ w[row][i] · x[i]`, i ascending.
#[derive(Debug, Clone)]
enum Weights {
    Dense {
        w: Vec<f32>,
        inputs: usize,
    },
    Packed {
        inputs: usize,
        bits: u32,
        group: usize,
        levels: Vec<f32>,
        codes: Vec<u8>,
        lengths: Vec<f32>,
    },
}

impl Weights {
    fn accumulate(&self, row: usize, x: &[f32], start: f32) -> Option<f32> {
        match self {
            Weights::Dense { w, inputs } => {
                let mut sum = start;
                let base = row * inputs;
                for i in 0..*inputs {
                    sum += *w.get(base + i)? * *x.get(i)?;
                }
                Some(sum)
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
                let per_byte = (8 / bits) as usize;
                let mask = (1u32 << bits) - 1;
                let mut sum = start;
                let mut scaled = vec![0f32; levels.len()];
                for g in 0..groups {
                    let length = *lengths.get(row * groups + g)?;
                    for (s, &level) in scaled.iter_mut().zip(levels) {
                        *s = level * length;
                    }
                    let k = row * inputs + g * group;
                    let mut i = g * group;
                    let stop = i + group;
                    if *bits == 4 {
                        let mut at = k / 2;
                        while i < stop {
                            let byte = u32::from(*codes.get(at)?);
                            at += 1;
                            sum += scaled[(byte & 15) as usize] * *x.get(i)?;
                            i += 1;
                            sum += scaled[((byte >> 4) & 15) as usize] * *x.get(i)?;
                            i += 1;
                        }
                    } else {
                        let mut at = k / per_byte;
                        while i < stop {
                            let mut byte = u32::from(*codes.get(at)?);
                            at += 1;
                            for _ in 0..per_byte {
                                sum += *scaled.get((byte & mask) as usize)? * *x.get(i)?;
                                i += 1;
                                byte >>= bits;
                            }
                        }
                    }
                }
                Some(sum)
            }
        }
    }
}

/// The adapter (`ArtistAdapter`, ArtistAdapter.kt).
#[derive(Debug, Clone)]
pub struct ArtistAdapter {
    /// Input (and output) width.
    pub width: usize,
    hidden: usize,
    w1: Weights,
    b1: Vec<f32>,
    w2: Weights,
    b2: Vec<f32>,
    /// Version 2: the Hadamard group size the matrices are stored rotated by; 0 for plain weights.
    rotation: usize,
}

/// `ArtistAdapter.gelu`: the tanh form training uses,
/// `0.5x · (1 + tanh(√(2/π) · (x + 0.044715x³)))`, `tanh` as the JVM's `Math.tanh` on the float
/// widened to a double.
pub fn gelu(x: f32) -> f32 {
    let inner = SQRT_2_OVER_PI * (x + 0.044715f32 * x * x * x);
    0.5f32 * x * (1f32 + fdlibm::tanh(f64::from(inner)) as f32)
}

/// Each run of `group` values times the normalised Sylvester-Hadamard matrix, in place
/// (`rotate`).
fn rotate(values: &mut [f32], group: usize) {
    let scale = 1f32 / ((group as f32) as f64).sqrt() as f32;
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

fn u8_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at).map(|&v| u32::from(v))
}

fn u16_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u8_at(b, at)? | (u8_at(b, at + 1)? << 8))
}

impl ArtistAdapter {
    /// The guessed descriptor, unit length; `None` when `text` is not this adapter's input width
    /// (`descriptor`).
    pub fn descriptor(&self, text: &[f32]) -> Option<Vec<f32>> {
        if text.len() != self.width {
            return None;
        }
        let mut xr;
        let x: &[f32] = if self.rotation > 0 {
            xr = text.to_vec();
            if xr.len() % self.rotation != 0 {
                return None;
            }
            rotate(&mut xr, self.rotation);
            &xr
        } else {
            text
        };
        let mut h = Vec::with_capacity(self.hidden);
        for j in 0..self.hidden {
            h.push(gelu(self.w1.accumulate(j, x, *self.b1.get(j)?)?));
        }
        if self.rotation > 0 {
            if h.len() % self.rotation != 0 {
                return None;
            }
            rotate(&mut h, self.rotation);
        }
        let mut out = Vec::with_capacity(self.width);
        for (i, &t) in text.iter().enumerate() {
            out.push(self.w2.accumulate(i, &h, *self.b2.get(i)? + t)?);
        }
        let mut norm = 0f64;
        for &v in &out {
            norm += f64::from(v) * f64::from(v);
        }
        if norm <= 0.0 {
            return None;
        }
        let scale = (1.0 / norm.sqrt()) as f32;
        for v in out.iter_mut() {
            *v *= scale;
        }
        Some(out)
    }

    /// `None` for a missing, corrupt or newer-format asset; uncovered artists then stay without
    /// (`ArtistAdapter.parse`).
    pub fn parse(bytes: &[u8]) -> Option<ArtistAdapter> {
        if bytes.len() < HEADER_SIZE || bytes[..8] != MAGIC[..] {
            return None;
        }
        let version = i64::from(u16_at(bytes, 8)?) | (i64::from(u16_at(bytes, 10)?) << 16);
        if version == VERSION_CQ {
            return Self::parse_cq(bytes);
        }
        if version != VERSION {
            return None;
        }
        let width = u16_at(bytes, 12)? as usize;
        let hidden = u16_at(bytes, 14)? as usize;
        if width == 0 || hidden == 0 {
            return None;
        }
        // Kotlin sums these as Int; at most 2 * 65535² + 2 * 65535, which only an asset of
        // gigabytes could match.
        let sizes = [hidden * width, hidden, width * hidden, width];
        if HEADER_SIZE as u64 + 2 * sizes.iter().map(|&s| s as u64).sum::<u64>()
            != bytes.len() as u64
        {
            return None;
        }
        if sizes.iter().any(|&s| s > i32::MAX as usize) {
            return None;
        }
        let mut offset = HEADER_SIZE;
        let mut tensors: Vec<Vec<f32>> = Vec::with_capacity(4);
        for size in sizes {
            let mut t = Vec::with_capacity(size);
            for i in 0..size {
                t.push(half_to_float(u16_at(bytes, offset + 2 * i)?));
            }
            offset += 2 * size;
            tensors.push(t);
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

    fn parse_cq(bytes: &[u8]) -> Option<ArtistAdapter> {
        if bytes.len() < HEADER_SIZE + 4 {
            return None;
        }
        let width = u16_at(bytes, 12)? as usize;
        let hidden = u16_at(bytes, 14)? as usize;
        let bits = u8_at(bytes, 16)?;
        let group = u8_at(bytes, 17)? as usize;
        let level_count = u16_at(bytes, 18)? as usize;
        if width == 0 || hidden == 0 || !matches!(bits, 2 | 4 | 8) || level_count != 1 << bits {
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
        let mut levels = Vec::with_capacity(level_count);
        for index in 0..level_count {
            let at = offset + index * 4;
            levels.push(f32::from_bits(
                u16_at(bytes, at)? | (u16_at(bytes, at + 2)? << 16),
            ));
        }
        offset += level_count * 4;
        if levels.iter().any(|v| !v.is_finite()) {
            return None;
        }
        // One CQ matrix [rows, inputs] and its fp16 bias [rows]; None when the file is too short.
        let mut matrix = |rows: usize, inputs: usize| -> Option<(Weights, Vec<f32>)> {
            let code_bytes = (rows * inputs * bits as usize).div_ceil(8);
            let groups = inputs / group;
            let end = offset + code_bytes + rows * groups * 2 + rows * 2;
            if end > i32::MAX as usize || end > bytes.len() {
                return None;
            }
            let codes_at = offset;
            let lengths_at = codes_at + code_bytes;
            let mut lengths = Vec::with_capacity(rows * groups);
            for i in 0..rows * groups {
                lengths.push(half_to_float(u16_at(bytes, lengths_at + i * 2)?));
            }
            if lengths.iter().any(|v| !v.is_finite()) {
                return None;
            }
            let codes = bytes[codes_at..lengths_at].to_vec();
            let bias_at = lengths_at + rows * groups * 2;
            let mut bias = Vec::with_capacity(rows);
            for i in 0..rows {
                bias.push(half_to_float(u16_at(bytes, bias_at + 2 * i)?));
            }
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
}
