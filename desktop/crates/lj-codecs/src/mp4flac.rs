// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! FLAC in MP4 ("Encapsulation of FLAC in ISO Base Media File Format", the `fLaC` sample entry
//! with its `dfLa` box): every sample is one FLAC frame, decoded by
//! [`flac::FrameDecoder`](crate::flac::FrameDecoder), so the output is the native FLAC
//! decoder's bit for bit. Positions come from the sample table (`stts`), seeking is exact (FLAC
//! frames are independent), and an edit list or iTunSMPB trims the start and end as for the
//! other MP4 codecs (`lj_mp4::Gapless`).

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_core::{Decoder, Error, PcmFormat, Result};
use lj_mp4::Mp4Demuxer;

use crate::flac::FrameDecoder;
use crate::{landed_ms, ms_to_frame, NOT_OUR_FORMAT};

/// The longest FLAC frame: its block size is a 16-bit number plus one.
const MAX_BLOCK: u64 = 1 << 16;

/// Reads a FLAC track of an MP4 file frame by frame.
pub struct Mp4FlacReader<R> {
    src: Mp4Demuxer<R>,
    dec: FrameDecoder,
    rate: u32,
    channels: usize,
    timescale: u32,
    /// Leading packets that lie wholly in the file.
    usable: usize,
    /// Raw samples dropped at the start (gapless).
    start_trim: u64,
    /// Frames played.
    total: u64,
    next: usize,
    /// Raw sample position below which decoded samples are dropped (after a seek).
    skip_to: u64,
    buf: Vec<u8>,
    raw: Vec<i32>,
}

impl<R: Read + Seek> Mp4FlacReader<R> {
    /// Takes the demuxer when its audio track is FLAC; `Unsupported(NOT_OUR_FORMAT)` otherwise.
    pub fn new(src: Mp4Demuxer<R>) -> Result<Self> {
        let t = src.track();
        let Some(meta) = t.entry.flac_metadata() else {
            return Err(Error::Unsupported(NOT_OUR_FORMAT.into()));
        };
        let dec = FrameDecoder::from_metadata(meta)?;
        let info = *dec.info();
        if info.sample_rate == 0 || info.channels == 0 {
            return Err(Error::Unsupported("FLAC in MP4: no sample rate".into()));
        }
        let timescale = if t.timescale == 0 {
            info.sample_rate
        } else {
            t.timescale
        };
        let trims = t.gapless.map_or((0, 0), |g| (g.start_trim, g.end_trim));
        let count = src.packet_count();
        let usable = (0..count).take_while(|&i| src.packet_in_file(i)).count();
        let mut r = Mp4FlacReader {
            rate: info.sample_rate,
            channels: info.channels as usize,
            timescale,
            usable,
            start_trim: 0,
            total: 0,
            next: 0,
            skip_to: 0,
            buf: Vec::new(),
            raw: Vec::new(),
            dec,
            src,
        };
        let full = r.to_samples(r.src.total_duration());
        let start = r.to_samples(trims.0).min(full);
        let mut stop = full.saturating_sub(r.to_samples(trims.1)).max(start);
        if usable < count {
            let cut = r.src.packet(usable).map_or(full, |p| r.to_samples(p.time));
            stop = stop.min(cut).max(start);
        }
        r.start_trim = start;
        r.total = stop - start;
        Ok(r)
    }

    fn to_samples(&self, t: u64) -> u64 {
        if self.timescale == self.rate {
            t
        } else {
            u64::try_from(t as u128 * self.rate as u128 / self.timescale as u128)
                .unwrap_or(u64::MAX)
        }
    }

