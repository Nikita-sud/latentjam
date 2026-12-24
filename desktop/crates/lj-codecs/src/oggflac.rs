// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! FLAC in Ogg (the Ogg FLAC mapping, version 1.0): a first packet holding a mapping header
//! and STREAMINFO, metadata blocks as header packets, then one FLAC frame per packet.
//! Frames carry their own sample numbers, so seeking bisects on page granules only to get
//! close and then lands sample-accurately by decoding.

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_core::{Decoder, Error, PcmFormat, Result};

use crate::flac::frame::{decode_frame, is_sync, FrameBuffers, FrameError};
use crate::flac::timeline::Timeline;
use crate::flac::{SeekOutcome, StreamInfo, StreamParams};
use crate::ogg::{Packet, PacketReader, Page, PageReader, MAX_PAGE};
use crate::source::Source;
use crate::{landed_ms, ms_to_frame};

/// Mapping header (13 bytes), metadata block header (4), STREAMINFO (34).
const FIRST_PACKET_LEN: usize = 51;

/// True for the first packet of an Ogg FLAC stream.
pub fn is_flac_head(p: &[u8]) -> bool {
    p.len() >= FIRST_PACKET_LEN
        && p.first() == Some(&0x7F)
        && p.get(1..5) == Some(b"FLAC")
        && p.get(9..13) == Some(b"fLaC")
}

/// True when a beginning-of-stream page at the start of the file opens an Ogg FLAC stream.
pub(crate) fn sniff<R: Read + Seek>(src: &mut Source<R>) -> Result<bool> {
    src.seek_to(0)?;
    // Read pages through a borrowed copy of the logic: parse them straight from the buffer.
    let mut page = Page::default();
    let mut pages = PageReader::from_source(Source::new(BorrowedSource(src))?);
    for _ in 0..32 {
        if !pages.next_page(&mut page)? || !page.bos() {
            break;
        }
        if page.first_packet().is_some_and(is_flac_head) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `Read + Seek` over a borrowed [`Source`], so sniffing can reuse the page reader.
struct BorrowedSource<'a, R>(&'a mut Source<R>);

impl<R: Read + Seek> Read for BorrowedSource<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read_into(buf)
    }
}

impl<R: Read + Seek> Seek for BorrowedSource<'_, R> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        let target = match pos {
            std::io::SeekFrom::Start(p) => p,
            std::io::SeekFrom::End(d) => self.0.len().saturating_add_signed(d),
            std::io::SeekFrom::Current(d) => self.0.pos().saturating_add_signed(d),
        };
        self.0.seek_to(target)?;
        Ok(self.0.pos())
    }
}

/// An Ogg FLAC stream yielding exact integer samples.
pub struct OggFlacReader<R> {
    packets: PacketReader<R>,
    info: StreamInfo,
    params: StreamParams,
    total: Option<u64>,
    /// The first frame's own sample number, where positions count from: not 0 in a stream joined
    /// late.
    base: u64,
    bufs: FrameBuffers,
    /// First audio packet, read while looking for the end of the headers.
    pending: Option<Packet>,
    /// Page on which the first audio packet ended; lower bound for seeking.
    audio_page: u64,
    lost_seen: u64,
    tl: Timeline,
}

impl OggFlacReader<File> {
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(File::open(path)?)
    }
}

impl<R: Read + Seek> OggFlacReader<R> {
    pub fn new(r: R) -> Result<Self> {
        let mut packets = PacketReader::open(r, is_flac_head)?;
        let head = packets
            .next_packet()?
            .ok_or_else(|| Error::Decode("Ogg FLAC: no first packet".into()))?;
        let d = &head.data;
        if d.get(5) != Some(&1) {
            return Err(Error::Unsupported(format!(
                "Ogg FLAC mapping version {} is not supported",
                d.get(5).copied().unwrap_or(0)
            )));
        }
        if d.get(13).map(|b| b & 0x7F) != Some(0) {
            return Err(Error::Decode(
                "Ogg FLAC: first block is not STREAMINFO".into(),
            ));
        }
        let mut si = [0u8; 34];
        si.copy_from_slice(d.get(17..51).unwrap_or(&[0; 34]));
        let info = StreamInfo::parse(&si)?;
        if info.channels > 8 {
            return Err(Error::Decode("Ogg FLAC: more than 8 channels".into()));
        }
        let mut r = OggFlacReader {
            packets,
            params: info.params(),
            info,
            total: info.total_samples,
            base: 0,
            bufs: FrameBuffers::default(),
            pending: None,
            audio_page: 0,
            lost_seen: 0,
            tl: Timeline::new(&info),
        };
        r.skip_headers()?;
        r.audio_page = r.pending.as_ref().map_or(0, |p| p.page_offset);
        if r.total.is_none() {
            if let Some(g) = r.packets.last_granule()? {
                r.rewind()?;
                r.lost_seen = r.packets.lost();
                if let Some((first, _)) = r.next_frame()? {
                    if !r.tl.fills(first) {
                        r.base = first;
                    }
                }
                r.tl = Timeline::new(&info);
                // The granule is the sample count at the end of the page's last packet.
                r.total = Some(g.saturating_sub(r.base));
            }
            r.rewind()?;
        }
        r.lost_seen = r.packets.lost();
        Ok(r)
    }

