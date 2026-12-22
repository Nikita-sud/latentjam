// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Test-only writer of random but valid MPEG audio streams. It covers what no encoder at hand
//! writes: Layer I, intensity stereo (MPEG-1 and MPEG-2), mixed blocks, every Huffman table,
//! scfsi, preflag, subblock gain and heavy use of the bit reservoir. The streams are not
//! music; their worth is that the reference decoders and this crate must agree on them.

use crate::crc::frame_crc;
use crate::header::{FrameHeader, Layer};
use crate::layer3::huffman::{codes, LINBITS, QUAD_A};
use crate::layer3::tables::{bands, NR_OF_SFB, SLEN};
use crate::layer3::{lsf_kind, lsf_slen, regions, GranuleInfo};

/// xorshift64* (deterministic, no dependencies).
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        let mut x = self.0.max(1);
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            (self.next() >> 11) % n
        }
    }

    /// True with probability `num / den`.
    pub fn chance(&mut self, num: u64, den: u64) -> bool {
        self.below(den) < num
    }

    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }
}

#[derive(Default)]
struct BitWriter {
    buf: Vec<u8>,
    bits: usize,
}

impl BitWriter {
    fn put(&mut self, v: u32, n: u32) {
        for i in (0..n).rev() {
            if self.bits.is_multiple_of(8) {
                self.buf.push(0);
            }
            if (v >> i) & 1 == 1 {
                let last = self.buf.len() - 1;
                self.buf[last] |= 0x80 >> (self.bits % 8);
            }
            self.bits += 1;
        }
    }

