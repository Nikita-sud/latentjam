// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Layers I and II (ISO/IEC 11172-3 2.4.1.5, 2.4.1.6, 2.4.3.2, 2.4.3.3 and the lower sampling
//! frequencies of 13818-3): bit allocation, scalefactors, requantisation, then the shared
//! synthesis filterbank.

use crate::bits::BitReader;
use crate::crc::frame_crc;
use crate::header::{FrameHeader, Layer, Mode};
use crate::layer3::{Damage, Outcome};
use crate::synth::Synth;

/// Scalefactor i is 2^(1 - i/3) (Table B.1). Index 63 is not in the table, but real encoders
/// (twolame) write it for near-silent subbands, so it gets the same formula: 2^-20, which is
/// inaudible either way, instead of throwing the whole frame away.
fn scalefactor(i: u32) -> f64 {
    (2f64).powf(1.0 - i as f64 / 3.0)
}

fn scalefactors() -> &'static [f64; 64] {
    static T: std::sync::OnceLock<[f64; 64]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0f64; 64];
        for (i, v) in t.iter_mut().enumerate() {
            *v = scalefactor(i as u32);
        }
        t
    })
}

/// A Layer II quantisation class: the number of steps and how many bits code three samples.
#[derive(Clone, Copy)]
struct Class {
    steps: u32,
    /// Bits per sample, or per group of three for grouped classes.
    bits: u32,
    grouped: bool,
}

const fn class(steps: u32) -> Class {
    match steps {
        3 => Class {
            steps,
            bits: 5,
            grouped: true,
        },
        5 => Class {
            steps,
            bits: 7,
            grouped: true,
        },
        9 => Class {
            steps,
            bits: 10,
            grouped: true,
        },
        _ => {
            // 2^b - 1 steps in b bits.
            let mut b = 1;
            while (1u32 << b) - 1 < steps {
                b += 1;
            }
            Class {
                steps,
                bits: b,
                grouped: false,
            }
        }
    }
}

/// One subband's allocation field: its width and the class each value selects (0 = none).
struct SubbandAlloc {
    nbal: u32,
    steps: &'static [u32],
}

const A0: [u32; 16] = [
    0, 3, 7, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767, 65535,
];
const A1: [u32; 16] = [
    0, 3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 65535,
];
const A2: [u32; 8] = [0, 3, 5, 7, 9, 15, 31, 65535];
const A3: [u32; 4] = [0, 3, 5, 65535];
// Tables c and d. These rows were first written from memory wrongly; the ones here are the only
// candidates under which twolame's low-rate streams decode with no impossible group codes and
// match both reference decoders sample for sample.
const C0: [u32; 16] = [
    0, 3, 5, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383, 32767,
];
const C1: [u32; 8] = [0, 3, 5, 9, 15, 31, 63, 127];
const L0: [u32; 16] = [
    0, 3, 5, 7, 9, 15, 31, 63, 127, 255, 511, 1023, 2047, 4095, 8191, 16383,
];
const L1: [u32; 8] = [0, 3, 5, 9, 15, 31, 63, 127];
const L2: [u32; 4] = [0, 3, 5, 9];