    /// Reads past the metadata packets, keeping the first audio packet in `pending`.
    fn skip_headers(&mut self) -> Result<()> {
        while let Some(p) = self.packets.next_packet()? {
            if is_sync(&p.data) {
                self.pending = Some(p);
                break;
            }
            // Metadata blocks (and anything else that is not a frame) are skipped.
        }
        Ok(())
    }

    /// Back to the first audio packet.
    fn rewind(&mut self) -> Result<()> {
        self.packets.seek_bytes(0)?;
        self.pending = None;
        // The first packet is the mapping header again.
        let _ = self.packets.next_packet()?;
        self.skip_headers()?;
        self.tl.next_sample = 0;
        Ok(())
    }

    /// Turns off MD5 verification (on by default); [`Self::md5_ok`] then stays `None`.
    pub fn disable_md5(&mut self) {
        self.tl.disable_md5();
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    pub fn total_samples(&self) -> Option<u64> {
        self.total
    }

    pub fn damaged_frames(&self) -> u64 {
        self.tl.damaged
    }

    pub fn last_damage(&self) -> Option<&'static str> {
        self.tl.last_damage
    }

    /// See [`crate::flac::FlacReader::md5_ok`].
    pub fn md5_ok(&self) -> Option<bool> {
        self.tl.md5_result
    }

    fn next_frame(&mut self) -> Result<Option<(u64, usize)>> {
        loop {
            let p = match self.pending.take() {
                Some(p) => p,
                None => match self.packets.next_packet()? {
                    Some(p) => p,
                    None => return Ok(None),
                },
            };
            let lost = self.packets.lost();
            if lost != self.lost_seen {
                self.lost_seen = lost;
                self.tl.note_damage("Ogg page missing or damaged");
            }
            match decode_frame(&p.data, &self.params, &mut self.bufs) {
                Ok((h, _)) => {
                    let first = self.info.first_sample(&h).saturating_sub(self.base);
                    return Ok(Some((first, h.block_size as usize)));
                }
                Err(FrameError::NeedMore) => self.tl.note_damage("frame cut short"),
                Err(FrameError::Invalid(why)) => {
                    if is_sync(&p.data) {
                        self.tl.note_damage(why);
                    }
                }
            }
        }
    }

    /// See [`crate::flac::FlacReader::read_block`].
    pub fn read_block(&mut self, out: &mut Vec<i32>) -> Result<usize> {
        out.clear();
        loop {
            if let Some(n) = self.tl.take_pending(out) {
                return Ok(n);
            }
            if self.tl.ended {
                return Ok(0);
            }
            let Some((fs, block)) = self.next_frame()? else {
                self.tl.finish();
                return Ok(0);
            };
            if let Some(n) = self.tl.accept(fs, block, &self.bufs, out) {
                return Ok(n);
            }
        }
    }

    /// See [`crate::flac::FlacReader::seek_sample`].
    pub fn seek_sample(&mut self, target: u64) -> Result<u64> {
        self.tl.reset_for_seek();
        if let Some(total) = self.total {
            if target >= total {
                let len = self.packets.pages().len();
                self.packets.seek_bytes(len)?;
                self.pending = None;
                self.tl.park_at_end(total);
                return Ok(total);
            }
        }
        let mut lo = self.audio_page;
        let mut hi = self.packets.pages().len();
        while hi.saturating_sub(lo) > 2 * MAX_PAGE as u64 {
            let mid = lo + (hi - lo) / 2;
            match self.packets.granule_page_after(mid, hi)? {
                // Strictly before the target, so no frame on or after this page can be the one
                // that holds it but start earlier.
                Some((off, g)) if g.saturating_sub(self.base) < target => lo = off,
                _ => hi = mid,
            }
        }
        if lo > self.audio_page {
            self.packets.seek_bytes(lo)?;
            self.pending = None;
            if let SeekOutcome::Landed(s) = self.seek_forward(target)? {
                return Ok(s);
            }
        }
        self.rewind()?;
        match self.seek_forward(target)? {
            SeekOutcome::Landed(s) => Ok(s),
            SeekOutcome::Overshoot => {
                self.rewind()?;
                Ok(0)
            }
        }
    }