    fn to_time(&self, s: u64) -> u64 {
        if self.timescale == self.rate {
            s
        } else {
            u64::try_from(s as u128 * self.timescale as u128 / self.rate as u128)
                .unwrap_or(u64::MAX)
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn bits_per_sample(&self) -> u32 {
        self.dec.info().bits_per_sample
    }

    /// Frames this reader plays from start to end.
    pub fn total_frames(&self) -> u64 {
        self.total
    }

    /// The next block as exact integers, interleaved. `Ok(0)` at the end.
    pub fn read_block(&mut self, out: &mut Vec<i32>) -> Result<usize> {
        let end = self.start_trim + self.total;
        let ch = self.channels;
        loop {
            out.clear();
            if self.next >= self.usable {
                return Ok(0);
            }
            let i = self.next;
            let Some(p) = self.src.packet(i) else {
                return Ok(0);
            };
            let s = self.to_samples(p.time);
            if s >= end {
                self.next = self.usable;
                return Ok(0);
            }
            self.src.read_packet(i, &mut self.buf)?;
            self.next += 1;
            let n = match self.dec.decode(&self.buf, &mut self.raw) {
                Ok(f) => f.frames,
                Err(_) => {
                    // A damaged frame: silence for the time the sample table gives it, which
                    // may be damaged too.
                    let n = self.to_samples(p.duration as u64).min(MAX_BLOCK) as usize;
                    self.raw.clear();
                    self.raw.resize(n * ch, 0);
                    n
                }
            };
            let lo = s.max(self.start_trim).max(self.skip_to);
            let hi = s.saturating_add(n as u64).min(end);
            if lo >= hi {
                continue;
            }
            let (a, b) = ((lo - s) as usize, (hi - s) as usize);
            out.extend_from_slice(&self.raw[a * ch..b * ch]);
            return Ok(b - a);
        }
    }

    /// Moves so that the next block starts exactly at frame `frame` (clamped to the end).
    pub fn seek_frame(&mut self, frame: u64) -> Result<u64> {
        let target = frame.min(self.total);
        let raw = target + self.start_trim;
        self.skip_to = raw;
        if target >= self.total {
            self.next = self.usable;
            return Ok(self.total);
        }
        match self.src.packet_at(self.to_time(raw)) {
            Some(mut i) => {
                while i > 0
                    && self
                        .src
                        .packet(i)
                        .is_some_and(|p| self.to_samples(p.time) > raw)
                {
                    i -= 1;
                }
                self.next = i;
            }
            None => self.next = self.usable,
        }
        Ok(target)
    }
}

/// `lj_core::Decoder` over [`Mp4FlacReader`]: `f32` = integer / 2^(bits-1), as native FLAC.
pub struct Mp4FlacDecoder<R> {
    reader: Mp4FlacReader<R>,
    ints: Vec<i32>,
    scale: f32,
}

impl<R: Read + Seek> Mp4FlacDecoder<R> {
    pub fn new(reader: Mp4FlacReader<R>) -> Self {
        let bits = reader.bits_per_sample().clamp(4, 32);
        Mp4FlacDecoder {
            reader,
            ints: Vec::new(),
            scale: 1.0 / (1u64 << (bits - 1)) as f32,
        }
    }
}

impl<R: Read + Seek + Send> Decoder for Mp4FlacDecoder<R> {
    fn format(&self) -> PcmFormat {
        PcmFormat {
            sample_rate: self.reader.rate,
            channels: self.reader.channels as u16,
        }
    }

    fn duration_ms(&self) -> Option<u64> {
        Some(landed_ms(self.reader.total, self.reader.rate))
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        let n = self.reader.read_block(&mut self.ints)?;
        out.clear();
        out.extend(self.ints.iter().map(|&s| s as f32 * self.scale));
        Ok(n)
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let rate = self.reader.rate;
        let s = self.reader.seek_frame(ms_to_frame(ms, rate))?;
        Ok(landed_ms(s, rate))
    }
}

/// Opens `path` when it is an MP4 whose audio track is FLAC; `Unsupported(NOT_OUR_FORMAT)`
/// for any other file (other MP4 codecs included).
pub fn open(path: &Path) -> Result<Mp4FlacDecoder<File>> {
    Ok(Mp4FlacDecoder::new(reader_from(File::open(path)?)?))
}

/// [`open`] for any reader.
pub fn reader_from<R: Read + Seek>(mut r: R) -> Result<Mp4FlacReader<R>> {
    if !lj_mp4::sniff_reader(&mut r)? {
        return Err(Error::Unsupported(NOT_OUR_FORMAT.into()));
    }
    let d = match Mp4Demuxer::new(r) {
        Ok(d) => d,
        Err(Error::Unsupported(_)) => return Err(Error::Unsupported(NOT_OUR_FORMAT.into())),
        Err(e) => return Err(e),
    };
    Mp4FlacReader::new(d)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::flac::testenc::*;

    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    fn full(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        bx(kind, &[&[0, 0, 0, 0][..], body].concat())
    }

    fn be32(v: &[u32]) -> Vec<u8> {
        v.iter().flat_map(|x| x.to_be_bytes()).collect()
    }

    /// An MP4 with one `fLaC` track: `packets` with their durations, an optional edit
    /// (segment duration at movie timescale 1000, media time).
    fn mp4(
        si: &[u8],
        rate: u32,
        ch: u16,
        packets: &[Vec<u8>],
        durs: &[u32],
        edit: Option<(u32, u32)>,
    ) -> Vec<u8> {
        let mut dfla = vec![0x80, 0, 0, 34];
        dfla.extend_from_slice(si);
        let mut entry = vec![0u8; 6];
        entry.extend_from_slice(&1u16.to_be_bytes());
        entry.extend_from_slice(&[0; 8]);
        entry.extend_from_slice(&ch.to_be_bytes());
        entry.extend_from_slice(&16u16.to_be_bytes());
        entry.extend_from_slice(&[0; 4]);
        entry.extend_from_slice(&(rate.min(65535) << 16).to_be_bytes());
        entry.extend_from_slice(&full(b"dfLa", &dfla));
        let stsd = full(b"stsd", &[be32(&[1]), bx(b"fLaC", &entry)].concat());
        let total: u64 = durs.iter().map(|&d| d as u64).sum();
        let edts = edit.map(|(seg, mt)| bx(b"edts", &full(b"elst", &be32(&[1, seg, mt, 0x10000]))));
        let stbl = |start: u32| {
            let mut stsz = be32(&[0, packets.len() as u32]);
            stsz.extend(packets.iter().flat_map(|p| (p.len() as u32).to_be_bytes()));
            let mut stts = be32(&[durs.len() as u32]);
            for &d in durs {
                stts.extend(be32(&[1, d]));
            }
            [
                stsd.clone(),
                full(b"stts", &stts),
                full(b"stsc", &be32(&[1, 1, packets.len() as u32, 1])),
                full(b"stsz", &stsz),
                full(b"stco", &be32(&[1, start])),
            ]
            .concat()
        };
        let moov = |start: u32| {
            let mdia = [
                full(b"mdhd", &be32(&[0, 0, rate, total as u32, 0])),
                full(
                    b"hdlr",
                    &[be32(&[0]), b"soun".to_vec(), vec![0; 13]].concat(),
                ),
                bx(b"minf", &bx(b"stbl", &stbl(start))),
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
                &[full(b"mvhd", &be32(&[0, 0, 1000, 0, 0x10000])), trak].concat(),
            )
        };
        let ftyp = bx(b"ftyp", b"isom\0\0\0\0isomiso2mp41");
        let start = (ftyp.len() + moov(0).len() + 8) as u32;
        [ftyp, moov(start), bx(b"mdat", &packets.concat())].concat()
    }

    /// Frames of varying block sizes (a variable-blocksize stream), the native file and the
    /// whole decode.
    #[allow(clippy::type_complexity)]
    fn stream_and_frames() -> (Vec<u8>, Vec<Vec<u8>>, Vec<u32>, Vec<i32>, Vec<u8>) {
        let mut rng = Rng(11);
        let mut frames = Vec::new();
        let mut durs = Vec::new();
        let mut all = vec![Vec::new(), Vec::new()];
        let mut at = 0u64;
        for i in 0..30 {
            let n = [4096usize, 1152, 576, 4608][i % 4];
            let chans = vec![
                signal(&mut rng, n, 16, 0, i as f64),
                signal(&mut rng, n, 16, 0, i as f64 + 0.25),
            ];
            let s = Sub::new(Kind::Fixed(2));
            let h = Header {
                variable: true,
                number: at,
                rate_code: 0,
                rate: 0,
                size_code: 0,
                block_code: Some(7),
            };
            frames.push(frame(&h, Assign::MidSide, 16, &chans, &[s.clone(), s]));
            for (a, c) in all.iter_mut().zip(&chans) {
                a.extend(c);
            }
            durs.push(n as u32);
            at += n as u64;
        }
        let info = Info {
            rate: 44100,
            channels: 2,
            bits: 16,
            total: at,
            min_block: 576,
            max_block: 4608,
            md5: md5_of(&all, 16),
        };
        let native = stream(&info, &[], &frames);
        let mut r = crate::flac::FlacReader::new(Cursor::new(native.clone())).unwrap();
        let mut want = Vec::new();
        let mut buf = Vec::new();
        while r.read_block(&mut buf).unwrap() > 0 {
            want.extend_from_slice(&buf);
        }
        assert_eq!(want.len() as u64, at * 2);
        (native, frames, durs, want, streaminfo(&info))
    }

    fn reader(file: Vec<u8>) -> Mp4FlacReader<Cursor<Vec<u8>>> {
        Mp4FlacReader::new(Mp4Demuxer::new(Cursor::new(file)).unwrap()).unwrap()
    }

    fn drain(r: &mut Mp4FlacReader<Cursor<Vec<u8>>>) -> Vec<i32> {
        let mut all = Vec::new();
        let mut buf = Vec::new();
        while r.read_block(&mut buf).unwrap() > 0 {
            all.extend_from_slice(&buf);
        }
        all
    }

    #[test]
    fn flac_in_mp4_is_bit_exact_and_seeks_exactly() {
        let (_, frames, durs, want, si) = stream_and_frames();
        let file = mp4(&si, 44100, 2, &frames, &durs, None);
        let mut r = reader(file.clone());
        assert_eq!(r.total_frames() as usize, want.len() / 2);
        assert_eq!(drain(&mut r), want);
        let total = r.total_frames();
        for t in [
            0u64,
            1,
            4095,
            4096,
            5248,
            30_000,
            total - 1,
            total,
            total + 9,
        ] {
            let landed = r.seek_frame(t).unwrap();
            assert_eq!(landed, t.min(total));
            let rest = drain(&mut r);
            assert_eq!(rest, want[landed as usize * 2..], "after {t}");
        }
    }

    #[test]
    fn an_edit_list_trims_start_and_end() {
        let (_, frames, durs, want, si) = stream_and_frames();
        let total = want.len() / 2;
        // Skip 1000 samples, play total - 3000 (movie timescale 1000: in ms, rounded down).
        let play = total - 3000;
        let seg_ms = (play as u64 * 1000 / 44100) as u32;
        let file = mp4(&si, 44100, 2, &frames, &durs, Some((seg_ms, 1000)));
        let mut r = reader(file);
        let got = drain(&mut r);
        let n = r.total_frames() as usize;
        assert!(n.abs_diff(play) <= 45, "{n} vs {play}");
        assert_eq!(got, want[1000 * 2..(1000 + n) * 2]);
    }

    #[test]
    fn other_mp4_and_damage() {
        let (_, frames, durs, _, si) = stream_and_frames();
        let file = mp4(&si, 44100, 2, &frames, &durs, None);
        // A sample entry renamed: not FLAC, not ours.
        let mut other = file.clone();
        let at = other.windows(4).position(|w| w == b"fLaC").unwrap();
        other[at..at + 4].copy_from_slice(b"mp4a");
        let d = Mp4Demuxer::new(Cursor::new(other)).unwrap();
        assert!(matches!(
            Mp4FlacReader::new(d),
            Err(e) if crate::is_not_our_format(&e)
        ));
        // Truncations and byte changes: no panic.
        let mut rng = Rng(3);
        let run = |b: Vec<u8>| {
            if let Ok(d) = Mp4Demuxer::new(Cursor::new(b)) {
                if let Ok(mut r) = Mp4FlacReader::new(d) {
                    let mut buf = Vec::new();
                    while let Ok(n) = r.read_block(&mut buf) {
                        if n == 0 {
                            break;
                        }
                    }
                    let _ = r.seek_frame(5000);
                }
            }
        };
        for cut in (0..file.len()).step_by(97) {
            run(file[..cut].to_vec());
        }
        for _ in 0..300 {
            let mut b = file.clone();
            let i = rng.below(b.len() as u64) as usize;
            b[i] = rng.next() as u8;
            run(b);
        }
    }

    #[test]
    fn a_damaged_frame_is_silent_no_longer_than_a_frame_can_be() {
        let (_, mut frames, mut durs, _, si) = stream_and_frames();
        frames[1].fill(0);
        durs[1] = 1 << 22;
        let mut r = reader(mp4(&si, 44100, 2, &frames, &durs, None));
        let mut buf = Vec::new();
        assert_eq!(r.read_block(&mut buf).unwrap(), durs[0] as usize);
        let n = r.read_block(&mut buf).unwrap();
        assert!(n <= 65_536, "{n} frames of silence for one packet");
        assert!(buf.len() == n * 2 && buf.iter().all(|&s| s == 0));
        assert_eq!(r.read_block(&mut buf).unwrap(), durs[2] as usize);
    }
}