/// Which allocation table (11172-3 Table B.2a-d, 13818-3 Table B.1) a frame uses, and its
/// subband limit.
fn alloc_table(h: &FrameHeader, bitrate: u32) -> (usize, fn(usize) -> SubbandAlloc) {
    fn table_a(sb: usize) -> SubbandAlloc {
        match sb {
            0..=2 => SubbandAlloc {
                nbal: 4,
                steps: &A0,
            },
            3..=10 => SubbandAlloc {
                nbal: 4,
                steps: &A1,
            },
            11..=22 => SubbandAlloc {
                nbal: 3,
                steps: &A2,
            },
            _ => SubbandAlloc {
                nbal: 2,
                steps: &A3,
            },
        }
    }
    fn table_c(sb: usize) -> SubbandAlloc {
        match sb {
            0..=1 => SubbandAlloc {
                nbal: 4,
                steps: &C0,
            },
            _ => SubbandAlloc {
                nbal: 3,
                steps: &C1,
            },
        }
    }
    fn table_lsf(sb: usize) -> SubbandAlloc {
        match sb {
            0..=3 => SubbandAlloc {
                nbal: 4,
                steps: &L0,
            },
            4..=10 => SubbandAlloc {
                nbal: 3,
                steps: &L1,
            },
            _ => SubbandAlloc {
                nbal: 2,
                steps: &L2,
            },
        }
    }
    if h.lsf() {
        return (30, table_lsf);
    }
    let per_channel = bitrate / h.channels() as u32;
    match h.sample_rate {
        48000 => {
            if per_channel >= 56_000 {
                (27, table_a)
            } else {
                (8, table_c)
            }
        }
        rate => {
            if per_channel >= 96_000 {
                (30, table_a)
            } else if per_channel >= 56_000 {
                (27, table_a)
            } else if rate == 32000 {
                (12, table_c)
            } else {
                (8, table_c)
            }
        }
    }
}

/// Requantised value of a code for a class of `steps` levels: (2c - (steps - 1)) / steps,
/// which is the standard's C * (s'' + D) written exactly.
#[inline]
fn dequant(code: u32, steps: u32) -> f64 {
    (2.0 * code as f64 - (steps - 1) as f64) / steps as f64
}

/// Layer I/II decoder state.
#[derive(Default)]
pub(crate) struct Layer12 {
    synth: [Synth; 2],
    /// Subband samples of one frame: [ch][slot][sb].
    samples: Vec<[[f64; 32]; 2]>,
}

impl Layer12 {
    pub(crate) fn reset(&mut self) {
        for s in self.synth.iter_mut() {
            s.reset();
        }
    }

    /// Decodes one frame; `free_base` is the unpadded length for free-format streams (it
    /// gives the bitrate that picks the Layer II table).
    pub(crate) fn decode(
        &mut self,
        h: &FrameHeader,
        frame: &[u8],
        free_base: Option<usize>,
        pcm: &mut Vec<f32>,
    ) -> Outcome {
        let nch = h.channels();
        let slots = if h.layer == Layer::I { 12 } else { 36 };
        self.samples.clear();
        self.samples.resize(slots, [[0.0; 32]; 2]);
        let outcome = match h.layer {
            Layer::I => self.parse_layer1(h, frame),
            _ => {
                let bitrate = if h.free_format() {
                    free_base.map_or(0, |b| h.free_bitrate(b))
                } else {
                    h.bitrate
                };
                self.parse_layer2(h, frame, bitrate)
            }
        };
        if outcome != Outcome::Ok {
            for s in self.samples.iter_mut() {
                *s = [[0.0; 32]; 2];
            }
        }
        pcm.clear();
        pcm.resize(slots * 32 * nch, 0.0);
        let mut out = [[0f32; 32]; 2];
        // Both layers have an even number of slots.
        let pairs = self.samples.as_chunks::<2>().0;
        for (s, pcm) in pairs.iter().zip(pcm.chunks_exact_mut(64 * nch)) {
            for ch in 0..nch {
                self.synth[ch].run_pair([&s[0][ch], &s[1][ch]], &mut out);
                for (j, &v) in out.as_flattened().iter().enumerate() {
                    pcm[j * nch + ch] = v;
                }
            }
        }
        outcome
    }

    fn bound(h: &FrameHeader, limit: usize) -> usize {
        if h.mode == Mode::JointStereo {
            ((h.mode_extension as usize + 1) * 4).min(limit)
        } else {
            limit
        }
    }

    fn check_crc(h: &FrameHeader, frame: &[u8], bits: usize) -> bool {
        if !h.protected {
            return true;
        }
        let Some(body) = frame.get(6..) else {
            return false;
        };
        if bits > body.len() * 8 {
            return false;
        }
        let stored = u16::from_be_bytes([frame[4], frame[5]]);
        frame_crc(&h.raw, body, bits) == stored
    }

