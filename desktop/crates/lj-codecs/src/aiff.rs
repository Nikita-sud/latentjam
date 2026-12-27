// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! AIFF and AIFF-C headers with uncompressed samples: big-endian integers (`NONE`, `twos`,
//! `in24`, `in32`), little-endian integers (`sowt`, `23ni`, `42ni`), unsigned bytes (`raw `),
//! floats (`fl32`, `fl64`) and G.711 (`alaw`, `ulaw`).

use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use lj_core::{Error, Result};

use crate::pcm::{Encoding, Layout, PcmDecoder, PcmReader};
use crate::source::Source;
use crate::wav::{MAX_CHANNELS, MAX_RATE};

/// True when the first bytes look like an AIFF or AIFF-C file.
pub fn sniff(head: &[u8]) -> bool {
    head.get(..4) == Some(b"FORM") && matches!(head.get(8..12), Some(b"AIFF" | b"AIFC"))
}

fn be16(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2)
        .map_or(0, |s| u16::from_be_bytes([s[0], s[1]]))
}

fn be32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map_or(0, |s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn bad(msg: &str) -> Error {
    Error::Decode(format!("AIFF: {msg}"))
}

/// The 80-bit IEEE 754 extended sample rate, rounded to whole hertz. `None` when it is not a
/// positive number in range.
fn extended_to_rate(b: &[u8]) -> Option<u32> {
    let se = be16(b, 0);
    if se & 0x8000 != 0 {
        return None;
    }
    let exp = (se & 0x7FFF) as i32;
    let mut m = [0u8; 8];
    m.copy_from_slice(b.get(2..10)?);
    let mant = u64::from_be_bytes(m);
    // value = mant * 2^(exp - 16383 - 63)
    let shift = exp - 16383 - 63;
    let v: u64 = if shift >= 0 {
        if shift > 32 {
            return None;
        }
        mant.checked_shl(shift as u32)
            .filter(|x| x >> shift == mant)?
    } else {
        let s = (-shift) as u32;
        if s >= 64 {
            0
        } else {
            // Round half up on the first dropped bit.
            (mant >> s) + ((mant >> (s - 1)) & 1)
        }
    };
    u32::try_from(v).ok().filter(|&r| r > 0 && r <= MAX_RATE)
}

struct Comm {
    channels: u16,
    frames: u32,
    bits: u16,
    rate: u32,
    encoding: Encoding,
}

fn parse_comm(b: &[u8], aifc: bool) -> Result<Comm> {
    if b.len() < 18 {
        return Err(bad("COMM chunk too short"));
    }
    let channels = be16(b, 0);
    let frames = be32(b, 2);
    let bits = be16(b, 6);
    let rate = extended_to_rate(b.get(8..18).unwrap_or(&[]))
        .ok_or_else(|| bad("sample rate out of range"))?;
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(Error::Unsupported(format!("AIFF: {channels} channels")));
    }
    let compression: [u8; 4] = if aifc {
        let mut c = [0u8; 4];
        c.copy_from_slice(
            b.get(18..22)
                .ok_or_else(|| bad("AIFC COMM without compression type"))?,
        );
        c
    } else {
        *b"NONE"
    };
    let int = |bytes: u16, big_endian: bool| -> Result<Encoding> {
        if bytes == 0 || bytes > 4 {
            return Err(Error::Unsupported(format!(
                "AIFF: {bits}-bit integer samples"
            )));
        }
        Ok(Encoding::Int {
            bytes: bytes as u8,
            big_endian,
            unsigned: false,
        })
    };
    let encoding = match &compression {
        b"NONE" | b"twos" => int(bits.div_ceil(8), true)?,
        b"sowt" => int(bits.div_ceil(8), false)?,
        b"in24" => int(3, true)?,
        b"in32" => int(4, true)?,
        b"23ni" => int(3, false)?,
        b"42ni" => int(4, false)?,
        b"raw " => Encoding::Int {
            bytes: 1,
            big_endian: true,
            unsigned: true,
        },
        b"fl32" | b"FL32" => Encoding::F32 { big_endian: true },
        b"fl64" | b"FL64" => Encoding::F64 { big_endian: true },
        b"alaw" | b"ALAW" => Encoding::ALaw,
        b"ulaw" | b"ULAW" => Encoding::MuLaw,
        other => {
            return Err(Error::Unsupported(format!(
                "AIFF-C compression '{}' is not supported",
                String::from_utf8_lossy(other)
            )))
        }
    };
    Ok(Comm {
        channels,
        frames,
        bits,
        rate,
        encoding,
    })
}

