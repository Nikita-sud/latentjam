// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A test-only ALAC encoder written from the bitstream the decoder reads, able to emit every
//! feature (escape frames, shifted bytes at any depth, any matrixing, both prediction modes, any
//! order, Rice escapes, zero runs past 65535, DSE/FIL/LFE elements, odd element layouts), plus
//! minimal MP4 and CAF writers. It mirrors the decoder's arithmetic step for step, so a round
//! trip proves the decoder inverts exactly what the format describes; the corpus from ffmpeg's
//! independent encoder (tests/fixtures.rs) checks it against another implementation.

use crate::config::AlacConfig;
use crate::predictor::sext;
use crate::rice::{
    lg3a, mask, run_k, MAX_PREFIX_16, MAX_PREFIX_32, MMULSHIFT, N_MAX_MEAN_CLAMP, N_MEAN_CLAMP_VAL,
    QB, QBSHIFT,
};

pub struct BitWriter {
    buf: Vec<u8>,
    bits: usize,
}

impl BitWriter {
    pub fn new() -> Self {
        BitWriter {
            buf: Vec::new(),
            bits: 0,
        }
    }

    pub fn write(&mut self, v: u64, n: u32) {
        for i in (0..n).rev() {
            // Callers pad with more than 64 zero bits at a time.
            let bit = v.checked_shr(i).unwrap_or(0) & 1;
            if self.bits.is_multiple_of(8) {
                self.buf.push(0);
            }
            if bit != 0 {
                let last = self.buf.len() - 1;
                self.buf[last] |= 0x80 >> (self.bits % 8);
            }
            self.bits += 1;
        }
    }

    pub fn ones(&mut self, n: u32) {
        for _ in 0..n {
            self.write(1, 1);
        }
    }