    fn parse_layer1(&mut self, h: &FrameHeader, frame: &[u8]) -> Outcome {
        let nch = h.channels();
        let body = frame.get(h.data_start()..).unwrap_or(&[]);
        let mut br = BitReader::new(body);
        let bound = Self::bound(h, 32);
        let mut alloc = [[0u32; 32]; 2];
        for sb in 0..32 {
            if sb < bound {
                for a in alloc.iter_mut().take(nch) {
                    a[sb] = br.read(4);
                }
            } else {
                let v = br.read(4);
                alloc[0][sb] = v;
                alloc[1][sb] = v;
            }
        }
        if !Self::check_crc(h, frame, br.pos()) {
            return Outcome::Damaged(Damage::Crc);
        }
        if alloc.iter().take(nch).flatten().any(|&a| a == 15) {
            return Outcome::Damaged(Damage::SideInfo);
        }
        let sf = scalefactors();
        let mut scale = [[0f64; 32]; 2];
        for sb in 0..32 {
            for ch in 0..nch {
                if alloc[ch][sb] != 0 {
                    scale[ch][sb] = sf[br.read(6) as usize];
                }
            }
        }
        for slot in self.samples.iter_mut().take(12) {
            for sb in 0..32 {
                let chans = if sb < bound { nch } else { 1 };
                for ch in 0..chans {
                    let a = alloc[ch][sb];
                    if a == 0 {
                        continue;
                    }
                    let nb = a + 1;
                    let code = br.read(nb);
                    let v = dequant(code, (1 << nb) - 1);
                    if sb < bound {
                        slot[ch][sb] = v * scale[ch][sb];
                    } else {
                        for c in 0..nch {
                            slot[c][sb] = v * scale[c][sb];
                        }
                    }
                }
            }
        }
        if br.pos() > br.len() {
            return Outcome::Damaged(Damage::Truncated);
        }
        Outcome::Ok
    }

