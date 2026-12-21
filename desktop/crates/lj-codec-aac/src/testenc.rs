// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A small test-only writer of HE-AAC v2 packets: a mono 22.05 kHz core of a few spectral lines
//! that differ from packet to packet, spectral band replication with one flat envelope, and
//! parametric stereo that pans everything to one side. The caller says which packets carry the
//! SBR header and which the parametric stereo header, which is what a seek depends on.

use crate::tables::*;

/// The AudioSpecificConfig of the packets: explicit SBR, a mono 22.05 kHz core, 44.1 kHz out.
pub const CONFIG: [u8; 4] = [0x2b, 0x8a, 0x08, 0x00];

/// Sample frames one packet decodes to.
pub const PACKET_FRAMES: usize = 2048;

/// What one packet carries beside its audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Headers {
    /// The SBR header; without it the envelopes are still there.
    pub sbr: bool,
    /// Parametric stereo data: `None` for none (HE-AAC v1), else whether its header comes too.
    pub stereo: Option<bool>,
}

/// Bands the SBR header below gives at 44.1 kHz: high resolution and noise bands. The writer has
/// to know them; `every_packet_is_sound` in the tests checks them.
const HIGH_BANDS: usize = 16;
const NOISE_BANDS: usize = 3;

#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: usize,
}

impl Bits {
    fn put(&mut self, value: u32, count: u32) {
        for i in (0..count).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            if (value >> i) & 1 != 0 {
                *self.bytes.last_mut().expect("a byte") |= 0x80 >> (self.used % 8);
            }
            self.used += 1;
        }
    }

    fn code(&mut self, table: &[HuffRow], value: &[i16]) {
        let row = table
            .iter()
            .find(|r| &r.value[..value.len()] == value)
            .expect("a codeword for the value");
        self.put(row.code, row.length as u32);
    }

    fn append(&mut self, other: &Bits) {
        for i in 0..other.used {
            self.put(u32::from(other.bytes[i / 8] >> (7 - i % 8)) & 1, 1);
        }
    }
}

/// Packet number `n` of a stream: an access unit without any container.
pub fn packet(n: usize, headers: Headers) -> Vec<u8> {
    let mut w = Bits::default();
    // A single channel element: one long window, eight scalefactor bands of codebook 1.
    w.put(0, 3);
    w.put(0, 4);
    w.put(160, 8); // global gain
    w.put(0, 1);
    w.put(0, 2); // only long
    w.put(0, 1);
    w.put(8, 6); // max_sfb
    w.put(0, 1);
    w.put(1, 4); // the section: codebook 1, eight bands
    w.put(8, 5);
    for _ in 0..8 {
        w.code(&HCB_SF, &[60]); // no change of the scalefactor
    }
    w.put(0, 3); // no pulses, no TNS, no gain control
    for quad in 0..8usize {
        let mut v = [0i16; 4];
        v[(n + quad) % 4] = if (n * 7 + quad * 3).is_multiple_of(5) {
            -1
        } else {
            1
        };
        w.code(&HCB1, &v);
    }
    // The fill element with the SBR data.
    let sbr = sbr_data(headers);
    let bytes = (4 + sbr.used).div_ceil(8);
    w.put(6, 3);
    if bytes < 15 {
        w.put(bytes as u32, 4);
    } else {
        w.put(15, 4);
        w.put(bytes as u32 - 14, 8);
    }
    w.put(13, 4); // EXT_SBR_DATA
    w.append(&sbr);
    for _ in 4 + sbr.used..8 * bytes {
        w.put(0, 1);
    }
    w.put(7, 3); // END
    w.bytes
}

fn sbr_data(headers: Headers) -> Bits {
    let mut w = Bits::default();
    w.put(headers.sbr as u32, 1);
    if headers.sbr {
        w.put(0, 1); // amplitude resolution
        w.put(5, 4); // start frequency
        w.put(9, 4); // stop frequency
        w.put(0, 3); // crossover band
        w.put(0, 2);
        w.put(0, 2); // defaults for the rest
    }
    w.put(0, 1);
    w.put(0, 2); // FIXFIX, one envelope, high resolution
    w.put(0, 2);
    w.put(1, 1);
    w.put(0, 2); // envelope and noise coded along the frequency
    w.put(0, 2 * NOISE_BANDS as u32); // no inverse filtering
    w.put(40, 7);
    for _ in 1..HIGH_BANDS {
        w.code(&SBR_F_HUFFMAN_ENV_1_5DB, &[0]);
    }
    w.put(30, 5); // the least noise there is
    for _ in 1..NOISE_BANDS {
        w.code(&SBR_F_HUFFMAN_ENV_3_0DB, &[0]);
    }
    w.put(0, 1); // no sinusoids
    let Some(header) = headers.stereo else {
        w.put(0, 1);
        return w;
    };
    let mut ps = Bits::default();
    ps.put(2, 2); // the extension: parametric stereo
    ps.put(header as u32, 1);
    if header {
        ps.put(1, 1); // level differences, ten bands
        ps.put(0, 3);
        ps.put(0, 1); // no coherence
        ps.put(0, 1); // no extension
    }
    ps.put(0, 1); // one envelope to the frame's end
    ps.put(1, 2);
    // With the header the levels are coded along the frequency, without it as no change in time,
    // so a decoder has them from a header only.
    ps.put(!header as u32, 1);
    for band in 0..10 {
        if !header {
            ps.code(&PS_T_HUFF_IID_DEF, &[0]);
        } else {
            ps.code(&PS_F_HUFF_IID_DEF, &[if band == 0 { 5 } else { 0 }]);
        }
    }
    let bytes = ps.used.div_ceil(8);
    w.put(1, 1);
    w.put(bytes as u32, 4);
    w.append(&ps);
    for _ in ps.used..8 * bytes {
        w.put(0, 1);
    }
    w
}

/// A stream of `count` packets: the first carries both headers, then each comes every so many
/// packets (0: never again). `stereo` is `None` for HE-AAC v1.
pub fn stream(count: usize, sbr_every: usize, stereo_every: Option<usize>) -> Vec<Vec<u8>> {
    let due = |n: usize, every: usize| n == 0 || (every > 0 && n.is_multiple_of(every));
    (0..count)
        .map(|n| {
            packet(
                n,
                Headers {
                    sbr: due(n, sbr_every),
                    stereo: stereo_every.map(|e| due(n, e)),
                },
            )
        })
        .collect()
}

/// The packets as an ADTS file, whose headers name only the core: the SBR is found in the audio.
pub fn adts(packets: &[Vec<u8>]) -> Vec<u8> {
    let mut file = Vec::new();
    for p in packets {
        let len = p.len() + 7;
        file.extend_from_slice(&[
            0xff,
            0xf1,
            (1 << 6) | (7 << 2), // LC, 22.05 kHz
            (1 << 6) | ((len >> 11) & 3) as u8,
            (len >> 3) as u8,
            (((len & 7) << 5) | 0x1f) as u8,
            0xfc,
        ]);
        file.extend_from_slice(p);
    }
    file
}