    fn seek_forward(&mut self, target: u64) -> Result<SeekOutcome> {
        let mut first = true;
        loop {
            let Some((fs, block)) = self.next_frame()? else {
                if first {
                    return Ok(SeekOutcome::Overshoot);
                }
                let end = self.tl.next_sample;
                self.tl.park_at_end(end);
                return Ok(SeekOutcome::Landed(end));
            };
            if first && fs > target {
                return Ok(SeekOutcome::Overshoot);
            }
            first = false;
            self.tl.next_sample = fs + block as u64;
            if fs + block as u64 > target {
                return Ok(SeekOutcome::Landed(
                    self.tl.land(fs, block, target, &self.bufs),
                ));
            }
        }
    }
}

/// `lj_core::Decoder` for Ogg FLAC.
pub struct OggFlacDecoder<R> {
    reader: OggFlacReader<R>,
    ints: Vec<i32>,
    scale: f32,
}

impl<R: Read + Seek> OggFlacDecoder<R> {
    pub fn new(reader: OggFlacReader<R>) -> Self {
        let scale = 1.0 / (1u64 << (reader.info.bits_per_sample - 1)) as f32;
        OggFlacDecoder {
            reader,
            ints: Vec::new(),
            scale,
        }
    }
}

impl<R: Read + Seek + Send> Decoder for OggFlacDecoder<R> {
    fn format(&self) -> PcmFormat {
        PcmFormat {
            sample_rate: self.reader.info.sample_rate,
            channels: self.reader.info.channels as u16,
        }
    }

    fn duration_ms(&self) -> Option<u64> {
        self.reader
            .total
            .map(|t| landed_ms(t, self.reader.info.sample_rate))
    }

    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize> {
        let n = self.reader.read_block(&mut self.ints)?;
        out.clear();
        out.extend(self.ints.iter().map(|&s| s as f32 * self.scale));
        Ok(n)
    }

    fn seek(&mut self, ms: u64) -> Result<u64> {
        let rate = self.reader.info.sample_rate;
        let s = self.reader.seek_sample(ms_to_frame(ms, rate))?;
        Ok(landed_ms(s, rate))
    }
}

