// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A file's playing time from its container's own header fields, with no sound decoded: a scan
//! must not decode a library to learn how long its songs are.
//!
//! Covers FLAC (STREAMINFO, else its last frame), MP4 (`mvhd`, else its sample tables or
//! fragments), Ogg Opus, Vorbis and FLAC (the last page's granule position less the one the sound
//! starts at; a chained file is walked through), WAV, RF64 and AIFF (their frame counts), CAF
//! with Apple Lossless (its packet table),
//! Matroska/WebM (the Segment's Duration less CodecDelay), ADTS (its frames, walked through as
//! the decoder does when it opens the file) and MPEG audio (the Xing/Info or VBRI frame count,
//! else the first frame's bit rate over the audio's length, else, when the first frames' bit
//! rates differ, its frames). `None` for anything else or anything malformed; the player then
//! learns the length when the file is opened.

use std::io::{self, Read, Seek, SeekFrom};

use lj_tags::RandomAccessSource;

/// Milliseconds, or `None` when the headers do not say.
pub fn duration_ms(source: &dyn RandomAccessSource) -> Option<u64> {
    let head = read(source, 0, 12.min(source.len()))?;
    let ms = if head.starts_with(b"fLaC") {
        flac(source, 4, true)
    } else if head.starts_with(b"OggS") {
        ogg(source)
    } else if head.starts_with(b"RIFF") && at(&head, 8, b"WAVE") {
        // What our own reader does not take: MPEG audio, and formats only the system plays.
        pcm(lj_codecs::wav::reader_from(Stream::new(source))).or_else(|| wav(source))
    } else if (head.starts_with(b"RF64") || head.starts_with(b"BW64")) && at(&head, 8, b"WAVE") {
        pcm(lj_codecs::wav::reader_from(Stream::new(source)))
    } else if head.starts_with(b"FORM") {
        pcm(lj_codecs::aiff::reader_from(Stream::new(source)))
    } else if head.starts_with(b"caff") {
        caf(source)
    } else if at(&head, 4, b"ftyp") {
        mp4(source)
    } else if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        lj_tags::matroska::duration_ms(source)
    } else if head.starts_with(b"ID3") {
        let after = id3_length(source);
        match read(source, after, 4) {
            Some(next) if next == b"fLaC" => flac(source, after.checked_add(4)?, true),
            _ => adts(source).or_else(|| mpeg(source)),
        }
    } else {
        adts(source).or_else(|| mpeg(source))
    }?;
    (1..=LONGEST_MS).contains(&ms).then_some(ms)
}

/// Thirty years: a longer time is a damaged header, and nine million songs of this one still add
/// up in an i64.
const LONGEST_MS: u64 = 1_000_000_000_000;

/// The source as a stream, for the codecs' own readers.
struct Stream<'a> {
    source: &'a dyn RandomAccessSource,
    pos: u64,
    len: u64,
}

impl<'a> Stream<'a> {
    fn new(source: &'a dyn RandomAccessSource) -> Self {
        Stream::head(source, source.len())
    }

    /// The first `len` bytes, as if the file ended there.
    fn head(source: &'a dyn RandomAccessSource, len: u64) -> Self {
        Stream {
            source,
            pos: 0,
            len,
        }
    }
}

impl Read for Stream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.len.saturating_sub(self.pos);
        let n = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
        self.source.read_at(self.pos, &mut buf[..n])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Stream<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = to.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}

/// `count` bytes at `offset`, or `None` when the range is outside the file or cannot be read.
fn read(source: &dyn RandomAccessSource, offset: u64, count: u64) -> Option<Vec<u8>> {
    if offset.checked_add(count)? > source.len() || count > 1 << 20 {
        return None;
    }
    let mut buf = vec![0u8; usize::try_from(count).ok()?];
    source.read_at(offset, &mut buf).ok()?;
    Some(buf)
}

fn at(bytes: &[u8], offset: usize, text: &[u8]) -> bool {
    bytes.get(offset..offset + text.len()) == Some(text)
}

fn u8_at(b: &[u8], i: usize) -> Option<u64> {
    b.get(i).map(|&v| u64::from(v))
}

fn u32be(b: &[u8], i: usize) -> Option<u64> {
    let s = b.get(i..i.checked_add(4)?)?;
    Some(u64::from(u32::from_be_bytes([s[0], s[1], s[2], s[3]])))
}

fn u32le(b: &[u8], i: usize) -> Option<u64> {
    let s = b.get(i..i.checked_add(4)?)?;
    Some(u64::from(u32::from_le_bytes([s[0], s[1], s[2], s[3]])))
}

fn u64be(b: &[u8], i: usize) -> Option<u64> {
    Some((u32be(b, i)? << 32) | u32be(b, i + 4)?)
}