    fn append(&mut self, o: &BitWriter) {
        for i in 0..o.bits {
            self.put(((o.buf[i / 8] >> (7 - i % 8)) & 1) as u32, 1);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GenMode {
    Stereo,
    /// Joint stereo; the mode extension of each frame is drawn from `ext` (a bit set over the
    /// values 0..=3).
    Joint {
        ext: u8,
    },
    Dual,
    Mono,
}

#[derive(Clone, Copy, Debug)]
pub struct GenOptions {
    pub layer: Layer,
    pub sample_rate: u32,
    pub mode: GenMode,
    pub crc: bool,
    pub frames: usize,
    /// Bitrate index; each frame may use any index from `bitrate.0` to `bitrate.1`.
    pub bitrate: (u8, u8),
    /// Layer III: share main data across frames.
    pub reservoir: bool,
    /// Layer III: allow window switching (and mixed blocks).
    pub short_blocks: bool,
    pub mixed_blocks: bool,
    /// Layer III: zero bits after some granules' data.
    pub stuffing: bool,
    /// Layer III joint stereo: both channels use the same block types, as encoders do.
    /// mpg123 decodes stereo processing over differing block types differently from ffmpeg
    /// and this crate (it probably applies it after reordering short blocks).
    pub same_blocks: bool,
}

fn header_bytes(o: &GenOptions, bitrate_index: u8, padding: bool, mode_ext: u8) -> [u8; 4] {
    let (ver, rate_index) = match o.sample_rate {
        44100 => (3, 0),
        48000 => (3, 1),
        32000 => (3, 2),
        22050 => (2, 0),
        24000 => (2, 1),
        16000 => (2, 2),
        11025 => (0, 0),
        12000 => (0, 1),
        8000 => (0, 2),
        r => panic!("rate {r}"),
    };
    let layer = match o.layer {
        Layer::I => 3,
        Layer::II => 2,
        Layer::III => 1,
    };
    let mode = match o.mode {
        GenMode::Stereo => 0,
        GenMode::Joint { .. } => 1,
        GenMode::Dual => 2,
        GenMode::Mono => 3,
    };
    [
        0xFF,
        0xE0 | ver << 3 | layer << 1 | (!o.crc) as u8,
        bitrate_index << 4 | rate_index << 2 | (padding as u8) << 1,
        mode << 6 | mode_ext << 4,
    ]
}

fn pick_mode_ext(rng: &mut Rng, o: &GenOptions) -> u8 {
    match o.mode {
        GenMode::Joint { ext } => loop {
            let e = rng.below(4) as u8;
            if ext & (1 << e) != 0 {
                return e;
            }
        },
        _ => 0,
    }
}

/// A Layer I stream.
pub fn layer1_stream(o: &GenOptions, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    let mut out = Vec::new();
    let mut written = 0;
    while written < o.frames {
        let bi = rng.range(o.bitrate.0 as u64, o.bitrate.1 as u64) as u8;
        let ext = pick_mode_ext(&mut rng, o);
        let raw = header_bytes(o, bi, rng.chance(1, 2), ext);
        let h = FrameHeader::parse(&raw).expect("generated header");
        let len = h.frame_len().unwrap();
        let nch = h.channels();
        let bound = match o.mode {
            GenMode::Joint { .. } => (ext as usize + 1) * 4,
            _ => 32,
        };
        // The allocation fields alone must fit (32 kbit/s stereo is too small for them).
        if 32 + 16 * o.crc as usize + 4 * (bound * nch + (32 - bound)) > len * 8 {
            continue;
        }
        // Allocation: often silent above a random top band, so frames vary in shape.
        let top = rng.range(1, 32) as usize;
        let mut alloc = [[0u32; 32]; 2];
        for sb in 0..top {
            for ch in 0..nch {
                if sb >= bound && ch == 1 {
                    alloc[1][sb] = alloc[0][sb];
                } else if !rng.chance(1, 4) {
                    alloc[ch][sb] = rng.range(1, 14) as u32;
                }
            }
        }
        let bits = |alloc: &[[u32; 32]; 2]| {
            let mut b = 32 + 16 * o.crc as usize;
            for sb in 0..32 {
                b += if sb < bound { 4 * nch } else { 4 };
                for (ch, a) in alloc.iter().enumerate().take(nch) {
                    if a[sb] != 0 {
                        b += 6;
                        if sb < bound || ch == 0 {
                            b += 12 * (a[sb] as usize + 1);
                        }
                    }
                }
            }
            b
        };
        // Shrink allocations until the frame fits.
        while bits(&alloc) > len * 8 {
            let sb = rng.below(32) as usize;
            for (ch, a) in alloc.iter_mut().enumerate().take(nch) {
                if sb >= bound || ch == 0 || rng.chance(1, 2) {
                    a[sb] = a[sb].saturating_sub(3);
                }
            }
            if sb >= bound {
                alloc[1][sb] = alloc[0][sb];
            }
        }
        let mut w = BitWriter::default();
        for sb in 0..32 {
            let chans = if sb < bound { nch } else { 1 };
            for a in alloc.iter().take(chans) {
                w.put(a[sb], 4);
            }
        }
        let alloc_bits = w.bits;
        for sb in 0..32 {
            for a in alloc.iter().take(nch) {
                if a[sb] != 0 {
                    w.put(rng.below(63) as u32, 6);
                }
            }
        }
        for _ in 0..12 {
            for sb in 0..32 {
                let chans = if sb < bound { nch } else { 1 };
                for a in alloc.iter().take(chans) {
                    if a[sb] != 0 {
                        let nb = a[sb] + 1;
                        // All ones is forbidden.
                        w.put(rng.below((1u64 << nb) - 1) as u32, nb);
                    }
                }
            }
        }
        let mut frame = raw.to_vec();
        if o.crc {
            let c = frame_crc(&raw, &w.buf, alloc_bits);
            frame.extend_from_slice(&c.to_be_bytes());
        }
        frame.extend_from_slice(&w.buf);
        assert!(frame.len() <= len);
        frame.resize(len, 0);
        out.extend_from_slice(&frame);
        written += 1;
    }
    out
}

/// One granule's choices before its bits are written.
struct Granule {
    info: GranuleInfo,
    bits: BitWriter,
}

/// Draws a quantised value of at most `cap`, mostly small.
fn draw(rng: &mut Rng, cap: u32) -> i32 {
    let v = match rng.below(10) {
        0..=3 => 0,
        4..=7 => rng.range(1, cap.min(3) as u64) as u32,
        _ => {
            if rng.chance(1, 8) {
                cap
            } else {
                rng.range(1, cap as u64) as u32
            }
        }
    };
    if v != 0 && rng.chance(1, 2) {
        -(v as i32)
    } else {
        v as i32
    }
}

const TABLES: [u8; 30] = [
    0, 1, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27,
    28, 29, 30, 31,
];

struct GranuleCtx {
    lsf: bool,
    gr: usize,
    /// Block type (0 = long without window switching) and mixed flag.
    block: (u8, bool),
    scfsi: [bool; 4],
    /// Right channel of an intensity-stereo frame.
    is_right: bool,
    /// Rough size: the largest big_values to draw.
    max_big: usize,
    stuffing: bool,
}

fn gen_granule(rng: &mut Rng, h: &FrameHeader, c: &GranuleCtx) -> Granule {
    let mut g = GranuleInfo {
        global_gain: rng.range(115, 200) as i32,
        ..Default::default()
    };
    let (bt, mixed) = c.block;
    g.window_switching = bt != 0;
    g.block_type = bt;
    g.mixed = mixed;
    if g.window_switching {
        g.table_select = [
            TABLES[rng.below(30) as usize],
            TABLES[rng.below(30) as usize],
            0,
        ];
        for s in g.subblock_gain.iter_mut() {
            *s = rng.below(8) as i32;
        }
        g.region0_count = if bt == 2 && !mixed { 8 } else { 7 };
        g.region1_count = 36;
    } else {
        for t in g.table_select.iter_mut() {
            *t = TABLES[rng.below(30) as usize];
        }
        g.region0_count = rng.below(16) as usize;
        g.region1_count = rng.below(8) as usize;
    }
    g.scalefac_scale = rng.chance(1, 2);
    g.count1_table_b = rng.chance(1, 2);
    g.big_values = rng.below(c.max_big as u64 + 1) as usize;
    let mut w = BitWriter::default();
    // Part 2: scalefactors.
    if c.lsf {
        g.scalefac_compress = rng.below(512) as u32;
        let (slen, part, preflag, _) = lsf_slen(g.scalefac_compress, c.is_right);
        g.preflag = preflag;
        for (gi, &count) in NR_OF_SFB[part][lsf_kind(&g)].iter().enumerate() {
            for _ in 0..count {
                // Intensity positions 7 and 16..=31 are where the reference decoders disagree
                // with each other (see `stereo`); leave them out.
                let mut v = rng.below(1 << slen[gi]) as u32;
                while c.is_right && (v == 7 || v >= 16) {
                    v = rng.below(1 << slen[gi].min(4)) as u32;
                }
                w.put(v, slen[gi]);
            }
        }
    } else {
        g.scalefac_compress = rng.below(16) as u32;
        g.preflag = rng.chance(1, 3);
        let (s1, s2) = SLEN[g.scalefac_compress as usize];
        let (s1, s2) = (s1 as u32, s2 as u32);
        // MPEG-1 intensity positions above 6 are "illegal"; keep them in 0..=7.
        let sf = |rng: &mut Rng, n: u32| {
            let lim = if c.is_right {
                (1u64 << n).min(8)
            } else {
                1 << n
            };
            rng.below(lim) as u32
        };
        if bt == 2 {
            if mixed {
                for _ in 0..8 {
                    let v = sf(rng, s1);
                    w.put(v, s1);
                }
            }
            for sfb in if mixed { 3 } else { 0 }..12 {
                let n = if sfb < 6 { s1 } else { s2 };
                for _ in 0..3 {
                    let v = sf(rng, n);
                    w.put(v, n);
                }
            }
        } else {
            const GROUPS: [(usize, usize); 4] = [(0, 6), (6, 11), (11, 16), (16, 21)];
            for (gi, &(a, b)) in GROUPS.iter().enumerate() {
                if c.gr == 1 && c.scfsi[gi] {
                    continue;
                }
                let n = if gi < 2 { s1 } else { s2 };
                for _ in a..b {
                    let v = sf(rng, n);
                    w.put(v, n);
                }
            }
        }
    }
    // Part 3: Huffman data. Large values only where the gain keeps them moderate.
    let step = 2f64.powf((g.global_gain - 210) as f64 / 4.0);
    let amp_cap = ((0.08 / step).powf(0.75) as u32).clamp(1, 8206);
    let b = bands(h);
    let regs = regions(&g, b);
    let mut i = 0;
    for r in 0..3 {
        let t = g.table_select[r] as usize;
        let lin = LINBITS[t];
        while i < regs[r] {
            let Some((tab, width)) = codes(t) else {
                // Table 0: the region is all zero and costs no bits.
                i += 2;
                continue;
            };
            let max = if lin > 0 {
                15 + (1 << lin) - 1
            } else {
                width as u32 - 1
            };
            let cap = max.min(amp_cap);
            let (x, y) = (draw(rng, cap), draw(rng, cap));
            let (ax, ay) = (x.unsigned_abs().min(15), y.unsigned_abs().min(15));
            let (code, len) = tab[ax as usize * width + ay as usize];
            w.put(code as u32, len as u32);
            for v in [x, y] {
                if lin > 0 && v.unsigned_abs() >= 15 {
                    w.put(v.unsigned_abs() - 15, lin);
                }
                if v != 0 {
                    w.put((v < 0) as u32, 1);
                }
            }
            i += 2;
        }
    }
    // Count1 quadruples.
    let room = (576 - regs[2]) / 4;
    let quads = rng.below(room.min(c.max_big / 2 + 1) as u64 + 1) as usize;
    for _ in 0..quads {
        let mut q = 0u32;
        for k in 0..4 {
            if rng.chance(1, 3) {
                q |= 8 >> k;
            }
        }
        if g.count1_table_b {
            w.put(15 - q, 4);
        } else {
            let (code, len) = QUAD_A[q as usize];
            w.put(code as u32, len as u32);
        }
        for k in 0..4 {
            if q & (8 >> k) != 0 {
                w.put(rng.below(2) as u32, 1);
            }
        }
    }
    // Stuffing bits after the data: a few zero bits after one granule in eight. They read as
    // count1 data, and a last quadruple that does not fit is dropped (ffmpeg does the same;
    // mpg123 keeps it), so only streams made for that check carry them.
    if c.stuffing && rng.chance(1, 8) {
        for _ in 0..rng.below(20) {
            w.put(0, 1);
        }
    }
    g.part2_3_length = w.bits;
    Granule { info: g, bits: w }
}

fn write_side_info(
    h: &FrameHeader,
    begin: usize,
    scfsi: &[[bool; 4]; 2],
    gr: &[[GranuleInfo; 2]; 2],
) -> Vec<u8> {
    let mut w = BitWriter::default();
    let nch = h.channels();
    let lsf = h.lsf();
    if lsf {
        w.put(begin as u32, 8);
        w.put(0, if nch == 1 { 1 } else { 2 });
    } else {
        w.put(begin as u32, 9);
        w.put(0, if nch == 1 { 5 } else { 3 });
        for s in scfsi.iter().take(nch) {
            for &b in s {
                w.put(b as u32, 1);
            }
        }
    }
    for gi in gr.iter().take(if lsf { 1 } else { 2 }) {
        for g in gi.iter().take(nch) {
            w.put(g.part2_3_length as u32, 12);
            w.put(g.big_values as u32, 9);
            w.put(g.global_gain as u32, 8);
            w.put(g.scalefac_compress, if lsf { 9 } else { 4 });
            w.put(g.window_switching as u32, 1);
            if g.window_switching {
                w.put(g.block_type as u32, 2);
                w.put(g.mixed as u32, 1);
                w.put(g.table_select[0] as u32, 5);
                w.put(g.table_select[1] as u32, 5);
                for &s in &g.subblock_gain {
                    w.put(s as u32, 3);
                }
            } else {
                for &t in &g.table_select {
                    w.put(t as u32, 5);
                }
                w.put(g.region0_count as u32, 4);
                w.put(g.region1_count as u32, 3);
            }
            if !lsf {
                w.put(g.preflag as u32, 1);
            }
            w.put(g.scalefac_scale as u32, 1);
            w.put(g.count1_table_b as u32, 1);
        }
    }
    assert_eq!(w.buf.len(), h.side_info_len());
    w.buf
}

/// A Layer III stream.
pub fn layer3_stream(o: &GenOptions, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    struct Planned {
        raw: [u8; 4],
        len: usize,
        side_start: usize,
        main_cap: usize,
        scfsi: [[bool; 4]; 2],
        gr: [[GranuleInfo; 2]; 2],
        main: Vec<u8>,
        begin: usize,
    }
    let mut frames: Vec<Planned> = Vec::new();
    // Main-data positions are counted in one stream of all frames' main-data areas.
    let mut slot_start = 0usize;
    let mut data_end = 0usize;
    let mut size = 0usize;
    let mut prev_block = [(0u8, false); 2];
    while frames.len() < o.frames {
        let bi = rng.range(o.bitrate.0 as u64, o.bitrate.1 as u64) as u8;
        let ext = pick_mode_ext(&mut rng, o);
        let raw = header_bytes(o, bi, rng.chance(1, 2), ext);
        let h = FrameHeader::parse(&raw).expect("generated header");
        let len = h.frame_len().unwrap();
        let nch = h.channels();
        let lsf = h.lsf();
        let ngr = if lsf { 1 } else { 2 };
        let side_start = h.data_start();
        let main_cap = len - side_start - h.side_info_len();
        let max_begin = if lsf { 255 } else { 511 };
        // Sizes vary from frame to frame so the reservoir fills and drains.
        let max_big = match (size, rng.below(4)) {
            (s, _) if s > 0 => s,
            (_, 0) => 20,
            (_, 1) => 80,
            _ => 288,
        };
        // Block types follow the legal order: normal or stop -> normal or start, start ->
        // short, short -> short or stop. Other orders are not defined well enough for
        // decoders to agree on.
        let mut blocks = [[(0u8, false); 2]; 2];
        // A run of short blocks is all mixed or all plain: ffmpeg 6.1 decodes a switch between
        // the two inside a run differently from mpg123 and this crate, and no encoder writes one.
        let mut state = prev_block;
        let same_blocks = o.same_blocks && matches!(o.mode, GenMode::Joint { .. });
        for gb in blocks.iter_mut().take(ngr) {
            for (ch, b) in gb.iter_mut().enumerate().take(nch) {
                let (bt, mixed) = if !o.short_blocks {
                    (0, false)
                } else {
                    match state[ch] {
                        (0 | 3, _) => ([0u8, 0, 1][rng.below(3) as usize], false),
                        (1, _) => (2, o.mixed_blocks && rng.chance(1, 2)),
                        (_, m) => ([2u8, 3][rng.below(2) as usize], m),
                    }
                };
                let (bt, mixed) = if ch == 1 && same_blocks {
                    state[0]
                } else {
                    (bt, mixed)
                };
                state[ch] = (bt, mixed);
                *b = (bt, bt == 2 && mixed);
            }
        }
        let mut scfsi = [[false; 4]; 2];
        if !lsf {
            for (ch, s) in scfsi.iter_mut().enumerate().take(nch) {
                if blocks[0][ch].0 != 2 && blocks[1][ch].0 != 2 {
                    for b in s.iter_mut() {
                        *b = rng.chance(1, 2);
                    }
                }
            }
        }
        let intensity = matches!(o.mode, GenMode::Joint { .. }) && ext & 1 != 0;
        let mut gr = [[GranuleInfo::default(); 2]; 2];
        let mut main = BitWriter::default();
        let mut too_long = false;
        for (gi, gb) in blocks.iter().enumerate().take(ngr) {
            for ch in 0..nch {
                let is_right = intensity && ch == 1;
                let ctx = GranuleCtx {
                    lsf,
                    gr: gi,
                    block: gb[ch],
                    scfsi: scfsi[ch],
                    is_right,
                    // The right channel of an intensity frame stops early, leaving room for
                    // intensity bands above it.
                    max_big: if is_right {
                        max_big.min(rng.below(100) as usize)
                    } else {
                        max_big
                    },
                    stuffing: o.stuffing,
                };
                let g = gen_granule(&mut rng, &h, &ctx);
                too_long |= g.info.part2_3_length > 4095;
                gr[gi][ch] = g.info;
                main.append(&g.bits);
            }
        }
        let bytes = main.buf;
        // Earliest start allowed by the reservoir; sometimes start later to vary the reach.
        let earliest = if o.reservoir {
            data_end.max(slot_start.saturating_sub(max_begin))
        } else {
            slot_start
        };
        let start = if rng.chance(1, 4) {
            rng.range(earliest as u64, slot_start as u64) as usize
        } else {
            earliest
        };
        if too_long || start + bytes.len() > slot_start + main_cap {
            // Does not fit: try this frame again, smaller.
            size = if size == 0 { 60 } else { size / 2 };
            continue;
        }
        size = 0;
        prev_block = state;
        frames.push(Planned {
            raw,
            len,
            side_start,
            main_cap,
            scfsi,
            gr,
            main: bytes.clone(),
            begin: slot_start - start,
        });
        data_end = start + bytes.len();
        slot_start += main_cap;
    }
    // Lay the main data out and write the frames.
    let mut stream = vec![0u8; slot_start];
    let mut slot = 0usize;
    for f in &frames {
        let start = slot - f.begin;
        stream[start..start + f.main.len()].copy_from_slice(&f.main);
        slot += f.main_cap;
    }
    let mut out = Vec::new();
    let mut slot = 0usize;
    for f in &frames {
        let h = FrameHeader::parse(&f.raw).unwrap();
        let side = write_side_info(&h, f.begin, &f.scfsi, &f.gr);
        let mut frame = f.raw.to_vec();
        if o.crc {
            let c = frame_crc(&f.raw, &side, side.len() * 8);
            frame.extend_from_slice(&c.to_be_bytes());
        }
        assert_eq!(frame.len(), f.side_start);
        frame.extend_from_slice(&side);
        frame.extend_from_slice(&stream[slot..slot + f.main_cap]);
        assert_eq!(frame.len(), f.len);
        out.extend_from_slice(&frame);
        slot += f.main_cap;
    }
    out
}

/// The streams `make-fixtures.sh` asks for: written to `$LJ_MP3_GEN_OUT` and decoded there by
/// the reference decoders.
pub fn corpus() -> Vec<(&'static str, Vec<u8>)> {
    let l1 = |rate, mode, crc, br: (u8, u8)| GenOptions {
        layer: Layer::I,
        sample_rate: rate,
        mode,
        crc,
        frames: 600,
        bitrate: br,
        reservoir: false,
        short_blocks: false,
        mixed_blocks: false,
        stuffing: false,
        same_blocks: true,
    };
    // Mixed blocks only where both reference decoders handle them alike: MPEG-1, and MPEG-2
    // without intensity stereo. Names ending in `_ff` are streams on which mpg123 1.32
    // disagrees with ffmpeg (and this crate); they are checked against ffmpeg alone.
    let l3 = |rate, mode, crc, br: (u8, u8), mixed| GenOptions {
        layer: Layer::III,
        sample_rate: rate,
        mode,
        crc,
        frames: 200,
        bitrate: br,
        reservoir: true,
        short_blocks: true,
        mixed_blocks: mixed,
        stuffing: false,
        same_blocks: true,
    };
    let all = GenMode::Joint { ext: 0b1111 };
    let is_only = GenMode::Joint { ext: 0b0010 };
    let ms_is = GenMode::Joint { ext: 0b1000 };
    let ms_only = GenMode::Joint { ext: 0b0100 };
    let stereo = GenMode::Stereo;
    let mono = GenMode::Mono;
    let stuffed = GenOptions {
        stuffing: true,
        ..l3(44100, stereo, false, (13, 14), true)
    };
    let diff_blocks = |rate, mode, br, mixed| GenOptions {
        same_blocks: false,
        ..l3(rate, mode, false, br, mixed)
    };
    vec![
        (
            "gen_l1_44k_stereo.mp1",
            layer1_stream(&l1(44100, stereo, false, (1, 14)), 11),
        ),
        (
            "gen_l1_48k_joint.mp1",
            layer1_stream(&l1(48000, all, false, (6, 14)), 12),
        ),
        (
            "gen_l1_32k_mono_crc.mp1",
            layer1_stream(&l1(32000, mono, true, (1, 14)), 13),
        ),
        (
            "gen_l1_44k_dual_crc.mp1",
            layer1_stream(&l1(44100, GenMode::Dual, true, (8, 14)), 14),
        ),
        (
            "gen_l1_lsf22050_joint.mp1",
            layer1_stream(&l1(22050, all, false, (4, 14)), 15),
        ),
        (
            "gen_l1_lsf16000_mono.mp1",
            layer1_stream(&l1(16000, mono, false, (1, 14)), 16),
        ),
        (
            "gen_l1_lsf24000_stereo_crc.mp1",
            layer1_stream(&l1(24000, stereo, true, (6, 14)), 17),
        ),
        (
            "gen_l3_44k_all_is.mp3",
            layer3_stream(&l3(44100, all, false, (13, 14), true), 21),
        ),
        (
            "gen_l3_48k_is.mp3",
            layer3_stream(&l3(48000, is_only, false, (13, 14), true), 22),
        ),
        (
            "gen_l3_32k_ms_is_crc.mp3",
            layer3_stream(&l3(32000, ms_is, true, (13, 14), true), 23),
        ),
        (
            "gen_l3_48k_ms.mp3",
            layer3_stream(&l3(48000, ms_only, false, (11, 14), true), 27),
        ),
        (
            "gen_l3_44k_stereo.mp3",
            layer3_stream(&l3(44100, stereo, false, (9, 14), true), 24),
        ),
        (
            "gen_l3_44k_dual.mp3",
            layer3_stream(&l3(44100, GenMode::Dual, false, (12, 14), true), 25),
        ),
        (
            "gen_l3_44k_mono_crc.mp3",
            layer3_stream(&l3(44100, mono, true, (5, 14), true), 26),
        ),
        (
            "gen_l3_lsf22050_mono.mp3",
            layer3_stream(&l3(22050, mono, false, (6, 14), true), 34),
        ),
        (
            "gen_l3_lsf24000_ms.mp3",
            layer3_stream(&l3(24000, ms_only, false, (10, 14), true), 35),
        ),
        (
            "gen_l3_lsf22050_all_is.mp3",
            layer3_stream(&l3(22050, all, false, (12, 14), false), 31),
        ),
        (
            "gen_l3_lsf16000_ms_is.mp3",
            layer3_stream(&l3(16000, ms_is, false, (12, 14), false), 33),
        ),
        (
            "gen_l3_mpeg25_11025_all_is.mp3",
            layer3_stream(&l3(11025, all, false, (12, 14), false), 41),
        ),
        (
            "gen_l3_mpeg25_12000_is.mp3",
            layer3_stream(&l3(12000, is_only, false, (12, 14), false), 42),
        ),
        (
            "gen_l3_mpeg25_8000_all_is_crc.mp3",
            layer3_stream(&l3(8000, all, true, (12, 14), false), 43),
        ),
        (
            "gen_l3_mpeg25_8000_mono.mp3",
            layer3_stream(&l3(8000, mono, false, (8, 14), false), 44),
        ),
        (
            "gen_l3_mpeg25_11025_stereo.mp3",
            layer3_stream(&l3(11025, stereo, false, (8, 14), false), 45),
        ),
        ("gen_l3_44k_stuffing_ff.mp3", layer3_stream(&stuffed, 28)),
        (
            "gen_l3_44k_all_is_diffblocks_ff.mp3",
            layer3_stream(&diff_blocks(44100, all, (13, 14), true), 51),
        ),
        (
            "gen_l3_lsf24000_ms_diffblocks_ff.mp3",
            layer3_stream(&diff_blocks(24000, ms_only, (12, 14), true), 52),
        ),
        (
            "gen_l3_lsf22050_all_is_mixed_ff.mp3",
            layer3_stream(&l3(22050, all, false, (12, 14), true), 53),
        ),
        (
            "gen_l3_lsf24000_is_crc_ff.mp3",
            layer3_stream(&l3(24000, is_only, true, (12, 14), false), 32),
        ),
        (
            "gen_l3_mpeg25_11025_stereo_mixed_ff.mp3",
            layer3_stream(&l3(11025, stereo, false, (8, 14), true), 54),
        ),
    ]
}

/// Writes [`corpus`] for `make-fixtures.sh`.
#[test]
#[ignore = "needs LJ_MP3_GEN_OUT, a folder to write to; tests/make-fixtures.sh runs it"]
fn write_generated_streams() {
    let dir = std::env::var_os("LJ_MP3_GEN_OUT").expect("LJ_MP3_GEN_OUT");
    for (name, bytes) in corpus() {
        std::fs::write(std::path::Path::new(&dir).join(name), bytes).unwrap();
    }
}
