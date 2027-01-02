// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! RIFF/WAVE, RF64 and BW64 headers: integer PCM (1..=32 bits), IEEE float (32/64), G.711
//! A-law and mu-law, plain and WAVE_FORMAT_EXTENSIBLE.

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_core::{Error, Result};

use crate::pcm::{Encoding, Layout, PcmDecoder, PcmReader};
use crate::source::Source;

const FORMAT_PCM: u16 = 0x0001;
const FORMAT_FLOAT: u16 = 0x0003;
const FORMAT_ALAW: u16 = 0x0006;
const FORMAT_MULAW: u16 = 0x0007;
/// MPEG audio, Layer I or II and Layer III: a frame stream in the `data` chunk, not samples.
const FORMAT_MPEG: u16 = 0x0050;
const FORMAT_MP3: u16 = 0x0055;
const FORMAT_EXTENSIBLE: u16 = 0xFFFE;
/// Bytes 2..16 of every KSDATAFORMAT_SUBTYPE GUID whose first two bytes are a format tag.
const GUID_TAIL: [u8; 14] = [
    0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];
pub(crate) const MAX_CHANNELS: u16 = 2;
pub(crate) const MAX_RATE: u32 = 4_000_000;

/// True when the first bytes look like a WAVE file.
pub fn sniff(head: &[u8]) -> bool {
    matches!(head.get(..4), Some(b"RIFF" | b"RF64" | b"BW64")) && head.get(8..12) == Some(b"WAVE")
}

fn le16(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2)
        .map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}

fn le32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn le64(b: &[u8], at: usize) -> u64 {
    let mut v = [0u8; 8];
    if let Some(s) = b.get(at..at + 8) {
        v.copy_from_slice(s);
    }
    u64::from_le_bytes(v)
}

fn bad(msg: &str) -> Error {
    Error::Decode(format!("WAV: {msg}"))
}

struct Fmt {
    encoding: Encoding,
    channels: u16,
    rate: u32,
    valid_bits: u16,
    channel_mask: u32,
}

fn parse_fmt(b: &[u8]) -> Result<Fmt> {
    if b.len() < 16 {
        return Err(bad("fmt chunk shorter than 16 bytes"));
    }
    let mut tag = le16(b, 0);
    if matches!(tag, FORMAT_MPEG | FORMAT_MP3) {
        return Err(Error::Unsupported(crate::NOT_OUR_FORMAT.into()));
    }
    let channels = le16(b, 2);
    let rate = le32(b, 4);
    let bits = le16(b, 14);
    let mut valid_bits = bits;
    let mut channel_mask = 0;
    if tag == FORMAT_EXTENSIBLE {
        if b.len() < 40 {
            return Err(bad("extensible fmt chunk shorter than 40 bytes"));
        }
        let vb = le16(b, 18);
        if vb != 0 && vb <= bits {
            valid_bits = vb;
        }
        channel_mask = le32(b, 20);
        if b.get(26..40) != Some(&GUID_TAIL[..]) {
            return Err(Error::Unsupported(
                "WAV: unknown extensible sub-format".into(),
            ));
        }
        tag = le16(b, 24);
    }
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(Error::Unsupported(format!("WAV: {channels} channels")));
    }
    if rate == 0 || rate > MAX_RATE {
        return Err(bad(&format!("sample rate {rate}")));
    }
    let encoding = match tag {
        FORMAT_PCM => {
            if bits == 0 || bits > 32 {
                return Err(Error::Unsupported(format!("WAV: {bits}-bit PCM")));
            }
            let bytes = bits.div_ceil(8) as u8;
            // 8-bit WAVE data (and anything narrower in one byte) is offset binary.
            Encoding::Int {
                bytes,
                big_endian: false,
                unsigned: bytes == 1,
            }
        }
        FORMAT_FLOAT => match bits {
            32 => Encoding::F32 { big_endian: false },
            64 => Encoding::F64 { big_endian: false },
            _ => return Err(Error::Unsupported(format!("WAV: {bits}-bit float"))),
        },
        FORMAT_ALAW if bits == 8 => Encoding::ALaw,
        FORMAT_MULAW if bits == 8 => Encoding::MuLaw,
        _ => {
            return Err(Error::Unsupported(format!(
                "WAV: format tag 0x{tag:04X} ({bits}-bit) is not supported"
            )))
        }
    };
    if !matches!(encoding, Encoding::Int { .. }) {
        valid_bits = encoding.int_bits() as u16;
    }
    if usize::from(le16(b, 12)) != encoding.bytes() * usize::from(channels) {
        return Err(bad("mobile: inconsistent WAVE block alignment"));
    }
    Ok(Fmt {
        encoding,
        channels,
        rate,
        valid_bits,
        channel_mask,
    })
}