    fn parse_layer2(&mut self, h: &FrameHeader, frame: &[u8], bitrate: u32) -> Outcome {
        let nch = h.channels();
        let body = frame.get(h.data_start()..).unwrap_or(&[]);
        let mut br = BitReader::new(body);
        let (sblimit, table) = alloc_table(h, bitrate);
        let bound = Self::bound(h, sblimit);
        let mut alloc = [[0u32; 32]; 2];
        let mut classes: [[Option<Class>; 32]; 2] = [[None; 32]; 2];
        for sb in 0..sblimit {
            let t = table(sb);
            let chans = if sb < bound { nch } else { 1 };
            for a in alloc.iter_mut().take(chans) {
                a[sb] = br.read(t.nbal);
            }
            if sb >= bound {
                alloc[1][sb] = alloc[0][sb];
            }
            for ch in 0..nch {
                let steps = t.steps.get(alloc[ch][sb] as usize).copied().unwrap_or(0);
                classes[ch][sb] = (steps != 0).then(|| class(steps));
            }
        }
        let mut scfsi = [[0u32; 32]; 2];
        for sb in 0..sblimit {
            for ch in 0..nch {
                if alloc[ch][sb] != 0 {
                    scfsi[ch][sb] = br.read(2);
                }
            }
        }
        if !Self::check_crc(h, frame, br.pos()) {
            return Outcome::Damaged(Damage::Crc);
        }
        let sf = scalefactors();
        let mut scale = [[[0f64; 3]; 32]; 2];
        for sb in 0..sblimit {
            for ch in 0..nch {
                if alloc[ch][sb] == 0 {
                    continue;
                }
                let mut idx = [0u32; 3];
                match scfsi[ch][sb] {
                    0 => {
                        for v in idx.iter_mut() {
                            *v = br.read(6);
                        }
                    }
                    1 => {
                        let a = br.read(6);
                        let b = br.read(6);
                        idx = [a, a, b];
                    }
                    2 => {
                        let a = br.read(6);
                        idx = [a, a, a];
                    }
                    _ => {
                        let a = br.read(6);
                        let b = br.read(6);
                        idx = [a, b, b];
                    }
                }
                for p in 0..3 {
                    scale[ch][sb][p] = sf[idx[p] as usize];
                }
            }
        }
        for gr in 0..12 {
            let part = gr / 4;
            for sb in 0..sblimit {
                let chans = if sb < bound { nch } else { 1 };
                for ch in 0..chans {
                    let Some(c) = classes[ch][sb] else {
                        continue;
                    };
                    let mut codes = [0u32; 3];
                    if c.grouped {
                        let mut g = br.read(c.bits);
                        if g >= c.steps * c.steps * c.steps {
                            return Outcome::Damaged(Damage::Granule);
                        }
                        for v in codes.iter_mut() {
                            *v = g % c.steps;
                            g /= c.steps;
                        }
                    } else {
                        for v in codes.iter_mut() {
                            *v = br.read(c.bits);
                        }
                    }
                    for (k, &code) in codes.iter().enumerate() {
                        let v = dequant(code, c.steps);
                        let t = gr * 3 + k;
                        if sb < bound {
                            self.samples[t][ch][sb] = v * scale[ch][sb][part];
                        } else {
                            for cc in 0..nch {
                                self.samples[t][cc][sb] = v * scale[cc][sb][part];
                            }
                        }
                    }
                }
            }
        }
        if br.pos() > br.len() {
            return Outcome::Damaged(Damage::Truncated);
        }
        Outcome::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_and_levels() {
        let c = class(3);
        assert!(c.grouped && c.bits == 5);
        let c = class(7);
        assert!(!c.grouped && c.bits == 3);
        let c = class(65535);
        assert_eq!(c.bits, 16);
        let c = class(15);
        assert_eq!(c.bits, 4);
        // Symmetric levels with zero in the middle, as Table B.4's C and D give.
        assert_eq!(dequant(1, 3), 0.0);
        assert!((dequant(0, 3) + 2.0 / 3.0).abs() < 1e-15);
        assert!((dequant(4, 5) - 0.8).abs() < 1e-15);
        assert_eq!(dequant(3, 7), 0.0);
        // C = 16/15, D = 1/8 for 15 steps: code 14 -> C * (14/8 - 1 + 1/8) = 14/15.
        assert!((dequant(14, 15) - 14.0 / 15.0).abs() < 1e-15);
        assert!((scalefactors()[0] - 2.0).abs() < 1e-15);
        assert!((scalefactors()[3] - 1.0).abs() < 1e-15);
        assert!((scalefactors()[62] - 2f64.powf(1.0 - 62.0 / 3.0)).abs() < 1e-20);
    }

    #[test]
    fn table_selection() {
        let mk = |b: [u8; 4]| FrameHeader::parse(&b).unwrap();
        // 48 kHz stereo 192 kbit/s: 96 per channel -> table a, 27 subbands.
        let h = mk([0xFF, 0xFD, 0xA4, 0x00]);
        assert_eq!(alloc_table(&h, h.bitrate).0, 27);
        // 44.1 kHz stereo 256 kbit/s: 128 per channel -> table b.
        let h = mk([0xFF, 0xFD, 0xC0, 0x00]);
        assert_eq!(alloc_table(&h, h.bitrate).0, 30);
        // 32 kHz mono 48 kbit/s -> table d.
        let h = mk([0xFF, 0xFD, 0x28, 0xC0]);
        assert_eq!(alloc_table(&h, h.bitrate).0, 12);
        // 44.1 kHz mono 32 kbit/s -> table c.
        let h = mk([0xFF, 0xFD, 0x10, 0xC0]);
        assert_eq!(alloc_table(&h, h.bitrate).0, 8);
        // MPEG-2 -> the single LSF table.
        let h = mk([0xFF, 0xF5, 0x80, 0x00]);
        assert_eq!(alloc_table(&h, h.bitrate).0, 30);
    }
}