fn u64le(b: &[u8], i: usize) -> Option<u64> {
    Some((u32le(b, i + 4)? << 32) | u32le(b, i)?)
}

/// The length of a leading ID3v2 tag, header and footer included; 0 when there is none.
fn id3_length(source: &dyn RandomAccessSource) -> u64 {
    let Some(h) = read(source, 0, 10) else {
        return 0;
    };
    if !h.starts_with(b"ID3") {
        return 0;
    }
    let size = h[6..10]
        .iter()
        .fold(0u64, |acc, &b| (acc << 7) | u64::from(b & 0x7F));
    let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
    10 + size + footer
}

/// STREAMINFO is always the first metadata block: sample rate (20 bits), total samples (36 bits).
/// An encoder that could not go back to write the total leaves it 0; the reader then takes it
/// from the last frame that decodes, as it does for a song cut out of a longer file (`native`: the
/// frames follow the metadata blocks).
fn flac(source: &dyn RandomAccessSource, blocks: u64, native: bool) -> Option<u64> {
    let b = read(source, blocks, 4 + 34)?;
    if b[0] & 0x7F != 0 {
        return None;
    }
    let rate = (u8_at(&b, 14)? << 12) | (u8_at(&b, 15)? << 4) | (u8_at(&b, 16)? >> 4);
    let samples = ((u8_at(&b, 17)? & 0x0F) << 32) | u32be(&b, 18)?;
    if rate == 0 {
        return None;
    }
    let samples = if samples > 0 && !(native && begins_late(source, blocks)) {
        samples
    } else {
        let reader = lj_codecs::flac::FlacReader::new(Stream::new(source)).ok()?;
        reader.total_samples()?
    };
    Some(samples.checked_mul(1000)? / rate)
}

/// Whether the first frame after the metadata blocks is not the one numbered 0.
fn begins_late(source: &dyn RandomAccessSource, blocks: u64) -> bool {
    let mut pos = blocks;
    // More blocks than any file has.
    for _ in 0..1024 {
        let Some(h) = read(source, pos, 5) else {
            return false;
        };
        // A frame where a block should be: the last block did not say so.
        if h[0] == 0xFF {
            return h[4] != 0;
        }
        pos += 4 + u64::from(u32::from_be_bytes([0, h[1], h[2], h[3]]));
        if h[0] & 0x80 != 0 {
            return read(source, pos, 5).is_some_and(|f| f[4] != 0);
        }
    }
    false
}

fn wav(source: &dyn RandomAccessSource) -> Option<u64> {
    let len = source.len();
    let mut pos = 12u64;
    let mut byte_rate = 0u64;
    let mut format = 0u64;
    while pos.checked_add(8)? <= len {
        let chunk = read(source, pos, 8)?;
        // Not a chunk, as the decoder has it: zeros would lead on through the file by eight bytes.
        if !chunk[..4].iter().all(|c| (0x20..=0x7E).contains(c)) {
            return None;
        }
        let size = u32le(&chunk, 4)?;
        if chunk.starts_with(b"fmt ") {
            let fmt = read(source, pos + 8, 16)?;
            format = u32le(&fmt, 0)? & 0xFFFF;
            byte_rate = u32le(&fmt, 8)?;
        } else if chunk.starts_with(b"data") {
            if matches!(format, 0x50 | 0x55) {
                return mpeg(source);
            }
            if byte_rate == 0 {
                return None;
            }
            // A streamed file may claim more data than it holds.
            return Some(size.min(len - pos - 8) * 1000 / byte_rate);
        }
        pos = pos.checked_add(8 + size + (size & 1))?;
    }
    None
}

/// Uncompressed audio: the frames its header counts, as far as the file holds them.
fn pcm(reader: lj_core::Result<lj_codecs::pcm::PcmReader<Stream>>) -> Option<u64> {
    let reader = reader.ok()?;
    frames_ms(reader.total_frames(), reader.layout().sample_rate)
}

fn frames_ms(frames: u64, rate: u32) -> Option<u64> {
    frames.checked_mul(1000)?.checked_div(u64::from(rate))
}

/// Apple Lossless in a CAF file: the frames of its packet table.
fn caf(source: &dyn RandomAccessSource) -> Option<u64> {
    let reader = lj_codec_alac::reader_from(Stream::new(source)).ok()?;
    frames_ms(reader.total_frames(), reader.sample_rate())
}

/// The movie header's length. It counts no fragments and nothing of a file cut short, and a
/// writer may leave it 0 or all ones: the length is then the decoders' own.
fn mp4(source: &dyn RandomAccessSource) -> Option<u64> {
    let moov = find_box(source, 0, source.len(), b"moov")?;
    let stated = movie_length(source, moov);
    let whole = find_box(source, moov.0, moov.1, b"mvex").is_none() && !cut_short(source, moov.1);
    match stated {
        Some(ms) if whole => Some(ms),
        _ => mp4_played(source).or(stated),
    }
}