fn is_chunk_id(id: &[u8]) -> bool {
    id.len() == 4 && id.iter().all(|&c| (0x20..=0x7E).contains(&c))
}

fn id_at<R: Read + Seek>(src: &mut Source<R>, pos: u64) -> Result<bool> {
    src.seek_to(pos)?;
    src.fill(4)?;
    Ok(src.bytes().get(..4).is_some_and(is_chunk_id))
}

/// Parses the header and returns the sample layout, leaving `src` anywhere.
pub(crate) fn parse<R: Read + Seek>(src: &mut Source<R>) -> Result<Layout> {
    let head: [u8; 12] = src
        .read_array()
        .map_err(|_| Error::Unsupported("not a WAV file".into()))?;
    if !sniff(&head) {
        return Err(Error::Unsupported("not a WAV file".into()));
    }
    let rf64 = &head[..4] != b"RIFF";
    let riff_size = le32(&head, 4);
    let file_len = src.len();
    let mut ds64_data: Option<u64> = None;
    let mut fmt: Option<Fmt> = None;
    // (start, size or None when unknown)
    let mut data: Option<(u64, Option<u64>)> = None;

    loop {
        if src.fill(8)? < 8 {
            break;
        }
        let mut id = [0u8; 4];
        id.copy_from_slice(src.bytes().get(..4).unwrap_or(&[0; 4]));
        if !is_chunk_id(&id) {
            break;
        }
        let size = le32(src.bytes(), 4);
        src.consume(8);
        let body = src.pos();
        let mut chunk_len = size as u64;
        match &id {
            b"ds64" if rf64 => {
                let mut b = [0u8; 28];
                let n = src.read_into(&mut b)?;
                if n >= 16 {
                    ds64_data = Some(le64(&b, 8));
                }
            }
            b"fmt " => {
                let mut b = vec![0u8; (size as usize).min(64)];
                let n = src.read_into(&mut b)?;
                b.truncate(n);
                fmt = Some(parse_fmt(&b)?);
            }
            b"data" => {
                let declared = if rf64 && size == u32::MAX {
                    ds64_data
                } else if size == u32::MAX
                    || (size == 0 && (riff_size == u32::MAX || u64::from(riff_size) + 8 <= body))
                {
                    // Written to a pipe, or by a program that ended before it closed the file: the
                    // size was never filled in, and the whole is said to end where the sound begins.
                    None
                } else {
                    Some(size as u64)
                };
                let room = file_len.saturating_sub(body);
                let sized = declared.map(|d| d.min(room));
                data = Some((body, sized));
                match sized {
                    Some(s) if fmt.is_none() => chunk_len = s,
                    _ => break,
                }
            }
            _ => {}
        }
        let next = body.saturating_add(chunk_len);
        let padded = next.saturating_add(chunk_len & 1);
        if padded >= file_len {
            break;
        }
        // Some writers forget the pad byte after an odd-sized chunk.
        let pos = if chunk_len & 1 == 1 && !id_at(src, padded)? && id_at(src, next)? {
            next
        } else {
            padded
        };
        src.seek_to(pos)?;
    }

    let fmt = fmt.ok_or_else(|| bad("no fmt chunk before the end of the header"))?;
    let (start, size) = data.ok_or_else(|| bad("no data chunk"))?;
    let frame_bytes = (fmt.encoding.bytes() * fmt.channels as usize) as u64;
    let frames = size.map(|s| s / frame_bytes);
    Ok(Layout {
        sample_rate: fmt.rate,
        channels: fmt.channels,
        encoding: fmt.encoding,
        valid_bits: fmt.valid_bits,
        data_start: start,
        frames,
        channel_mask: fmt.channel_mask,
    })
}

pub type WavReader<R> = PcmReader<R>;

/// Opens a WAVE file for exact sample access.
pub fn open_reader(path: &Path) -> Result<WavReader<File>> {
    reader_from(File::open(path)?)
}

