// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Not a Kotlin port: the helpers of the safety, fuzz and real-file tests. The audio extractor here
// is written separately from the codecs (it shares no code with them), so a test that compares
// its answer before and after a write does not take the codec's own word for where the audio is.

#![allow(dead_code)]

/// A small fixed-seed generator (xorshift64*), for reproducible damage.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }
}

/// One damaged copy of `data`: flipped bits, overwritten, cut, inserted, duplicated or deleted
/// runs, in random combinations.
pub fn damage(data: &[u8], rng: &mut Rng) -> Vec<u8> {
    let mut out = data.to_vec();
    let steps = 1 + rng.below(4);
    for _ in 0..steps {
        if out.is_empty() {
            out.push(rng.next() as u8);
            continue;
        }
        // Damage near the head more often: that is where every container keeps its structure.
        let at = if rng.below(3) == 0 {
            rng.below(out.len())
        } else {
            rng.below(out.len().min(512))
        };
        match rng.below(8) {
            0 => out[at] ^= 1 << rng.below(8),
            1 => out[at] = rng.next() as u8,
            2 => out[at] = [0x00, 0xFF, 0x7F, 0x80][rng.below(4)],
            3 => out.truncate(at),
            4 => {
                let n = 1 + rng.below(16);
                let bytes: Vec<u8> = (0..n).map(|_| rng.next() as u8).collect();
                out.splice(at..at, bytes);
            }
            5 => {
                let end = (at + 1 + rng.below(64)).min(out.len());
                out.drain(at..end);
            }
            6 => {
                let end = (at + 1 + rng.below(64)).min(out.len());
                let run = out[at..end].to_vec();
                out.splice(at..at, run);
            }
            _ => {
                // A size field set large: four bytes of 0xFF or a big-endian length past the end.
                let end = (at + 4).min(out.len());
                for b in &mut out[at..end] {
                    *b = 0xFF;
                }
            }
        }
    }
    out
}

fn be32(b: &[u8], at: usize) -> Option<u64> {
    let x = b.get(at..at + 4)?;
    Some(u64::from(u32::from_be_bytes([x[0], x[1], x[2], x[3]])))
}

/// The audio of an MP3 (raw stream after an ID3v2 tag, without ID3v1 trailers), a FLAC (the
/// frames after the metadata blocks), an MP4 (every top-level `mdat` payload, in order) or an Ogg
/// stream (see [`ogg_audio`]). `None` when the file is not one of these or does not walk.
pub fn audio_bytes(data: &[u8]) -> Option<Vec<u8>> {
    if data.starts_with(b"fLaC") {
        return flac_audio(data);
    }
    if data.starts_with(b"OggS") {
        return ogg_audio(data);
    }
    if data.get(4..8) == Some(b"ftyp") {
        return mp4_audio(data);
    }
    mp3_audio(data)
}

fn mp3_audio(data: &[u8]) -> Option<Vec<u8>> {
    let mut start = 0usize;
    if data.starts_with(b"ID3") {
        let h = data.get(..10)?;
        let size = (usize::from(h[6] & 0x7F) << 21)
            | (usize::from(h[7] & 0x7F) << 14)
            | (usize::from(h[8] & 0x7F) << 7)
            | usize::from(h[9] & 0x7F);
        let footer = if h[3] == 4 && h[5] & 0x10 != 0 { 10 } else { 0 };
        start = 10 + size + footer;
    }
    let mut end = data.len();
    while end >= start + 128 && data[end - 128..].starts_with(b"TAG") {
        end -= 128;
    }
    data.get(start..end).map(<[u8]>::to_vec)
}

fn flac_audio(data: &[u8]) -> Option<Vec<u8>> {
    let mut at = 4usize;
    loop {
        let header = data.get(at..at + 4)?;
        let size =
            (usize::from(header[1]) << 16) | (usize::from(header[2]) << 8) | usize::from(header[3]);
        at += 4 + size;
        if header[0] & 0x80 != 0 {
            break;
        }
    }
    data.get(at..).map(<[u8]>::to_vec)
}

fn mp4_audio(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        let size32 = be32(data, at)?;
        let (header, size) = match size32 {
            0 => (8u64, (data.len() - at) as u64),
            1 => (16, (be32(data, at + 8)? << 32) | be32(data, at + 12)?),
            s => (8, s),
        };
        if size < header || size > (data.len() - at) as u64 {
            return None;
        }
        if data.get(at + 4..at + 8) == Some(b"mdat") {
            out.extend_from_slice(&data[at + header as usize..at + size as usize]);
        }
        at += size as usize;
    }
    Some(out)
}

/// For an Ogg stream: every page after the one on which the header packets end (identification
/// and comments for Opus, plus setup for Vorbis), as header type, granule and payload. Sequence
/// numbers and checksums are left out: a rewrite renumbers the pages after the header.
fn ogg_audio(data: &[u8]) -> Option<Vec<u8>> {
    let vorbis = data.get(28..35) == Some(b"\x01vorbis");
    let headers = if vorbis { 3 } else { 2 };
    let mut packets = 0;
    let mut out = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        let page = match data.get(at..at + 27) {
            Some(p) if &p[..4] == b"OggS" => p,
            // Bytes after the last whole page, or a page cut short: kept as they are.
            _ => {
                out.extend_from_slice(b"rest");
                out.extend_from_slice(&data[at..]);
                break;
            }
        };
        let segments = usize::from(page[26]);
        let Some(lacing) = data.get(at + 27..at + 27 + segments) else {
            out.extend_from_slice(b"rest");
            out.extend_from_slice(&data[at..]);
            break;
        };
        let payload: usize = lacing.iter().map(|&v| usize::from(v)).sum();
        let end = at + 27 + segments + payload;
        let Some(body) = data.get(at + 27 + segments..end) else {
            out.extend_from_slice(b"rest");
            out.extend_from_slice(&data[at..]);
            break;
        };
        if packets >= headers {
            out.push(page[5]);
            out.extend_from_slice(&page[6..14]);
            out.extend_from_slice(lacing);
            out.extend_from_slice(body);
        } else {
            packets += lacing.iter().filter(|&&v| v < 255).count();
        }
        at = end;
    }
    Some(out)
}