/// `mvhd` in the body of `moov`: time scale and duration.
fn movie_length(source: &dyn RandomAccessSource, moov: (u64, u64)) -> Option<u64> {
    let mvhd = find_box(source, moov.0, moov.1, b"mvhd")?;
    let body = read(source, mvhd.0, (mvhd.1 - mvhd.0).min(32))?;
    let (scale, units, unknown) = if u8_at(&body, 0)? == 1 {
        (u32be(&body, 20)?, u64be(&body, 24)?, u64::MAX)
    } else {
        (u32be(&body, 12)?, u32be(&body, 16)?, u64::from(u32::MAX))
    };
    if units == 0 || units == unknown {
        return None;
    }
    units.checked_mul(1000)?.checked_div(scale)
}

/// Whether one of the top-level boxes from `pos` on claims more than the file holds.
fn cut_short(source: &dyn RandomAccessSource, mut pos: u64) -> bool {
    while let Some(header) = read(source, pos, 8) {
        let size = match u32be(&header, 0) {
            Some(1) => read(source, pos + 8, 8).and_then(|b| u64be(&b, 0)),
            size => size,
        };
        match size {
            Some(size @ 8..) => pos = pos.saturating_add(size),
            // 0: up to the end of the file.
            _ => return false,
        }
    }
    pos > source.len()
}

/// What the decoders count in the sample tables and fragments.
fn mp4_played(source: &dyn RandomAccessSource) -> Option<u64> {
    if let Ok(r) = lj_codec_aac::reader_from(Stream::new(source)) {
        return frames_ms(r.total_frames(), r.sample_rate());
    }
    if let Ok(r) = lj_codec_alac::reader_from(Stream::new(source)) {
        return frames_ms(r.total_frames(), r.sample_rate());
    }
    let r = lj_codecs::mp4flac::reader_from(Stream::new(source)).ok()?;
    frames_ms(r.total_frames(), r.sample_rate())
}

/// The body range of the first box named `name` in `[from, until)`.
fn find_box(
    source: &dyn RandomAccessSource,
    from: u64,
    until: u64,
    name: &[u8; 4],
) -> Option<(u64, u64)> {
    let mut pos = from;
    while pos.checked_add(8)? <= until {
        let header = read(source, pos, 8)?;
        let mut size = u32be(&header, 0)?;
        let mut body = pos + 8;
        if size == 1 {
            size = u64be(&read(source, pos + 8, 8)?, 0)?;
            body = pos + 16;
        } else if size == 0 {
            size = until - pos;
        }
        if size < body - pos {
            return None;
        }
        let end = pos.checked_add(size)?;
        if at(&header, 4, name) {
            return Some((body, end.min(until)));
        }
        pos = end;
    }
    None
}

/// The sample rate from the first page's identification header, the sample count from the last
/// page's granule position less the one the sound starts at. Opus counts granules at 48 kHz
/// whatever the input rate, its pre-skip with them.
fn ogg(source: &dyn RandomAccessSource) -> Option<u64> {
    let len = source.len();
    let first = read(source, 0, len.min(64))?;
    let segments = usize::from(*first.get(26)?);
    let packet = 27 + segments;
    let (rate, pre_skip) = if at(&first, packet, b"OpusHead") {
        let skip = u8_at(&first, packet + 10)? | (u8_at(&first, packet + 11)? << 8);
        (48_000, Some(skip))
    } else if at(&first, packet, b"\x01vorbis") {
        (u32le(&first, packet + 12)?, None)
    } else if at(&first, packet, b"\x7FFLAC") {
        // STREAMINFO tells the length of one link, so the reader is asked, which looks for more.
        // For what it does not read: "\x7FFLAC", version, header count, "fLaC", STREAMINFO.
        return ogg_flac(source).or_else(|| flac(source, packet as u64 + 13, false));
    } else {
        // Another stream comes first (Skeleton, a picture).
        return ogg_chain(source);
    };
    if rate == 0 {
        return None;
    }
    let serial = u32le(&first, 14)?;
    // The last page starts within the final 64 KiB (a page is at most 65,307 bytes).
    let tail_len = len.min(65_536 + 27);
    let tail = read(source, len - tail_len, tail_len)?;
    if restarts(source, serial, len - tail_len, &tail)? {
        return ogg_chain(source);
    }
    let mut i = tail.len().checked_sub(27)?;
    loop {
        if at(&tail, i, b"OggS") {
            if u32le(&tail, i + 14)? != serial {
                // The file ends in another stream: links of a chain, each with its own count.
                return ogg_chain(source);
            }
            let granule = u64le(&tail, i + 6)?;
            // The last page of a file cut short is not played.
            let whole = page_length(&tail[i..]).is_some_and(|n| n <= tail.len() - i);
            if whole && is_position(granule) {
                let start = ogg_start(source, serial, pre_skip.is_some());
                let start = start.or(pre_skip).unwrap_or(0);
                return (granule.saturating_sub(start).checked_mul(1000)?).checked_div(rate);
            }
        }
        i = match i.checked_sub(1) {
            Some(i) => i,
            None => return ogg_chain(source),
        };
    }
}