/// Parses a WAVE stream from any reader.
pub fn reader_from<R: Read + Seek>(r: R) -> Result<WavReader<R>> {
    let mut src = Source::new(r)?;
    let layout = parse(&mut src)?;
    PcmReader::new(src, layout)
}

/// Opens a WAVE file as a `Decoder`.
pub fn open(path: &Path) -> Result<PcmDecoder<File>> {
    Ok(PcmDecoder::new(open_reader(path)?))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Cursor;

    pub(crate) fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.extend_from_slice(&(body.len() as u32).to_le_bytes());
        v.extend_from_slice(body);
        if body.len() % 2 == 1 {
            v.push(0);
        }
        v
    }

    pub(crate) fn fmt_body(tag: u16, ch: u16, rate: u32, bits: u16) -> Vec<u8> {
        let ba = ch * bits.div_ceil(8);
        let mut b = Vec::new();
        b.extend_from_slice(&tag.to_le_bytes());
        b.extend_from_slice(&ch.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * ba as u32).to_le_bytes());
        b.extend_from_slice(&ba.to_le_bytes());
        b.extend_from_slice(&bits.to_le_bytes());
        b
    }

    pub(crate) fn wav(chunks: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = chunks.concat();
        let mut v = b"RIFF".to_vec();
        v.extend_from_slice(&(body.len() as u32 + 4).to_le_bytes());
        v.extend_from_slice(b"WAVE");
        v.extend_from_slice(&body);
        v
    }

    #[test]
    fn pcm16_with_odd_chunk_before_fmt() {
        let samples: Vec<i16> = vec![0, 1, -1, 32767, -32768, 1234];
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let file = wav(&[
            chunk(b"junk", &[1, 2, 3]),
            chunk(b"fmt ", &fmt_body(1, 2, 44100, 16)),
            chunk(b"data", &data),
            chunk(b"LIST", b"INFOxxxx"),
        ]);
        let mut r = reader_from(Cursor::new(file)).unwrap();
        assert_eq!(r.total_frames(), 3);
        let mut out = Vec::new();
        assert_eq!(r.read_i32(&mut out, 100).unwrap(), 3);
        assert_eq!(out, samples.iter().map(|&s| s as i32).collect::<Vec<_>>());
        assert_eq!(r.read_i32(&mut out, 100).unwrap(), 0);
        r.seek_frame(2).unwrap();
        r.read_i32(&mut out, 100).unwrap();
        assert_eq!(out, [-32768, 1234]);
    }

    #[test]
    fn mpeg_audio_in_a_wave_file_is_left_to_its_decoder() {
        for tag in [0x50, 0x55] {
            // Writers put 0 in the bit depth of these.
            let file = wav(&[
                chunk(b"fmt ", &fmt_body(tag, 2, 44100, 0)),
                chunk(b"data", &[0xFF; 64]),
            ]);
            let e = reader_from(Cursor::new(file)).err().expect("no PCM");
            assert!(crate::is_not_our_format(&e), "tag {tag:#x}: {e}");
        }
    }

    #[test]
    fn extensible_24_in_32_and_streamed_size() {
        let mut fmt = fmt_body(FORMAT_EXTENSIBLE, 1, 48000, 32);
        fmt.extend_from_slice(&22u16.to_le_bytes());
        fmt.extend_from_slice(&24u16.to_le_bytes());
        fmt.extend_from_slice(&4u32.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&GUID_TAIL);
        let vals = [0x7FFF_FF00u32 as i32, -256, 0];
        let data: Vec<u8> = vals.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut file = wav(&[chunk(b"fmt ", &fmt)]);
        file.extend_from_slice(b"data");
        file.extend_from_slice(&u32::MAX.to_le_bytes());
        file.extend_from_slice(&data);
        file.extend_from_slice(&[1, 2]); // partial frame at the end
        let mut r = reader_from(Cursor::new(file)).unwrap();
        assert_eq!(r.layout().valid_bits, 24);
        assert_eq!(r.layout().frames, None);
        assert_eq!(r.total_frames(), 3);
        let mut out = Vec::new();
        assert_eq!(r.read_i32(&mut out, 100).unwrap(), 3);
        assert_eq!(out, vals);
    }

    #[test]
    fn an_extensible_header_names_the_speakers_of_its_channels() {
        use lj_core::Decoder;
        // 5.1 with side surrounds (FL FR FC LFE SL SR): the data is already in mask bit order.
        let mut fmt = fmt_body(FORMAT_EXTENSIBLE, 6, 48000, 16);
        fmt.extend_from_slice(&22u16.to_le_bytes());
        fmt.extend_from_slice(&16u16.to_le_bytes());
        fmt.extend_from_slice(&0x60Fu32.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&GUID_TAIL);
        let frame: Vec<i16> = (1..=6).map(|c| c * 1000).collect();
        let data: Vec<u8> = frame.iter().flat_map(|s| s.to_le_bytes()).collect();
        let file = wav(&[chunk(b"fmt ", &fmt), chunk(b"data", &data)]);
        let mut d = PcmDecoder::new(reader_from(Cursor::new(file)).unwrap());
        let layout = d.channel_layout();
        assert_eq!((layout.channels, layout.mask), (6, 0x60F));
        assert_eq!(layout.speaker(4), Some(0x200));
        let mut out = Vec::new();
        assert_eq!(d.read(&mut out).unwrap(), 1);
        let want: Vec<f32> = frame.iter().map(|&s| s as f32 / 32768.0).collect();
        assert_eq!(out, want);
        // A plain header names none: the conventional 5.1.
        let file = wav(&[
            chunk(b"fmt ", &fmt_body(1, 6, 48000, 16)),
            chunk(b"data", &data),
        ]);
        let d = PcmDecoder::new(reader_from(Cursor::new(file)).unwrap());
        assert_eq!(d.channel_layout(), lj_core::ChannelLayout::default_for(6));
    }

    #[test]
    fn a_recording_never_closed_plays_to_the_end_of_the_file() {
        let head = wav(&[
            chunk(b"fmt ", &fmt_body(1, 2, 44_100, 16)),
            chunk(b"data", &[]),
        ]);
        let frames = |file: Vec<u8>| reader_from(Cursor::new(file)).unwrap().total_frames();
        assert_eq!(frames([&head[..], &[1; 4_000]].concat()), 1_000);
        let mut early = head.clone();
        early[4..8].copy_from_slice(&8u32.to_le_bytes());
        assert_eq!(frames([&early[..], &[1; 4_000]].concat()), 1_000);
        assert_eq!(frames(head), 0);
        // Nothing recorded, and a chunk after it: the sizes are true.
        let empty = wav(&[
            chunk(b"fmt ", &fmt_body(1, 2, 44_100, 16)),
            chunk(b"data", &[]),
            chunk(b"LIST", &[0; 8]),
        ]);
        assert_eq!(frames(empty), 0);
    }

    #[test]
    fn rf64_uses_ds64_size() {
        let data: Vec<u8> = [5i16, -5, 7, -7]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let mut ds64 = Vec::new();
        ds64.extend_from_slice(&0u64.to_le_bytes());
        ds64.extend_from_slice(&6u64.to_le_bytes()); // only 3 of the 4 samples
        ds64.extend_from_slice(&3u64.to_le_bytes());
        ds64.extend_from_slice(&0u32.to_le_bytes());
        let mut body = chunk(b"ds64", &ds64);
        body.extend(chunk(b"fmt ", &fmt_body(1, 1, 8000, 16)));
        body.extend_from_slice(b"data");
        body.extend_from_slice(&u32::MAX.to_le_bytes());
        body.extend_from_slice(&data);
        let mut file = b"RF64".to_vec();
        file.extend_from_slice(&u32::MAX.to_le_bytes());
        file.extend_from_slice(b"WAVE");
        file.extend_from_slice(&body);
        let mut r = reader_from(Cursor::new(file)).unwrap();
        assert_eq!(r.total_frames(), 3);
        let mut out = Vec::new();
        r.read_i32(&mut out, 10).unwrap();
        assert_eq!(out, [5, -5, 7]);
    }

    #[test]
    fn rejects_other_formats() {
        let file = wav(&[
            chunk(b"fmt ", &fmt_body(2, 1, 8000, 4)),
            chunk(b"data", &[0; 4]),
        ]);
        assert!(matches!(
            reader_from(Cursor::new(file)),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            reader_from(Cursor::new(b"OggS\0\0\0\0\0\0\0\0".to_vec())),
            Err(Error::Unsupported(_))
        ));
    }
}