pub(crate) fn parse<R: Read + Seek>(src: &mut Source<R>) -> Result<Layout> {
    let head: [u8; 12] = src
        .read_array()
        .map_err(|_| Error::Unsupported("not an AIFF file".into()))?;
    if !sniff(&head) {
        return Err(Error::Unsupported("not an AIFF file".into()));
    }
    let aifc = &head[8..12] == b"AIFC";
    let file_len = src.len();
    let mut comm: Option<Comm> = None;
    // (start of samples, bytes of samples)
    let mut ssnd: Option<(u64, u64)> = None;
    let mut unpatched = false;
    while comm.is_none() || ssnd.is_none() {
        if src.fill(8)? < 8 {
            break;
        }
        let mut id = [0u8; 4];
        id.copy_from_slice(src.bytes().get(..4).unwrap_or(&[0; 4]));
        let size = be32(src.bytes(), 4) as u64;
        src.consume(8);
        let body = src.pos();
        match &id {
            b"COMM" => {
                let mut c = vec![0u8; (size as usize).min(64)];
                let n = src.read_into(&mut c)?;
                c.truncate(n);
                comm = Some(parse_comm(&c, aifc)?);
            }
            b"SSND" => {
                let h: [u8; 8] = src.read_array().map_err(|_| bad("SSND chunk cut short"))?;
                let offset = be32(&h, 0) as u64;
                let start = body + 8 + offset;
                // A size of zero (or past the end) comes from writers that never patched it.
                // Or they wrote that of no samples yet, and the whole ends where these begin.
                let form = u64::from(be32(&head, 4));
                unpatched = size < 8 || (size == 8 + offset && form + 8 <= start);
                let declared = if unpatched {
                    u64::MAX
                } else {
                    size - 8 - offset.min(size - 8)
                };
                let len = declared.min(file_len.saturating_sub(start));
                ssnd = Some((start, len));
            }
            _ => {}
        }
        let next = body.saturating_add(size).saturating_add(size & 1);
        if next >= file_len {
            break;
        }
        src.seek_to(next)?;
    }
    let comm = comm.ok_or_else(|| bad("no COMM chunk"))?;
    let (start, len) = ssnd.ok_or_else(|| bad("no SSND chunk"))?;
    let frame_bytes = (comm.encoding.bytes() * comm.channels as usize) as u64;
    let stored = len / frame_bytes;
    // Such a writer left COMM's count at zero too.
    let frames = if unpatched && comm.frames == 0 {
        stored
    } else {
        stored.min(comm.frames as u64)
    };
    let valid_bits = match comm.encoding {
        Encoding::Int { .. } => comm.bits.clamp(1, comm.encoding.int_bits() as u16),
        e => e.int_bits() as u16,
    };
    Ok(Layout {
        sample_rate: comm.rate,
        channels: comm.channels,
        encoding: comm.encoding,
        valid_bits,
        data_start: start,
        frames: Some(frames),
        channel_mask: 0,
    })
}

pub type AiffReader<R> = PcmReader<R>;

/// Opens an AIFF file for exact sample access.
pub fn open_reader(path: &Path) -> Result<AiffReader<File>> {
    reader_from(File::open(path)?)
}

/// Parses an AIFF stream from any reader.
pub fn reader_from<R: Read + Seek>(r: R) -> Result<AiffReader<R>> {
    let mut src = Source::new(r)?;
    let layout = parse(&mut src)?;
    PcmReader::new(src, layout)
}

