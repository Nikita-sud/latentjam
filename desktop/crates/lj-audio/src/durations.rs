// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A file's playing time from its container's own header fields, with no sound decoded: a scan
//! must not decode a library to learn how long its songs are.
//!
//! Covers FLAC (STREAMINFO, else its last frame), MP4 (`mvhd`), Ogg Opus, Vorbis and FLAC (the
//! last page's granule position; a chained file is walked through), WAV (`fmt ` and `data`),
//! RF64 and AIFF (their frame counts), CAF with Apple Lossless (its packet table),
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
        flac(source, 4)
    } else if head.starts_with(b"OggS") {
        ogg(source)
    } else if head.starts_with(b"RIFF") && at(&head, 8, b"WAVE") {
        wav(source)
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
            Some(next) if next == b"fLaC" => flac(source, after.checked_add(4)?),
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
}

impl<'a> Stream<'a> {
    fn new(source: &'a dyn RandomAccessSource) -> Self {
        Stream { source, pos: 0 }
    }
}

impl Read for Stream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.source.len().saturating_sub(self.pos);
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
            SeekFrom::End(d) => self.source.len().checked_add_signed(d),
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
/// An encoder that could not go back to write the total leaves it 0; the readers then take it
/// from the end of the stream: the last frame that decodes, or the last Ogg page.
fn flac(source: &dyn RandomAccessSource, blocks: u64) -> Option<u64> {
    let b = read(source, blocks, 4 + 34)?;
    if b[0] & 0x7F != 0 {
        return None;
    }
    let rate = (u8_at(&b, 14)? << 12) | (u8_at(&b, 15)? << 4) | (u8_at(&b, 16)? >> 4);
    let samples = ((u8_at(&b, 17)? & 0x0F) << 32) | u32be(&b, 18)?;
    if rate == 0 {
        return None;
    }
    let samples = if samples > 0 {
        samples
    } else if read(source, 0, 4)? == b"OggS" {
        let reader = lj_codecs::oggflac::OggFlacReader::new(Stream::new(source)).ok()?;
        reader.total_samples()?
    } else {
        let reader = lj_codecs::flac::FlacReader::new(Stream::new(source)).ok()?;
        reader.total_samples()?
    };
    Some(samples.checked_mul(1000)? / rate)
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
    let rate = u64::from(reader.layout().sample_rate);
    reader.total_frames().checked_mul(1000)?.checked_div(rate)
}

/// Apple Lossless in a CAF file: the frames of its packet table.
fn caf(source: &dyn RandomAccessSource) -> Option<u64> {
    let reader = lj_codec_alac::reader_from(Stream::new(source)).ok()?;
    let rate = u64::from(reader.sample_rate());
    reader.total_frames().checked_mul(1000)?.checked_div(rate)
}

/// Walks the top-level boxes to `moov`, then its children to `mvhd`: time scale and duration.
fn mp4(source: &dyn RandomAccessSource) -> Option<u64> {
    let moov = find_box(source, 0, source.len(), b"moov")?;
    let mvhd = find_box(source, moov.0, moov.1, b"mvhd")?;
    let body = read(source, mvhd.0, (mvhd.1 - mvhd.0).min(32))?;
    let (scale, units) = if u8_at(&body, 0)? == 1 {
        (u32be(&body, 20)?, u64be(&body, 24)?)
    } else {
        (u32be(&body, 12)?, u32be(&body, 16)?)
    };
    if scale == 0 {
        return None;
    }
    units.checked_mul(1000).map(|v| v / scale)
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
/// page's granule position. Opus counts granules at 48 kHz whatever the input rate, minus its
/// pre-skip.
fn ogg(source: &dyn RandomAccessSource) -> Option<u64> {
    let len = source.len();
    let first = read(source, 0, len.min(64))?;
    let segments = usize::from(*first.get(26)?);
    let packet = 27 + segments;
    let (rate, pre_skip) = if at(&first, packet, b"OpusHead") {
        let skip = u8_at(&first, packet + 10)? | (u8_at(&first, packet + 11)? << 8);
        (48_000, skip)
    } else if at(&first, packet, b"\x01vorbis") {
        (u32le(&first, packet + 12)?, 0)
    } else if at(&first, packet, b"\x7FFLAC") {
        // Ogg FLAC: "\x7FFLAC", version, header count, "fLaC", then STREAMINFO.
        return flac(source, packet as u64 + 13);
    } else {
        return None;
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
            // All ones means "no packet ends on this page".
            if granule > 0 && granule != u64::MAX {
                return granule
                    .saturating_sub(pre_skip)
                    .checked_mul(1000)
                    .map(|v| v / rate);
            }
        }
        i = i.checked_sub(1)?;
    }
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
    let (frames, rate) = match lj_codec_vorbis::VorbisReader::new(Stream::new(source)) {
        Ok(v) => (v.total_frames(), v.info().sample_rate),
        Err(_) => {
            let o = lj_codec_opus::OpusReader::new(Stream::new(source)).ok()?;
            (o.total_frames(), lj_codec_opus::RATE)
        }
    };
    frames.checked_mul(1000)?.checked_div(u64::from(rate))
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
                (&self.0[..]).read_at(offset, buf)
            }
        }
        let mut f = b"RIFF\0\0\0\0WAVE".to_vec();
        f.resize(1 << 20, 0);
        let source = Counting(f, std::cell::Cell::new(0));
        assert_eq!(duration_ms(&source), None);
        assert!(source.1.get() < 10, "{} reads", source.1.get());
    }

    fn zz_measure() {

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
