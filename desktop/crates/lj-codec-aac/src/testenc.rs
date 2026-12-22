// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A small test-only writer of HE-AAC v2 packets: a mono 22.05 kHz core of a few spectral lines
//! that differ from packet to packet, spectral band replication with one flat envelope, and
//! parametric stereo that pans everything to one side. The caller says which packets carry the
//! SBR header and which the parametric stereo header, which is what a seek depends on.
//! [`rich_stream`] is the same with every part of the sound that has a memory in it.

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

/// Packet number `n` of a [`rich_stream`]. What it says changes from packet to packet and, but
/// for the headers' packets, is coded as the change from the one before, so that a decoder that
/// missed one is wrong from there on.
fn rich_packet(n: usize, headers: Headers) -> Vec<u8> {
    /// The core's bands end above the high band's start, for the patches to have a source.
    const BANDS: usize = 36;
    const NOISE: std::ops::Range<usize> = 30..33;
    let mut w = Bits::default();
    w.put(0, 3);
    w.put(0, 4);
    w.put(150 + n as u32 % 5, 8); // global gain
    w.put(0, 1);
    w.put(0, 2); // only long
    w.put(0, 1);
    w.put(BANDS as u32, 6); // max_sfb
    w.put(0, 1);
    for (book, bands) in [(1, NOISE.start), (13, NOISE.len()), (1, BANDS - NOISE.end)] {
        w.put(book, 4);
        w.put(bands as u32, 5);
    }
    for band in 0..BANDS {
        if band == NOISE.start {
            w.put(254, 9); // the first noise band's level, from the global gain
        } else {
            w.code(&HCB_SF, &[60]);
        }
    }
    w.put(0, 3); // no pulses, no TNS, no gain control
    let start = |band: usize| SWB_OFFSET_1024_24[band] as usize / 4;
    for quad in (0..start(NOISE.start)).chain(start(NOISE.end)..start(BANDS)) {
        // A line in every sixth place, so that the low bands are tones.
        let mut v = [0i16; 4];
        if quad.is_multiple_of(6) {
            v[quad / 6 % 4] = if (n + quad / 6).is_multiple_of(3) {
                -1
            } else {
                1
            };
        }
        w.code(&HCB1, &v);
    }
    fill_and_end(&mut w, &rich_sbr_data(n, headers));
    w.bytes
}

fn rich_sbr_data(n: usize, headers: Headers) -> Bits {
    // A value of packet `n` in its code: as it is with a header, else the change.
    fn step(values: [i16; 4], n: usize, header: bool) -> i16 {
        let before = if header { 0 } else { values[(n + 3) % 4] };
        values[n % 4] - before
    }
    let mut w = Bits::default();
    w.put(headers.sbr as u32, 1);
    if headers.sbr {
        w.put(0, 1); // amplitude resolution
        w.put(5, 4); // start frequency
        w.put(9, 4); // stop frequency
        w.put(0, 3); // crossover band
        w.put(0, 2);
        w.put(1, 2); // the second part follows
        w.put(2, 2); // limiter bands and gains: the defaults
        w.put(2, 2);
        w.put(1, 1); // interpolation
        w.put(0, 1); // the gains are smoothed
    }
    w.put(0, 1);
    w.put(0, 2); // FIXFIX, one envelope, high resolution
    w.put(0, 2);
    w.put(1, 1);
    w.put(3 * !headers.sbr as u32, 2); // the direction of the envelope and of the noise
    for band in 0..NOISE_BANDS {
        w.put(((n / 2 + band) % 4) as u32, 2); // inverse filtering
    }
    let envelope = step([40, 43, 45, 41], n, headers.sbr);
    let noise = step([6, 8, 7, 5], n, headers.sbr);
    if headers.sbr {
        w.put(envelope as u32, 7);
        for _ in 1..HIGH_BANDS {
            w.code(&SBR_F_HUFFMAN_ENV_1_5DB, &[0]);
        }
        w.put(noise as u32, 5);
        for _ in 1..NOISE_BANDS {
            w.code(&SBR_F_HUFFMAN_ENV_3_0DB, &[0]);
        }
    } else {
        for _ in 0..HIGH_BANDS {
            w.code(&SBR_T_HUFFMAN_ENV_1_5DB, &[envelope]);
        }
        for _ in 0..NOISE_BANDS {
            w.code(&SBR_T_HUFFMAN_NOISE_3_0DB, &[noise]);
        }
    }
    w.put(1, 1);
    for band in 0..HIGH_BANDS {
        w.put((band == 6 && n % 20 >= 10) as u32, 1); // a sinusoid, now and then
    }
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
        ps.put(1, 1); // coherence, ten bands
        ps.put(0, 3);
        ps.put(0, 1); // no extension
    }
    ps.put(0, 1); // one envelope to the frame's end
    ps.put(1, 2);
    for (values, over_bands, over_time) in [
        ([2, 3, 5, 4], &PS_F_HUFF_IID_DEF[..], &PS_T_HUFF_IID_DEF[..]),
        ([3, 4, 5, 4], &PS_F_HUFF_ICC[..], &PS_T_HUFF_ICC[..]),
    ] {
        let value = step(values, n, header);
        ps.put(!header as u32, 1);
        for band in 0..10 {
            match (header, band) {
                (false, _) => ps.code(over_time, &[value]),
                (true, 0) => ps.code(over_bands, &[value]),
                (true, _) => ps.code(over_bands, &[0]),
            }
        }
    }
    put_stereo(&mut w, &ps);
    w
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
    fill_and_end(&mut w, &sbr_data(headers));
    w.bytes
}

/// The fill element with the SBR data, and the end of the access unit.
fn fill_and_end(w: &mut Bits, sbr: &Bits) {
    let bytes = (4 + sbr.used).div_ceil(8);
    w.put(6, 3);
    if bytes < 15 {
        w.put(bytes as u32, 4);
    } else {
        w.put(15, 4);
        w.put(bytes as u32 - 14, 8);
    }
    w.put(13, 4); // EXT_SBR_DATA
    w.append(sbr);
    for _ in 4 + sbr.used..8 * bytes {
        w.put(0, 1);
    }
    w.put(7, 3); // END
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
    put_stereo(&mut w, &ps);
    w
}

/// The extended data after the envelopes, which is parametric stereo.
fn put_stereo(w: &mut Bits, ps: &Bits) {
    let bytes = ps.used.div_ceil(8);
    assert!(bytes < 15, "a longer count is not written");
    w.put(1, 1);
    w.put(bytes as u32, 4);
    w.append(ps);
    for _ in ps.used..8 * bytes {
        w.put(0, 1);
    }
}

/// A stream of `count` packets: the first carries both headers, then each comes every so many
/// packets (0: never again). `stereo` is `None` for HE-AAC v1.
pub fn stream(count: usize, sbr_every: usize, stereo_every: Option<usize>) -> Vec<Vec<u8>> {
    stream_of(packet, count, sbr_every, stereo_every)
}

/// The same with all of what a decoder keeps from packet to packet at work: noise bands in the
/// core, a loud noise floor, inverse filtering that changes, smoothed gains, sinusoids that come
/// and go, levels coded as changes, and stereo that is partly the decorrelated signal.
pub fn rich_stream(count: usize, sbr_every: usize, stereo_every: Option<usize>) -> Vec<Vec<u8>> {
    stream_of(rich_packet, count, sbr_every, stereo_every)
}

fn stream_of(
    packet: fn(usize, Headers) -> Vec<u8>,
    count: usize,
    sbr_every: usize,
    stereo_every: Option<usize>,
) -> Vec<Vec<u8>> {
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