/// Opens an AIFF file as a `Decoder`.
pub fn open(path: &Path) -> Result<PcmDecoder<File>> {
    Ok(PcmDecoder::new(open_reader(path)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn ext(rate: u32) -> [u8; 10] {
        // Normalise so the top mantissa bit is set.
        let lz = rate.leading_zeros();
        let mant = (rate as u64) << (32 + lz);
        let exp = 16383 + 31 - lz as u16;
        let mut b = [0u8; 10];
        b[..2].copy_from_slice(&exp.to_be_bytes());
        b[2..].copy_from_slice(&mant.to_be_bytes());
        b
    }

    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.extend_from_slice(&(body.len() as u32).to_be_bytes());
        v.extend_from_slice(body);
        if body.len() % 2 == 1 {
            v.push(0);
        }
        v
    }

    fn aiff(kind: &[u8; 4], chunks: &[Vec<u8>]) -> Vec<u8> {
        let body = chunks.concat();
        let mut v = b"FORM".to_vec();
        v.extend_from_slice(&(body.len() as u32 + 4).to_be_bytes());
        v.extend_from_slice(kind);
        v.extend_from_slice(&body);
        v
    }

    #[test]
    fn rates() {
        for r in [8000, 11025, 22050, 44100, 48000, 96000, 192000, 7] {
            assert_eq!(extended_to_rate(&ext(r)), Some(r));
        }
        assert_eq!(extended_to_rate(&[0; 10]), None);
    }

    #[test]
    fn aiff_and_sowt_after_ssnd() {
        let mut comm = Vec::new();
        comm.extend_from_slice(&2u16.to_be_bytes());
        comm.extend_from_slice(&2u32.to_be_bytes());
        comm.extend_from_slice(&16u16.to_be_bytes());
        comm.extend_from_slice(&ext(44100));
        let samples = [1i16, -2, 300, -32768];
        let be: Vec<u8> = samples.iter().flat_map(|s| s.to_be_bytes()).collect();
        let mut ssnd = vec![0u8; 8];
        ssnd.extend_from_slice(&be);
        // SSND before COMM is allowed.
        let file = aiff(b"AIFF", &[chunk(b"SSND", &ssnd), chunk(b"COMM", &comm)]);
        let mut r = reader_from(Cursor::new(file)).unwrap();
        let mut out = Vec::new();
        assert_eq!(r.read_i32(&mut out, 10).unwrap(), 2);
        assert_eq!(out, [1, -2, 300, -32768]);

        let mut comm_c = comm.clone();
        comm_c.extend_from_slice(b"sowt");
        comm_c.extend_from_slice(&[0, 0]);
        let le: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut ssnd = vec![0u8; 8];
        ssnd.extend_from_slice(&le);
        let file = aiff(b"AIFC", &[chunk(b"COMM", &comm_c), chunk(b"SSND", &ssnd)]);
        let mut r = reader_from(Cursor::new(file)).unwrap();
        r.read_i32(&mut out, 10).unwrap();
        assert_eq!(out, [1, -2, 300, -32768]);
    }

    /// A recording cut short: neither the frame count nor the size of the samples was filled in.
    #[test]
    fn a_file_whose_sizes_were_never_written_plays_to_its_end() {
        let file = |frames: u32, size: u32| {
            let mut comm = 1u16.to_be_bytes().to_vec();
            comm.extend_from_slice(&frames.to_be_bytes());
            comm.extend_from_slice(&16u16.to_be_bytes());
            comm.extend_from_slice(&ext(44100));
            let mut ssnd = b"SSND".to_vec();
            ssnd.extend_from_slice(&size.to_be_bytes());
            ssnd.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 2, 0, 3]);
            aiff(b"AIFF", &[chunk(b"COMM", &comm), ssnd])
        };
        for (frames, size, want) in [(0, 0, 3), (2, 0, 2), (0, 14, 0), (3, 14, 3)] {
            let mut r = reader_from(Cursor::new(file(frames, size))).unwrap();
            let mut out = Vec::new();
            let n = r.read_i32(&mut out, 10).unwrap();
            assert_eq!(n, want, "{frames} frames, size {size}");
            assert_eq!(out[..], [1, 2, 3][..want]);
        }
        // The size of no samples, and the whole said to end where they begin.
        let mut early = file(0, 8);
        let begin = early.len() as u32 - 6;
        early[4..8].copy_from_slice(&(begin - 8).to_be_bytes());
        let r = reader_from(Cursor::new(early)).unwrap();
        assert_eq!(r.total_frames(), 3);
    }
}