    pub fn align(&mut self) {
        while !self.bits.is_multiple_of(8) {
            self.write(0, 1);
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }
}

/// How one channel of an element is predicted and coded.
#[derive(Clone, Debug)]
pub struct ChanOpts {
    pub mode: u32,
    pub den: u32,
    pub pb_factor: u32,
    /// Initial coefficients; the count is the predictor order (31 = integrator).
    pub coefs: Vec<i16>,
    /// Code every n-th value with the Rice escape even when it is short (0 = never).
    pub escape_every: usize,
}

impl Default for ChanOpts {
    fn default() -> Self {
        ChanOpts {
            mode: 0,
            den: 9,
            pb_factor: 4,
            coefs: vec![160, -190, 170, -130, 80, -25, 0, 0],
            escape_every: 0,
        }
    }
}

/// Options of one SCE/LFE/CPE element.
#[derive(Clone, Debug, Default)]
pub struct ElemOpts {
    pub escape: bool,
    pub shift: u32,
    pub mix_bits: u32,
    pub mix_res: i32,
    /// Write the partial-frame count even when the frame is full.
    pub force_partial: bool,
    /// Leave the partial-frame count out (the decoder keeps the previous element's).
    pub no_partial: bool,
    pub u: ChanOpts,
    pub v: ChanOpts,
}

/// One element of a frame.
#[derive(Clone, Debug)]
pub enum Elem {
    /// One channel (`lfe`: tag LFE instead of SCE).
    Single { ch: usize, lfe: bool },
    /// Two channels.
    Pair { ch: usize },
    /// Data stream element with these bytes (`align`: byte-align before them).
    Data { bytes: Vec<u8>, align: bool },
    /// Fill element of this many bytes.
    Fill(usize),
}

/// The element layout ALAC encoders use for each channel count (bitstream order).
pub fn standard_layout(channels: usize) -> Vec<Elem> {
    use Elem::*;
    let s = |ch| Single { ch, lfe: false };
    let l = |ch| Single { ch, lfe: true };
    let p = |ch| Pair { ch };
    match channels {
        1 => vec![s(0)],
        2 => vec![p(0)],
        3 => vec![s(0), p(1)],
        4 => vec![s(0), p(1), s(3)],
        5 => vec![s(0), p(1), p(3)],
        6 => vec![s(0), p(1), p(3), l(5)],
        7 => vec![s(0), p(1), p(3), s(5), l(6)],
        _ => vec![s(0), p(1), p(3), p(5), l(7)],
    }
}

pub fn cookie(cfg: &AlacConfig) -> Vec<u8> {
    let mut c = cfg.frame_length.to_be_bytes().to_vec();
    c.extend_from_slice(&[
        cfg.compatible_version,
        cfg.bit_depth,
        cfg.pb,
        cfg.mb,
        cfg.kb,
        cfg.num_channels,
    ]);
    c.extend_from_slice(&cfg.max_run.to_be_bytes());
    c.extend_from_slice(&cfg.max_frame_bytes.to_be_bytes());
    c.extend_from_slice(&cfg.avg_bit_rate.to_be_bytes());
    c.extend_from_slice(&cfg.sample_rate.to_be_bytes());
    c
}

pub fn config(frame_length: u32, bit_depth: u8, channels: u8, rate: u32) -> AlacConfig {
    AlacConfig {
        frame_length,
        compatible_version: 0,
        bit_depth,
        pb: 40,
        mb: 10,
        kb: 14,
        num_channels: channels,
        max_run: 255,
        max_frame_bytes: 0,
        avg_bit_rate: 0,
        sample_rate: rate,
        channel_layout_tag: None,
    }
}

fn denhalf(den: u32) -> i32 {
    if den == 0 {
        0
    } else {
        1i32 << (den - 1)
    }
}

/// The encoder side of the predictor: residuals from samples `x` (already within `chanbits`).
fn lpc_encode(x: &[i32], coefs0: &[i16], chanbits: u32, den: u32) -> Vec<i32> {
    let n = x.len();
    let num = coefs0.len();
    let mut pc = vec![0i32; n];
    if n == 0 {
        return pc;
    }
    pc[0] = x[0];
    if num == 0 {
        pc.copy_from_slice(x);
        return pc;
    }
    if num == 31 {
        for j in 1..n {
            pc[j] = sext(x[j].wrapping_sub(x[j - 1]), chanbits);
        }
        return pc;
    }
    let mut coefs = coefs0.to_vec();
    for j in 1..=num.min(n - 1) {
        pc[j] = sext(x[j].wrapping_sub(x[j - 1]), chanbits);
    }
    let lim = num + 1;
    let half = denhalf(den);
    for j in lim..n {
        let top = x[j - lim];
        let mut sum1 = 0i32;
        for k in 0..num {
            sum1 =
                sum1.wrapping_add((coefs[k] as i32).wrapping_mul(x[j - 1 - k].wrapping_sub(top)));
        }
        let pred = top.wrapping_add(sum1.wrapping_add(half) >> den);
        let del = sext(x[j].wrapping_sub(pred), chanbits);
        pc[j] = del;
        let mut del0 = del;
        let sg = del.signum();
        if sg > 0 {
            for k in (0..num).rev() {
                let dd = top.wrapping_sub(x[j - 1 - k]);
                let sgn = dd.signum();
                coefs[k] = coefs[k].wrapping_sub(sgn as i16);
                del0 =
                    del0.wrapping_sub(((num - k) as i32).wrapping_mul(sgn.wrapping_mul(dd) >> den));
                if del0 <= 0 {
                    break;
                }
            }
        } else if sg < 0 {
            for k in (0..num).rev() {
                let dd = top.wrapping_sub(x[j - 1 - k]);
                let sgn = dd.signum();
                coefs[k] = coefs[k].wrapping_add(sgn as i16);
                del0 = del0
                    .wrapping_sub(((num - k) as i32).wrapping_mul((-sgn).wrapping_mul(dd) >> den));
                if del0 >= 0 {
                    break;
                }
            }
        }
    }
    pc
}

fn residuals(x: &[i32], o: &ChanOpts, chanbits: u32) -> Vec<i32> {
    let e = lpc_encode(x, &o.coefs, chanbits, o.den);
    if o.mode == 0 {
        return e;
    }
    // The decoder integrates first, then predicts: difference the prediction residual.
    let mut pc = e.clone();
    for j in 1..e.len() {
        pc[j] = sext(e[j].wrapping_sub(e[j - 1]), chanbits);
    }
    pc
}

fn zigzag(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

/// Writes one value with `dyn_get_32bit`'s code.
fn put_32(w: &mut BitWriter, n: u32, k: u32, m: u32, maxbits: u32, force_escape: bool) {
    let q = if k <= 1 { n as u64 } else { (n / m) as u64 };
    if force_escape || q >= MAX_PREFIX_32 as u64 {
        w.ones(MAX_PREFIX_32);
        w.write(n as u64, maxbits);
        return;
    }
    w.ones(q as u32);
    w.write(0, 1);
    if k > 1 {
        let r = n % m;
        if r == 0 {
            w.write(0, k - 1);
        } else {
            w.write((r + 1) as u64, k);
        }
    }
}

/// Writes one zero-run length with `dyn_get`'s code.
fn put_16(w: &mut BitWriter, n: u32, k: u32, m: u32) {
    if m == 0 || n / m >= MAX_PREFIX_16 {
        w.ones(MAX_PREFIX_16);
        w.write(n as u64, 16);
        return;
    }
    w.ones(n / m);
    w.write(0, 1);
    let r = n % m;
    if r == 0 {
        w.write(0, k.saturating_sub(1));
    } else {
        w.write((r + 1) as u64, k);
    }
}

/// The encoder side of `dyn_decomp`. `None` when a value cannot be coded (an i32::MIN residual
/// in a channel of 32 or more bits). `ffmpeg_mean`: see [`Encoder`].
#[allow(clippy::too_many_arguments)]
fn dyn_comp(
    w: &mut BitWriter,
    pc: &[i32],
    max_size: u32,
    mb0: u32,
    pb: u32,
    kb: u32,
    escape_every: usize,
    ffmpeg_mean: bool,
) -> Option<()> {
    assert!(kb >= 1, "the test encoder needs kb >= 1");
    let wb = mask(kb);
    let num = pc.len();
    let mut mb = mb0;
    let mut zmode = 0u32;
    let mut c = 0usize;
    while c < num {
        let k = lg3a(mb >> QBSHIFT).min(kb);
        let m = mask(k);
        let v = pc[c];
        if max_size >= 32 && v == i32::MIN {
            return None;
        }
        let zz = zigzag(v);
        let n = zz
            .checked_sub(zmode)
            .expect("a zero run is always followed by a nonzero value");
        let force = escape_every > 0 && c % escape_every == escape_every - 1;
        put_32(w, n, k, m, max_size, force);
        c += 1;
        mb = pb
            .wrapping_mul(n.wrapping_add(zmode))
            .wrapping_add(mb)
            .wrapping_sub(pb.wrapping_mul(mb) >> QBSHIFT);
        if n > N_MAX_MEAN_CLAMP || (ffmpeg_mean && zz > N_MAX_MEAN_CLAMP) {
            mb = N_MEAN_CLAMP_VAL;
        }
        zmode = 0;
        if (mb << MMULSHIFT) < QB && c < num {
            zmode = 1;
            let k = run_k(mb);
            let mz = mask(k) & wb;
            let mut run = 0usize;
            while c + run < num && pc[c + run] == 0 && run < 65535 {
                run += 1;
            }
            put_16(w, run as u32, k, mz);
            c += run;
            if run >= 65535 {
                zmode = 0;
            }
            mb = 0;
        }
    }
    Some(())
}

fn write_params(w: &mut BitWriter, o: &ChanOpts) {
    w.write(((o.mode << 4) | o.den) as u64, 8);
    w.write(((o.pb_factor << 5) | o.coefs.len() as u32) as u64, 8);
    for &c in &o.coefs {
        w.write(c as u16 as u64, 16);
    }
}

pub struct Encoder {
    pub cfg: AlacConfig,
    /// Write as ffmpeg's encoder does where it leaves the format: the mean is cut by the value
    /// itself, not by the value less one that is written after a run of zeros.
    pub ffmpeg_mean: bool,
}

impl Encoder {
    pub fn new(cfg: AlacConfig) -> Self {
        Encoder {
            cfg,
            ffmpeg_mean: false,
        }
    }

    /// Encodes `n` frames of interleaved samples (bitstream channel order) with `layout`;
    /// `opts(i)` gives the options of element `i`.
    pub fn frame(&self, x: &[i32], layout: &[Elem], opts: &dyn Fn(usize) -> ElemOpts) -> Vec<u8> {
        let cfg = &self.cfg;
        let nch = cfg.num_channels as usize;
        let n = x.len() / nch;
        assert!(n <= cfg.frame_length as usize);
        let depth = cfg.bit_depth as u32;
        let col = |c: usize| -> Vec<i32> { (0..n).map(|i| x[i * nch + c]).collect() };
        let mut w = BitWriter::new();
        for (ei, e) in layout.iter().enumerate() {
            let o = opts(ei);
            match e {
                Elem::Data { bytes, align } => {
                    w.write(4, 3);
                    w.write(0, 4);
                    w.write(*align as u64, 1);
                    let len = bytes.len();
                    assert!(len <= 255 + 255);
                    if len >= 255 {
                        w.write(255, 8);
                        w.write((len - 255) as u64, 8);
                    } else {
                        w.write(len as u64, 8);
                    }
                    if *align {
                        w.align();
                    }
                    for &b in bytes {
                        w.write(b as u64, 8);
                    }
                }
                Elem::Fill(len) => {
                    w.write(6, 3);
                    if *len >= 15 {
                        w.write(15, 4);
                        w.write((*len - 14) as u64, 8);
                    } else {
                        w.write(*len as u64, 4);
                    }
                    for i in 0..*len {
                        w.write((i * 37) as u64 & 0xFF, 8);
                    }
                }
                Elem::Single { ch, lfe } => {
                    let tag = if *lfe { 3 } else { 0 };
                    let xs = col(*ch);
                    self.element(&mut w, tag, &[xs], n, depth, &o);
                }
                Elem::Pair { ch } => {
                    let l = col(*ch);
                    let r = col(*ch + 1);
                    self.element(&mut w, 1, &[l, r], n, depth, &o);
                }
            }
        }
        w.write(7, 3);
        w.align();
        w.into_bytes()
    }

    fn element(
        &self,
        w: &mut BitWriter,
        tag: u32,
        chans: &[Vec<i32>],
        n: usize,
        depth: u32,
        o: &ElemOpts,
    ) {
        let pair = chans.len() == 2;
        let partial = !o.no_partial && (o.force_partial || n != self.cfg.frame_length as usize);
        let shift = o.shift * 8;
        // Try the compressed form; fall back to escape when a value cannot be coded.
        if !o.escape {
            let mut body = BitWriter::new();
            if self.compressed(&mut body, chans, n, depth, o).is_some() {
                header(w, tag, partial, o.shift, false, n);
                let bytes_bits = body.bits;
                let bytes = body.into_bytes();
                // Append the body bit by bit.
                for i in 0..bytes_bits {
                    w.write(((bytes[i / 8] >> (7 - i % 8)) & 1) as u64, 1);
                }
                return;
            }
        }
        // Escape: SCE samples take `depth - shift` bits (as Apple's decoder reads them); the
        // test only uses shift 0 here.
        header(w, tag, partial, if o.escape { o.shift } else { 0 }, true, n);
        let bits = if pair {
            depth
        } else {
            depth - if o.escape { shift } else { 0 }
        };
        for i in 0..n {
            for c in chans {
                w.write(c[i] as u32 as u64 & mask(bits) as u64, bits);
            }
        }
    }

    fn compressed(
        &self,
        w: &mut BitWriter,
        chans: &[Vec<i32>],
        n: usize,
        depth: u32,
        o: &ElemOpts,
    ) -> Option<()> {
        let pair = chans.len() == 2;
        let shift = o.shift * 8;
        let chan_bits = depth - shift + pair as u32;
        let lo_mask = mask(shift) as i32;
        let hi: Vec<Vec<i32>> = chans
            .iter()
            .map(|c| c.iter().map(|&v| v >> shift).collect())
            .collect();
        let lo: Vec<Vec<i32>> = chans
            .iter()
            .map(|c| c.iter().map(|&v| v & lo_mask).collect())
            .collect();
        let (u, v): (Vec<i32>, Vec<i32>) = if pair {
            let mb = o.mix_bits.min(31);
            if o.mix_res != 0 {
                let v: Vec<i32> = (0..n).map(|i| hi[0][i].wrapping_sub(hi[1][i])).collect();
                let u: Vec<i32> = (0..n)
                    .map(|i| {
                        sext(
                            hi[1][i].wrapping_add(o.mix_res.wrapping_mul(v[i]) >> mb),
                            chan_bits,
                        )
                    })
                    .collect();
                (u, v.into_iter().map(|x| sext(x, chan_bits)).collect())
            } else {
                (hi[0].clone(), hi[1].clone())
            }
        } else {
            (hi[0].clone(), Vec::new())
        };
        let pu = residuals(&u, &o.u, chan_bits);
        let pv = if pair {
            residuals(&v, &o.v, chan_bits)
        } else {
            Vec::new()
        };
        let cfg = &self.cfg;
        if pair {
            w.write(o.mix_bits as u64, 8);
            w.write(o.mix_res as u8 as u64, 8);
        } else {
            w.write(0, 16);
        }
        write_params(w, &o.u);
        if pair {
            write_params(w, &o.v);
        }
        if shift != 0 {
            for i in 0..n {
                for l in &lo {
                    w.write(l[i] as u32 as u64, shift);
                }
            }
        }
        let pbu = cfg.pb as u32 * o.u.pb_factor / 4;
        dyn_comp(
            w,
            &pu,
            chan_bits,
            cfg.mb as u32,
            pbu,
            cfg.kb as u32,
            o.u.escape_every,
            self.ffmpeg_mean,
        )?;
        if pair {
            let pbv = cfg.pb as u32 * o.v.pb_factor / 4;
            dyn_comp(
                w,
                &pv,
                chan_bits,
                cfg.mb as u32,
                pbv,
                cfg.kb as u32,
                o.v.escape_every,
                self.ffmpeg_mean,
            )?;
        }
        Some(())
    }
}

fn header(w: &mut BitWriter, tag: u32, partial: bool, shift: u32, escape: bool, n: usize) {
    w.write(tag as u64, 3);
    w.write(0, 4);
    w.write(0, 12);
    w.write(
        ((partial as u32) << 3 | shift << 1 | escape as u32) as u64,
        4,
    );
    if partial {
        w.write(n as u64, 32);
    }
}

// ---- Containers ----

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
}

fn full(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; 4];
    b.extend_from_slice(body);
    bx(kind, &b)
}