/// Whether a page's granule says where a packet ends: 0 is a header page's, all ones "none ends
/// here", and what is negative as a signed number is none either.
fn is_position(granule: u64) -> bool {
    granule > 0 && i64::try_from(granule).is_ok()
}

/// The length of the Ogg page whose header (its lacing with it) `page` starts with.
fn page_length(page: &[u8]) -> Option<usize> {
    let segments = usize::from(*page.get(26)?);
    let lacing = page.get(27..27 + segments)?;
    Some(27 + segments + lacing.iter().map(|&n| usize::from(n)).sum::<usize>())
}

/// The granule position the sound starts at: not 0 where a stream was joined late or its writer
/// counts from elsewhere. Asked of the decoder, which is shown the file up to the first page that
/// says a position, or the first few when the pre-skip covers more than one.
fn ogg_start(source: &dyn RandomAccessSource, serial: u64, opus: bool) -> Option<u64> {
    let (mut end, mut tries) = (0u64, 0);
    while tries < 8 {
        let header = read(source, end, (source.len() - end).min(27 + 255))?;
        if !at(&header, 0, b"OggS") {
            return None;
        }
        end = end.checked_add(page_length(&header)? as u64)?;
        if end > source.len() {
            return None;
        }
        let granule = u64le(&header, 6)?;
        if u32le(&header, 14)? != serial || !is_position(granule) {
            continue;
        }
        tries += 1;
        let head = Stream::head(source, end);
        let frames = if opus {
            lj_codec_opus::OpusReader::new(head).ok()?.total_frames()
        } else {
            lj_codec_vorbis::VorbisReader::new(head)
                .ok()?
                .total_frames()
        };
        if frames > 0 {
            return granule.checked_sub(frames);
        }
    }
    None
}

/// Whether the pages of the stream `serial` start over somewhere, as in a chain whose links share
/// the number (one file appended to itself). Page numbers only grow in a single stream, so they
/// are compared at the end of the file (`tail`, which starts at `tail_at`), halfway to it, halfway
/// to that and so on: with pages of like size, any restart leaves one of these out of order.
fn restarts(
    source: &dyn RandomAccessSource,
    serial: u64,
    tail_at: u64,
    tail: &[u8],
) -> Option<bool> {
    // The lowest page number met, and where in the file the bytes already looked at start.
    let (mut lowest, mut from) = (u64::MAX, source.len());
    let mut out_of_order = |at_offset: u64, bytes: &[u8], until: u64| -> Option<bool> {
        for i in (0..bytes.len().saturating_sub(26)).rev() {
            if at_offset + i as u64 >= until
                || !at(bytes, i, b"OggS\0")
                || u32le(bytes, i + 14)? != serial
            {
                continue;
            }
            let number = u32le(bytes, i + 18)?;
            if number >= lowest {
                return Some(true);
            }
            lowest = number;
        }
        Some(false)
    };
    if out_of_order(tail_at, tail, from)? {
        return Some(true);
    }
    from = tail_at;
    while from > 0 {
        let window = tail.len() as u64;
        let start = if from <= window { 0 } else { from / 2 };
        // 26 bytes more, for a page header that starts just before `from`.
        let count = window.min(from + 26 - start);
        if out_of_order(start, &read(source, start, count)?, from)? {
            return Some(true);
        }
        from = start;
    }
    Some(false)
}

/// The links that play one after another, counted by the decoder's own walk over every page.
fn ogg_chain(source: &dyn RandomAccessSource) -> Option<u64> {
    if let Ok(v) = lj_codec_vorbis::VorbisReader::new(Stream::new(source)) {
        return frames_ms(v.total_frames(), v.info().sample_rate);
    }
    if let Ok(o) = lj_codec_opus::OpusReader::new(Stream::new(source)) {
        return frames_ms(o.total_frames(), lj_codec_opus::RATE);
    }
    ogg_flac(source)
}

/// All links of an Ogg FLAC file, as its reader counts them.
fn ogg_flac(source: &dyn RandomAccessSource) -> Option<u64> {
    let f = lj_codecs::oggflac::OggFlacReader::new(Stream::new(source)).ok()?;
    frames_ms(f.total_samples()?, f.info().sample_rate)
}