/// Opens an Ogg FLAC file as a `Decoder`.
pub fn open(path: &Path) -> Result<OggFlacDecoder<File>> {
    // Playback does not check the MD5; the reader API does by default.
    let mut reader = OggFlacReader::open(path)?;
    reader.disable_md5();
    Ok(OggFlacDecoder::new(reader))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flac::testenc::*;
    use crate::ogg::tests::page;
    use crate::ogg::{FLAG_BOS, FLAG_CONTINUED, FLAG_EOS};
    use std::io::Cursor;

    /// An Ogg FLAC file of `n` 1024-sample stereo frames, four frames per page, with frame 9
    /// split across two pages. Returns the file, the samples, and the page byte ranges.
    fn build(n: usize) -> (Vec<u8>, Vec<i32>, Vec<(usize, usize)>) {
        let mut rng = Rng(5);
        let mut frames = Vec::new();
        let mut all: Vec<Vec<i64>> = vec![Vec::new(), Vec::new()];
        for i in 0..n {
            let chans = vec![
                signal(&mut rng, 1024, 16, 0, i as f64),
                signal(&mut rng, 1024, 16, 0, i as f64 + 0.3),
            ];
            let s = Sub::new(Kind::Fixed(2));
            let h = Header {
                variable: false,
                number: i as u64,
                rate_code: 0,
                rate: 0,
                size_code: 0,
                block_code: None,
            };
            frames.push(frame(&h, Assign::LeftSide, 16, &chans, &[s.clone(), s]));
            for (a, c) in all.iter_mut().zip(&chans) {
                a.extend(c);
            }
        }
        let info = Info {
            rate: 32000,
            channels: 2,
            bits: 16,
            total: (n * 1024) as u64,
            min_block: 1024,
            max_block: 1024,
            md5: md5_of(&all, 16),
        };
        let mut head = vec![0x7F, b'F', b'L', b'A', b'C', 1, 0, 0, 1];
        head.extend(b"fLaC");
        head.extend([0x00, 0, 0, 34]);
        head.extend(streaminfo(&info));
        let comment = [0x84u8, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];
        let serial = 0x1234;
        let mut file = Vec::new();
        let mut ranges = Vec::new();
        let mut push = |file: &mut Vec<u8>, p: Vec<u8>| {
            ranges.push((file.len(), file.len() + p.len()));
            file.extend(p);
        };
        // A second, unrelated stream multiplexed in, which must be ignored.
        push(
            &mut file,
            page(FLAG_BOS, 0, 99, 0, &[(b"\x01vorbis-ish", true)]),
        );
        push(&mut file, page(FLAG_BOS, 0, serial, 0, &[(&head, true)]));
        push(&mut file, page(0, 0, serial, 1, &[(&comment, true)]));
        let mut seq = 2;
        let mut i = 0;
        while i < n {
            let end = (i + 4).min(n);
            let flags = if end == n { FLAG_EOS } else { 0 };
            if i == 8 {
                // Frames 8 and the first part of 9 here, the rest of 9 on the next page.
                let cut = frames[9].len() / 255 * 255;
                push(
                    &mut file,
                    page(
                        0,
                        9 * 1024,
                        serial,
                        seq,
                        &[(&frames[8], true), (&frames[9][..cut], false)],
                    ),
                );
                seq += 1;
                push(
                    &mut file,
                    page(
                        FLAG_CONTINUED,
                        10 * 1024,
                        serial,
                        seq,
                        &[(&frames[9][cut..], true)],
                    ),
                );
                seq += 1;
                i = 10;
                continue;
            }
            let pk: Vec<(&[u8], bool)> = frames[i..end].iter().map(|f| (&f[..], true)).collect();
            push(
                &mut file,
                page(flags, (end * 1024) as u64, serial, seq, &pk),
            );
            seq += 1;
            i = end;
        }
        let mut inter = Vec::new();
        for k in 0..all[0].len() {
            inter.push(all[0][k] as i32);
            inter.push(all[1][k] as i32);
        }
        (file, inter, ranges)
    }

    fn decode(file: Vec<u8>) -> (Vec<i32>, OggFlacReader<Cursor<Vec<u8>>>) {
        let mut r = OggFlacReader::new(Cursor::new(file)).unwrap();
        let mut all = Vec::new();
        let mut buf = Vec::new();
        while r.read_block(&mut buf).unwrap() > 0 {
            all.extend_from_slice(&buf);
        }
        (all, r)
    }

    #[test]
    fn decodes_multiplexed_stream_with_split_packet() {
        let (file, want, _) = build(30);
        let (got, r) = decode(file);
        assert_eq!(r.damaged_frames(), 0, "{:?}", r.last_damage());
        assert_eq!(got, want);
        assert_eq!(r.md5_ok(), Some(true));
        assert_eq!(r.total_samples(), Some(30 * 1024));
    }

    #[test]
    fn seeks_sample_accurately() {
        let (file, want, _) = build(200);
        let total = (want.len() / 2) as u64;
        let mut r = OggFlacReader::new(Cursor::new(file)).unwrap();
        let mut rng = Rng(77);
        let mut buf = Vec::new();
        let mut targets: Vec<u64> = (0..50).map(|_| rng.below(total)).collect();
        targets.extend([0, 1, 1023, 1024, 9 * 1024 + 5, total - 1, total, total + 9]);
        for t in targets {
            assert_eq!(r.seek_sample(t).unwrap(), t.min(total), "seek {t}");
            let n = r.read_block(&mut buf).unwrap();
            if t >= total {
                assert_eq!(n, 0);
                continue;
            }
            let s = t as usize * 2;
            assert_eq!(&buf[..], &want[s..s + buf.len()], "seek {t}");
        }
    }

    #[test]
    fn missing_page_becomes_silence() {
        let (file, want, ranges) = build(30);
        // Drop the page with frames 10..14 (pages: other BOS, head, comment, 0..4, 4..8,
        // 8 + half of 9, rest of 9, 10..14, ...).
        let (a, b) = ranges[7];
        let mut cut = file[..a].to_vec();
        cut.extend(&file[b..]);
        let (got, r) = decode(cut);
        assert!(r.damaged_frames() >= 1);
        assert_eq!(got.len(), want.len());
        assert!(got[10 * 2048..14 * 2048].iter().all(|&s| s == 0));
        assert_eq!(&got[..10 * 2048], &want[..10 * 2048]);
        assert_eq!(&got[14 * 2048..], &want[14 * 2048..]);
    }

    #[test]
    fn damaged_ogg_never_panics() {
        let (file, _, _) = build(20);
        let mut rng = Rng(31);
        for k in 0..400 {
            let mut d = file.clone();
            if k % 3 == 0 {
                d.truncate(rng.below(d.len() as u64) as usize);
            } else {
                for _ in 0..1 + rng.below(6) {
                    let i = rng.below(d.len() as u64) as usize;
                    d[i] ^= 1 << rng.below(8);
                }
            }
            if let Ok(mut r) = OggFlacReader::new(Cursor::new(d)) {
                let mut buf = Vec::new();
                let mut n = 0;
                while let Ok(k) = r.read_block(&mut buf) {
                    if k == 0 {
                        break;
                    }
                    n += k;
                    assert!(n < 10_000_000);
                }
                let _ = r.seek_sample(5000);
                let _ = r.read_block(&mut buf);
            }
        }
    }
}