fn be32(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

/// Options of a test M4A.
#[derive(Clone, Debug, Default)]
pub struct Mp4Opts {
    /// `iTunSMPB` text, if any.
    pub smpb: Option<String>,
    /// One edit: (segment duration in the movie timescale 1000, media time).
    pub edit: Option<(u32, i32)>,
    /// Write the samples as movie fragments of this many packets each.
    pub fragment: Option<usize>,
    /// Wrap the cookie in a QuickTime version 1 sound description with a `wave` atom.
    pub quicktime_wave: bool,
    /// Timescale other than the sample rate.
    pub timescale: Option<u32>,
}

/// A whole M4A file with ALAC `packets` (durations in samples).
pub fn mp4(cfg: &AlacConfig, packets: &[Vec<u8>], durations: &[u32], o: &Mp4Opts) -> Vec<u8> {
    let ts = o.timescale.unwrap_or(cfg.sample_rate);
    let durs: Vec<u32> = durations
        .iter()
        .map(|&d| (d as u64 * ts as u64 / cfg.sample_rate as u64) as u32)
        .collect();
    let ck = cookie(cfg);
    let mut ext = Vec::new();
    let version = if o.quicktime_wave { 1u16 } else { 0 };
    if o.quicktime_wave {
        let mut alac_atom = vec![0u8; 4];
        alac_atom.extend_from_slice(&ck);
        let wave = bx(
            b"wave",
            &[bx(b"frma", b"alac"), bx(b"alac", &alac_atom), vec![0; 8]].concat(),
        );
        ext.extend_from_slice(&be32(&[cfg.frame_length, 0, 0, 0]));
        ext.extend_from_slice(&wave);
    } else {
        ext.extend_from_slice(&full(b"alac", &ck));
    }
    let mut entry = vec![0u8; 6];
    entry.extend_from_slice(&1u16.to_be_bytes());
    entry.extend_from_slice(&version.to_be_bytes());
    entry.extend_from_slice(&[0; 6]);
    entry.extend_from_slice(&(cfg.num_channels as u16).to_be_bytes());
    entry.extend_from_slice(&(cfg.bit_depth as u16).to_be_bytes());
    entry.extend_from_slice(&[0; 4]);
    entry.extend_from_slice(&((cfg.sample_rate.min(65535)) << 16).to_be_bytes());
    entry.extend_from_slice(&ext);
    let stsd = full(b"stsd", &[be32(&[1]), bx(b"alac", &entry)].concat());

    let ftyp = bx(b"ftyp", b"M4A \0\0\0\0M4A mp42isom");
    let total: u64 = durs.iter().map(|&d| d as u64).sum();
    let udta = o.smpb.as_ref().map(|t| {
        let item = bx(
            b"----",
            &[
                full(b"mean", b"com.apple.iTunes"),
                full(b"name", b"iTunSMPB"),
                bx(b"data", &[be32(&[1, 0]), t.as_bytes().to_vec()].concat()),
            ]
            .concat(),
        );
        bx(
            b"udta",
            &full(
                b"meta",
                &[full(b"hdlr", &[0; 21]), bx(b"ilst", &item)].concat(),
            ),
        )
    });
    let edts = o.edit.map(|(seg, mt)| {
        bx(
            b"edts",
            &full(b"elst", &be32(&[1, seg, mt as u32, 0x10000])),
        )
    });

    let make_moov = |stbl: Vec<u8>, mvex: Option<Vec<u8>>| -> Vec<u8> {
        let mdia = [
            full(b"mdhd", &be32(&[0, 0, ts, total as u32, 0])),
            full(
                b"hdlr",
                &[be32(&[0]), b"soun".to_vec(), vec![0; 13]].concat(),
            ),
            bx(b"minf", &bx(b"stbl", &stbl)),
        ]
        .concat();
        let trak = bx(
            b"trak",
            &[
                full(b"tkhd", &be32(&[0, 0, 1, 0, 0])),
                edts.clone().unwrap_or_default(),
                bx(b"mdia", &mdia),
            ]
            .concat(),
        );
        bx(
            b"moov",
            &[
                full(b"mvhd", &be32(&[0, 0, 1000, 0, 0x10000])),
                trak,
                mvex.unwrap_or_default(),
                udta.clone().unwrap_or_default(),
            ]
            .concat(),
        )
    };

    if let Some(per) = o.fragment {
        let stbl = [
            stsd.clone(),
            full(b"stts", &be32(&[0])),
            full(b"stsc", &be32(&[0])),
            full(b"stsz", &be32(&[0, 0])),
            full(b"stco", &be32(&[0])),
        ]
        .concat();
        let mvex = bx(b"mvex", &full(b"trex", &be32(&[1, 1, 0, 0, 0])));
        let mut out = [ftyp, make_moov(stbl, Some(mvex))].concat();
        for (fi, chunk) in packets.chunks(per.max(1)).enumerate() {
            let first = fi * per.max(1);
            let mut trun_body = be32(&[chunk.len() as u32, 0]);
            for (k, p) in chunk.iter().enumerate() {
                trun_body.extend_from_slice(&be32(&[durs[first + k], p.len() as u32]));
            }
            let make = |off: u32| {
                let mut tb = trun_body.clone();
                tb[4..8].copy_from_slice(&off.to_be_bytes());
                bx(
                    b"moof",
                    &[
                        full(b"mfhd", &be32(&[fi as u32 + 1])),
                        bx(
                            b"traf",
                            &[
                                {
                                    let mut b = vec![0, 2, 0, 0];
                                    b.extend_from_slice(&be32(&[1]));
                                    bx(b"tfhd", &b)
                                },
                                {
                                    let mut b = vec![0, 0, 3, 1];
                                    b.extend_from_slice(&tb);
                                    bx(b"trun", &b)
                                },
                            ]
                            .concat(),
                        ),
                    ]
                    .concat(),
                )
            };
            let len = make(0).len();
            out.extend_from_slice(&make(len as u32 + 8));
            out.extend_from_slice(&bx(b"mdat", &chunk.concat()));
        }
        return out;
    }

    let make_stbl = |data_start: u32| {
        let mut stsz = be32(&[0, packets.len() as u32]);
        stsz.extend(packets.iter().flat_map(|p| (p.len() as u32).to_be_bytes()));
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for &d in &durs {
            match runs.last_mut() {
                Some(r) if r.1 == d => r.0 += 1,
                _ => runs.push((1, d)),
            }
        }
        let mut stts = be32(&[runs.len() as u32]);
        for (c, d) in runs {
            stts.extend_from_slice(&be32(&[c, d]));
        }
        [
            stsd.clone(),
            full(b"stts", &stts),
            full(b"stsc", &be32(&[1, 1, packets.len().max(1) as u32, 1])),
            full(b"stsz", &stsz),
            full(b"stco", &be32(&[1, data_start])),
        ]
        .concat()
    };
    let probe = make_moov(make_stbl(0), None);
    let start = (ftyp.len() + probe.len() + 8) as u32;
    [
        ftyp,
        make_moov(make_stbl(start), None),
        bx(b"mdat", &packets.concat()),
    ]
    .concat()
}

fn ber(mut v: u64, out: &mut Vec<u8>) {
    let mut tmp = vec![(v & 0x7F) as u8];
    v >>= 7;
    while v > 0 {
        tmp.push((v & 0x7F) as u8 | 0x80);
        v >>= 7;
    }
    tmp.reverse();
    out.extend_from_slice(&tmp);
}

/// A CAF file with ALAC `packets` of `frame_length` frames each (the last may be shorter);
/// `priming`/`remainder` go into the packet table.
pub fn caf(
    cfg: &AlacConfig,
    packets: &[Vec<u8>],
    valid: u64,
    priming: u32,
    remainder: u32,
) -> Vec<u8> {
    let chunk = |kind: &[u8; 4], body: &[u8]| {
        let mut v = kind.to_vec();
        v.extend_from_slice(&(body.len() as i64).to_be_bytes());
        v.extend_from_slice(body);
        v
    };
    let mut desc = (cfg.sample_rate as f64).to_be_bytes().to_vec();
    desc.extend_from_slice(b"alac");
    desc.extend_from_slice(&be32(&[1, 0, cfg.frame_length, cfg.num_channels as u32, 0]));
    let mut pakt = (packets.len() as i64).to_be_bytes().to_vec();
    pakt.extend_from_slice(&(valid as i64).to_be_bytes());
    pakt.extend_from_slice(&(priming as i32).to_be_bytes());
    pakt.extend_from_slice(&(remainder as i32).to_be_bytes());
    for p in packets {
        ber(p.len() as u64, &mut pakt);
    }
    let mut data = vec![0u8; 4];
    data.extend_from_slice(&packets.concat());
    [
        b"caff\x00\x01\x00\x00".to_vec(),
        chunk(b"desc", &desc),
        chunk(b"kuki", &cookie(cfg)),
        chunk(b"free", &[0; 5]),
        chunk(b"pakt", &pakt),
        chunk(b"data", &data),
    ]
    .concat()
}