/// Raw AAC says its length nowhere: every frame header is read, and with them the whole file.
fn adts(source: &dyn RandomAccessSource) -> Option<u64> {
    let index = lj_codec_aac::AdtsIndex::scan(&mut Stream::new(source)).ok()??;
    let rates = &lj_codec_aac::config::SAMPLE_RATES;
    let rate = u64::try_from(*rates.get(usize::from(index.first.rate_index))?).ok()?;
    let blocks: u64 = index.frames.iter().map(|f| u64::from(f.blocks)).sum();
    (blocks * 1024 * 1000).checked_div(rate)
}

/// MPEG audio, plain or in a WAVE file, found as the decoder finds it: several frames in a row.
fn mpeg(source: &dyn RandomAccessSource) -> Option<u64> {
    let reader = lj_codec_mp3::reader_from(Stream::new(source)).ok()?;
    let info = reader.info();
    let rate = u64::from(info.sample_rate);
    if let (Some(_), Some(samples)) = (info.gapless, reader.total_samples()) {
        // What the encoder added is not played. Rounded as the player rounds it, so that both show
        // the same second.
        return (samples.checked_mul(1000)? + rate / 2).checked_div(rate);
    }
    let counted = info.tag.as_ref().and_then(|t| t.frames).map(u64::from);
    if let Some(frames) = counted.or(reader.total_frames()) {
        return (frames * u64::from(info.samples_per_frame) * 1000).checked_div(rate);
    }
    if info.bitrate == 0 {
        return (reader.estimated_samples().checked_mul(1000)?).checked_div(rate);
    }
    // No frame count: constant bit rate is assumed.
    Some(info.audio_end.saturating_sub(info.first_frame) * 8 * 1000 / u64::from(info.bitrate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lj_tags::ByteArraySource;

    fn ms(bytes: &[u8]) -> Option<u64> {
        duration_ms(&ByteArraySource::new(bytes))
    }

    #[test]
    fn flac_streaminfo() {
        let mut f = b"fLaC".to_vec();
        f.extend([0x80, 0, 0, 34]);
        let mut info = [0u8; 34];
        // 44,100 Hz in 20 bits, then 3 bits channels, 5 bits depth, 36 bits samples = 88,200.
        info[10] = 0x0A;
        info[11] = 0xC4;
        info[12] = 0x42;
        info[13] = 0xF0;
        info[14..18].copy_from_slice(&88_200u32.to_be_bytes());
        f.extend(info);
        assert_eq!(ms(&f[..]), Some(2000));
    }

    #[test]
    fn matroska_duration_less_codec_delay() {
        use lj_mkv::mux::{mux, MuxPacket, MuxTrack, Options};
        let mut t = MuxTrack::audio("A_OPUS", Vec::new(), 48000.0, 2);
        t.codec_delay_ns = 6_500_000;
        let p = [MuxPacket {
            ts_ns: 0,
            data: vec![0xFC, 0],
            discard_padding_ns: 0,
        }];
        let o = Options {
            duration_ns: Some(186_506_500_000),
            ..Options::default()
        };
        assert_eq!(ms(&mux(&t, &p, &o)), Some(186_500));
    }

    #[test]
    fn wav_data_over_byte_rate() {
        let mut f = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        f.extend([1, 0, 2, 0]);
        f.extend(8000u32.to_le_bytes());
        f.extend(32_000u32.to_le_bytes());
        f.extend([4, 0, 16, 0]);
        f.extend(b"data");
        f.extend(16_000u32.to_le_bytes());
        f.extend(vec![0u8; 16_000]);
        assert_eq!(ms(&f[..]), Some(500));
    }

    #[test]
    fn zeros_after_a_wav_header_are_not_walked_through() {
        struct Counting(Vec<u8>, std::cell::Cell<usize>);
        impl RandomAccessSource for Counting {
            fn len(&self) -> u64 {
                self.0.len() as u64
            }
            fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
                self.1.set(self.1.get() + 1);
                self.0[..].read_at(offset, buf)
            }
        }
        let mut f = b"RIFF\0\0\0\0WAVE".to_vec();
        f.resize(1 << 20, 0);
        let source = Counting(f, std::cell::Cell::new(0));
        assert_eq!(duration_ms(&source), None);
        assert!(source.1.get() < 10, "{} reads", source.1.get());
    }

    #[test]
    fn an_impossible_length_is_none() {
        // `mvhd` version 1: one unit a second, and more seconds than a file can last.
        let mp4 = |units: u64| {
            let mut mvhd = vec![1, 0, 0, 0];
            mvhd.extend([0; 16]);
            mvhd.extend(1u32.to_be_bytes());
            mvhd.extend(units.to_be_bytes());
            let mut f = b"\0\0\0\x08ftyp".to_vec();
            f.extend((16 + mvhd.len() as u32).to_be_bytes());
            f.extend(b"moov");
            f.extend((8 + mvhd.len() as u32).to_be_bytes());
            f.extend(b"mvhd");
            f.extend(mvhd);
            f
        };
        assert_eq!(ms(&mp4(360_000)[..]), Some(360_000_000));
        assert_eq!(ms(&mp4(u64::MAX / 1000)[..]), None);
    }

    /// `n` MPEG-1 Layer III frames of 44.1 kHz stereo with nothing in them; `kbps` is 64 or 128.
    fn mp3_frames(n: usize, kbps: u32) -> Vec<u8> {
        let (byte, len) = if kbps == 64 { (0x50, 208) } else { (0x90, 417) };
        let mut f = vec![0u8; len];
        f[..4].copy_from_slice(&[0xFF, 0xFB, byte, 0]);
        f.repeat(n)
    }

    #[test]
    fn aiff_frames_over_the_eighty_bit_rate() {
        for (kind, codec) in [(b"AIFF", &b""[..]), (b"AIFC", b"sowt\0\0")] {
            // Samples that look like the header of a 32 kbit/s MP3 frame.
            let samples = [0xFF, 0xFB, 0x10, 0x00].repeat(22_050);
            let mut f = b"FORM\0\0\0\0".to_vec();
            f.extend(kind);
            f.extend(b"COMM");
            f.extend((18 + codec.len() as u32).to_be_bytes());
            f.extend([0, 2]);
            f.extend(22_050u32.to_be_bytes());
            f.extend([0, 16, 0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
            f.extend(codec);
            f.extend(b"SSND");
            f.extend((8 + samples.len() as u32).to_be_bytes());
            f.extend([0; 8]);
            f.extend(samples);
            assert_eq!(ms(&f[..]), Some(500));
        }
    }

    #[test]
    fn adts_counts_its_frames() {
        // LC, 44.1 kHz, stereo, 100 bytes; the audio holds what looks like an MP3 header.
        let mut frame = [0u8; 100];
        frame[..7].copy_from_slice(&[0xFF, 0xF1, 0x50, 0x80, 0x0C, 0x9F, 0xFC]);
        frame[20..24].copy_from_slice(&[0xFF, 0xFB, 0x10, 0x00]);
        let stream = frame.repeat(441);
        assert_eq!(ms(&stream[..]), Some(10_240));
        let tagged = [&b"ID3\x04\0\0\0\0\0\x05tags."[..], &stream].concat();
        assert_eq!(ms(&tagged[..]), Some(10_240));
    }

    #[test]
    fn mp3_length_is_not_taken_from_a_false_header() {
        // Junk that parses as a 32 kbit/s frame, but no frame follows it.
        let mut f = vec![0xFF, 0xFB, 0x10, 0x00];
        f.extend([0x55; 2000]);
        f.extend(mp3_frames(100, 128));
        assert_eq!(ms(&f[..]), Some(100 * 417 * 8 / 128));
        // Junk alone is no MP3 at all.
        assert_eq!(ms(&f[..2004]), None);
    }

    #[test]
    fn mp3_without_a_xing_count() {
        // VBRI's count, and none in a stream whose bit rate changes: its frames are counted.
        let mut f = mp3_frames(1, 128);
        f[36..40].copy_from_slice(b"VBRI");
        f[50..54].copy_from_slice(&441u32.to_be_bytes());
        f.extend(mp3_frames(20, 64));
        assert_eq!(ms(&f[..]), Some(11_520));
        let f = [mp3_frames(1, 64), mp3_frames(1, 128)].concat().repeat(441);
        assert_eq!(ms(&f[..]), Some(23_040));
    }

    /// What an encoder adds at both ends is not played, so it is no part of the length either.
    #[test]
    fn mp3_with_a_lame_tag_is_as_long_as_the_player_plays_it() {
        use lj_core::Decoder;
        let mut f = mp3_frames(1, 128);
        f[36..44].copy_from_slice(b"Info\0\0\0\x01");
        f[44..48].copy_from_slice(&100u32.to_be_bytes());
        f[48..57].copy_from_slice(b"LAME3.100");
        // Delay 576, padding 1000.
        f[69..72].copy_from_slice(&[0x24, 0x03, 0xE8]);
        f.extend(mp3_frames(100, 128));
        // 113,624 samples.
        assert_eq!(ms(&f[..]), Some(2577));
        let reader = lj_codec_mp3::reader_from(io::Cursor::new(f)).unwrap();
        let played = lj_codec_mp3::Mp3Decoder::new(reader).duration_ms();
        assert_eq!(played, Some(2577));
    }

    /// The bit rate changes later than the first frames, which share one.
    #[test]
    fn mp3_whose_rate_changes_late_has_its_frames_counted() {
        let f = [mp3_frames(20, 64), mp3_frames(400, 128)].concat();
        assert_eq!(ms(&f[..]), Some(420 * 1152 * 1000 / 44_100));
        // Past what is walked frame by frame: 17 MB of one rate, then 4 MB of another.
        let f = [mp3_frames(42_000, 128), mp3_frames(20_000, 64)].concat();
        assert_eq!(ms(&f[..]), Some(62_000 * 1152 * 1000 / 44_100));
        // One rate all through, with a damaged header in the middle: by its size, as ever.
        let mut f = mp3_frames(1000, 128);
        f[500 * 417 + 2] = 0x50;
        assert_eq!(ms(&f[..]), Some(1000 * 417 * 8 / 128));
    }

    /// The length of a joined file is that of what plays: a part of another channel count is
    /// counted, one of another sample rate is not.
    #[test]
    fn mp3_files_joined_are_as_long_as_they_play() {
        let frames = |n: u64| Some(n * 1152 * 1000 / 44_100);
        let mut mono = mp3_frames(1, 128);
        mono[3] = 0xC0;
        let f = [mp3_frames(400, 64), mono.repeat(300)].concat();
        assert_eq!(ms(&f[..]), frames(700));
        // 128 kbit/s at 48 kHz.
        let mut other = vec![0u8; 384];
        other[..4].copy_from_slice(&[0xFF, 0xFB, 0x94, 0]);
        let f = [mp3_frames(400, 128), other.repeat(400)].concat();
        assert_eq!(ms(&f[..]), frames(400));
        // Past what is walked frame by frame.
        let f = [mp3_frames(42_000, 128), other.repeat(20_000)].concat();
        assert_eq!(ms(&f[..]), frames(42_000));
    }

    #[test]
    fn mpeg_audio_in_a_wave_file_is_measured_as_mpeg() {
        let stream = [mp3_frames(1, 64), mp3_frames(1, 128)].concat().repeat(441);
        let mut f = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        f.extend([0x55, 0, 2, 0]);
        f.extend(44_100u32.to_le_bytes());
        f.extend(8000u32.to_le_bytes());
        f.extend([1, 0, 0, 0]);
        f.extend(b"data");
        f.extend((stream.len() as u32).to_le_bytes());
        f.extend(stream);
        assert_eq!(ms(&f[..]), Some(23_040));
    }

    fn ogg_page(flags: u8, granule: u64, serial: u32, seq: u32, body: &[u8]) -> Vec<u8> {
        let mut p = b"OggS\0".to_vec();
        p.push(flags);
        p.extend(granule.to_le_bytes());
        p.extend(serial.to_le_bytes());
        p.extend(seq.to_le_bytes());
        p.extend([0, 0, 0, 0, 1, body.len() as u8]);
        p.extend(body);
        let crc = p.iter().fold(0u32, |c, &b| {
            (0..8).fold(c ^ u32::from(b) << 24, |c, _| {
                (c << 1) ^ if c >> 31 == 1 { 0x04C1_1DB7 } else { 0 }
            })
        });
        p[22..26].copy_from_slice(&crc.to_le_bytes());
        p
    }

    #[test]
    fn a_chained_ogg_is_as_long_as_all_its_links() {
        let link = |serial: u32, packets: u32| {
            let head = b"OpusHead\x01\x01\0\0\x80\xBB\0\0\0\0\0";
            let mut f = ogg_page(2, 0, serial, 0, head);
            f.extend(ogg_page(0, 0, serial, 1, b"OpusTags\0\0\0\0\0\0\0\0"));
            for k in 1..=packets {
                // 20 ms a packet.
                let end = if k == packets { 4 } else { 0 };
                f.extend(ogg_page(
                    end,
                    u64::from(k) * 960,
                    serial,
                    1 + k,
                    &[31 << 3, 0],
                ));
            }
            f
        };
        assert_eq!(ms(&link(1, 50)[..]), Some(1000));
        assert_eq!(ms(&[link(1, 100), link(2, 50)].concat()[..]), Some(3000));
        // Links that share a serial number, within the last page's reach and far beyond it.
        assert_eq!(ms(&[link(1, 100), link(1, 50)].concat()[..]), Some(3000));
        assert_eq!(ms(&link(1, 9000)[..]), Some(180_000));
        for (a, b) in [(4500, 4500), (6000, 3000), (8950, 50), (3000, 6000)] {
            let f = [link(1, a), link(1, b)].concat();
            assert_eq!(ms(&f[..]), Some(180_000), "{a} and {b} packets");
        }
        let three = [link(1, 3000), link(1, 3000), link(1, 3000)].concat();
        assert_eq!(ms(&three[..]), Some(180_000));
    }

    #[test]
    fn a_chained_ogg_flac_is_as_long_as_all_its_links() {
        use lj_codecs::flac::testenc::{frame, streaminfo, Assign, Header, Info, Kind, Sub};
        // Frames of 4 ms, one a page.
        let link = |serial: u32, frames: u32, says_total: bool| {
            let total = if says_total {
                u64::from(frames) * 192
            } else {
                0
            };
            let mut head = b"\x7FFLAC\x01\0\0\x01fLaC\0\0\0\x22".to_vec();
            head.extend(streaminfo(&Info {
                rate: 48_000,
                channels: 1,
                bits: 16,
                total,
                min_block: 192,
                max_block: 192,
                md5: [0; 16],
            }));
            let mut f = ogg_page(2, 0, serial, 0, &head);
            f.extend(ogg_page(0, 0, serial, 1, b"\x84\0\0\x08\0\0\0\0\0\0\0\0"));
            for k in 1..=frames {
                let h = Header {
                    variable: false,
                    number: u64::from(k - 1),
                    rate_code: 0,
                    rate: 0,
                    size_code: 0,
                    block_code: None,
                };
                let sub = Sub::new(Kind::Constant);
                let body = frame(&h, Assign::Independent, 16, &[vec![5; 192]], &[sub]);
                let end = if k == frames { 4 } else { 0 };
                f.extend(ogg_page(end, u64::from(k) * 192, serial, 1 + k, &body));
            }
            f
        };
        for says in [true, false] {
            assert_eq!(ms(&link(1, 250, says)[..]), Some(1000));
            for (serial, a, b) in [
                (2, 500, 250),
                (1, 500, 250),
                (1, 6000, 3000),
                (1, 3000, 6000),
            ] {
                let f = [link(1, a, says), link(serial, b, says)].concat();
                let want = Some(u64::from(a + b) * 4);
                assert_eq!(ms(&f[..]), want, "{a} and {b} frames, total told: {says}");
            }
        }
    }

    #[test]
    fn tags_after_a_constant_rate_mp3_are_not_sound() {
        let mut ape = b"APETAGEX".to_vec();
        ape.extend(2000u32.to_le_bytes());
        ape.extend(20_032u32.to_le_bytes()); // the items and this footer
        ape.extend([0; 16]);
        let mut lyrics = b"LYRICSBEGININD00002".to_vec();
        lyrics.extend(b"10000021LYRICS200");
        let mut id3v1 = b"TAG".to_vec();
        id3v1.resize(128, 0);
        let f = [mp3_frames(100, 128), vec![1; 20_000], ape, lyrics, id3v1].concat();
        assert_eq!(ms(&f[..]), Some(100 * 417 * 8 / 128));
    }

    #[test]
    fn flac_without_a_total_is_measured_from_its_last_frame() {
        use lj_codecs::flac::testenc::{frame, stream, Assign, Header, Info, Kind, Sub};
        let info = Info {
            rate: 44_100,
            channels: 1,
            bits: 16,
            total: 0,
            min_block: 4410,
            max_block: 4410,
            md5: [0; 16],
        };
        let frames: Vec<Vec<u8>> = (0..25)
            .map(|number| {
                let h = Header {
                    variable: false,
                    number,
                    rate_code: 0,
                    rate: 0,
                    size_code: 0,
                    block_code: None,
                };
                // The last one is short.
                let n = if number == 24 { 441 } else { 4410 };
                let sub = Sub::new(Kind::Constant);
                frame(&h, Assign::Independent, 16, &[vec![5; n]], &[sub])
            })
            .collect();
        let f = stream(&info, &[], &frames);
        assert_eq!(ms(&f[..]), Some(2410));
        // Nothing that decodes at the end: no length.
        let mut f = stream(&info, &[], &[]);
        f.extend([0x55; 5000]);
        assert_eq!(ms(&f[..]), None);
    }

    #[test]
    fn caf_length_from_its_packet_table() {
        let cfg = lj_codec_alac::testenc::config(4096, 16, 2, 44_100);
        let packets = vec![vec![0u8; 10]; 11];
        let f = lj_codec_alac::testenc::caf(&cfg, &packets, 44_100, 700, 256);
        assert_eq!(ms(&f[..]), Some(1000));
    }

    #[test]
    fn hostile_bytes_give_none() {
        assert_eq!(ms(&b""[..]), None);
        assert_eq!(ms(&b"OggS"[..]), None);
        assert_eq!(ms(&b"ID3\x04\0\0\x7f\x7f\x7f\x7f"[..]), None);
        assert_eq!(ms(&[0xFFu8; 64][..]), None);
        let mut mp4 = vec![0, 0, 0, 0];
        mp4.extend(b"ftypmoov");
        assert_eq!(ms(&mp4[..]), None);
    }
}
