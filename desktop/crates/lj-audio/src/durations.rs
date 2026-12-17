// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A file's playing time from its container's own header fields, with no decoder: a scan must not
//! decode a library to learn how long its songs are.
//!
//! Covers FLAC (STREAMINFO), MP4 (`mvhd`), Ogg Opus, Vorbis and FLAC (the last page's granule
//! position), WAV (`fmt ` and `data`), Matroska/WebM (the Segment's Duration less CodecDelay)
//! and MP3 (the Xing/Info frame count, else the first frame's
//! bit rate over the audio's length). `None` for anything else or anything malformed; the player
//! then learns the length when the file is opened.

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
    } else if at(&head, 4, b"ftyp") {
        mp4(source)
    } else if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        lj_tags::matroska::duration_ms(source)
    } else if head.starts_with(b"ID3") {
        let after = id3_length(source);
        match read(source, after, 4) {
            Some(next) if next == b"fLaC" => flac(source, after.checked_add(4)?),
            _ => mp3(source, after),
        }
    } else {
        mp3(source, 0)
    }?;
    (ms > 0).then_some(ms)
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
fn flac(source: &dyn RandomAccessSource, blocks: u64) -> Option<u64> {
    let b = read(source, blocks, 4 + 34)?;
    if b[0] & 0x7F != 0 {
        return None;
    }
    let rate = (u8_at(&b, 14)? << 12) | (u8_at(&b, 15)? << 4) | (u8_at(&b, 16)? >> 4);
    let samples = ((u8_at(&b, 17)? & 0x0F) << 32) | u32be(&b, 18)?;
    if rate == 0 || samples == 0 {
        return None;
    }
    Some(samples * 1000 / rate)
}

fn wav(source: &dyn RandomAccessSource) -> Option<u64> {
    let len = source.len();
    let mut pos = 12u64;
    let mut byte_rate = 0u64;
    while pos.checked_add(8)? <= len {
        let chunk = read(source, pos, 8)?;
        let size = u32le(&chunk, 4)?;
        if chunk.starts_with(b"fmt ") {
            byte_rate = u32le(&read(source, pos + 8, 16)?, 8)?;
        } else if chunk.starts_with(b"data") {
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
    // The last page starts within the final 64 KiB (a page is at most 65,307 bytes).
    let tail_len = len.min(65_536 + 27);
    let tail = read(source, len - tail_len, tail_len)?;
    let mut i = tail.len().checked_sub(27)?;
    loop {
        if at(&tail, i, b"OggS") {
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

const MPEG1_L3: [u64; 16] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
];
const MPEG2_L3: [u64; 16] = [
    0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
];
const RATES: [u64; 4] = [44_100, 48_000, 32_000, 0];

/// Layer III only. The first frame within 64 KiB of `audio_start` names the stream.
fn mp3(source: &dyn RandomAccessSource, audio_start: u64) -> Option<u64> {
    let len = source.len();
    let window = read(
        source,
        audio_start,
        len.checked_sub(audio_start)?.min(65_536),
    )?;
    for i in 0..window.len().saturating_sub(3) {
        if window[i] != 0xFF || window[i + 1] & 0xE0 != 0xE0 {
            continue;
        }
        let version = window[i + 1] >> 3 & 3; // 3 = MPEG-1, 2 = MPEG-2, 0 = MPEG-2.5
        let layer = window[i + 1] >> 1 & 3; // 1 = Layer III
        let bitrate_index = usize::from(window[i + 2] >> 4);
        let rate_index = usize::from(window[i + 2] >> 2 & 3);
        if version == 1 || layer != 1 || !(1..=14).contains(&bitrate_index) || rate_index == 3 {
            continue;
        }
        let rate = RATES[rate_index]
            >> match version {
                3 => 0,
                2 => 1,
                _ => 2,
            };
        let table = if version == 3 { MPEG1_L3 } else { MPEG2_L3 };
        let bitrate = table[bitrate_index] * 1000;
        let samples_per_frame: u64 = if version == 3 { 1152 } else { 576 };
        let mono = window[i + 3] >> 6 == 3;
        let side = match (version == 3, mono) {
            (true, true) => 17,
            (true, false) => 32,
            (false, true) => 9,
            (false, false) => 17,
        };
        let tag = i + 4 + side;
        if (at(&window, tag, b"Xing") || at(&window, tag, b"Info"))
            && u32be(&window, tag + 4).is_some_and(|flags| flags & 1 != 0)
        {
            if let Some(frames) = u32be(&window, tag + 8).filter(|&f| f > 0) {
                return Some(frames * samples_per_frame * 1000 / rate);
            }
        }
        // No frame count: constant bit rate is assumed.
        let audio_bytes = len - audio_start - i as u64;
        return Some(audio_bytes * 8 * 1000 / bitrate);
    }
    None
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
