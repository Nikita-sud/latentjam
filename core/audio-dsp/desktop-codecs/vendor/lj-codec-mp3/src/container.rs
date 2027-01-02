// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What surrounds the MPEG frames in real files: ID3v2 tags in front (several, with or without
//! a footer), ID3v1, APEv2, Lyrics3 and appended ID3v2 tags at the end, and RIFF/WAVE files
//! whose `data` chunk holds an MPEG stream (format tags 0x50 and 0x55).

use std::io::{self, Read, Seek};

use crate::source::Source;

/// The byte range that holds the MPEG stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Region {
    pub start: u64,
    pub end: u64,
}

/// Length of the ID3v2 tag (header, body and footer) at the start of `b`, if one is there.
pub(crate) fn id3v2_len(b: &[u8]) -> Option<u64> {
    let h = b.get(..10)?;
    if &h[..3] != b"ID3" || h[3] == 0xFF || h[4] == 0xFF || h[6..10].iter().any(|&x| x >= 0x80) {
        return None;
    }
    let size = h[6..10].iter().fold(0u64, |a, &x| (a << 7) | x as u64);
    let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
    Some(10 + size + footer)
}

/// Length of the ID3v1 or APEv2 tag at the start of `b` (32 bytes are enough to tell). Such a tag
/// ends a file, so in the middle of a stream it marks where two files were joined.
pub(crate) fn end_tag_len(b: &[u8]) -> Option<u64> {
    if b.starts_with(b"TAG") {
        return Some(128);
    }
    let h = b.get(..32)?;
    if &h[..8] != b"APETAGEX" {
        return None;
    }
    let size = u32::from_le_bytes([h[12], h[13], h[14], h[15]]) as u64;
    let flags = u32::from_le_bytes([h[20], h[21], h[22], h[23]]);
    // The size leaves the header out; without the header's flag this is a footer standing alone.
    Some(if flags & 0x2000_0000 != 0 {
        32 + size
    } else {
        32
    })
}

/// What kind of file the start of `head` is.
pub(crate) enum Wrapper {
    /// Plain MPEG data (possibly after ID3v2 tags or junk).
    None,
    /// RIFF/WAVE with an MPEG format tag: the stream is the `data` chunk.
    Riff(Region),
    /// RIFF/WAVE holding something else.
    OtherRiff,
}

/// Looks for a RIFF/WAVE wrapper around an MPEG stream.
pub(crate) fn riff<R: Read + Seek>(src: &mut Source<R>) -> io::Result<Wrapper> {
    let head = src.window(0, 12)?;
    if head.len() < 12 || &head[..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Ok(Wrapper::None);
    }
    let len = src.len();
    let mut pos = 12u64;
    let mut format = None;
    // A WAVE file has a handful of chunks; the bound stops a crafted one from looping long.
    for _ in 0..4096 {
        let c = src.window(pos, 8)?;
        if c.len() < 8 {
            break;
        }
        let id: [u8; 4] = [c[0], c[1], c[2], c[3]];
        let size = u32::from_le_bytes([c[4], c[5], c[6], c[7]]) as u64;
        let body = pos + 8;
        if &id == b"fmt " {
            let f = src.window(body, 2)?;
            if f.len() == 2 {
                format = Some(u16::from_le_bytes([f[0], f[1]]));
            }
        } else if &id == b"data" {
            return Ok(match format {
                Some(0x50 | 0x55) => Wrapper::Riff(Region {
                    start: body,
                    end: (body + size).min(len),
                }),
                _ => Wrapper::OtherRiff,
            });
        }
        pos = body + size + (size & 1);
    }
    Ok(Wrapper::OtherRiff)
}

/// Skips ID3v2 tags at `pos` and returns where the data after them starts.
pub(crate) fn skip_id3v2<R: Read + Seek>(
    src: &mut Source<R>,
    mut pos: u64,
    end: u64,
) -> io::Result<u64> {
    for _ in 0..64 {
        let b = src.window(pos, 10)?;
        match id3v2_len(b) {
            Some(n) if pos + n <= end => pos += n,
            Some(_) => return Ok(end),
            None => break,
        }
    }
    Ok(pos)
}

/// Moves `end` back past any tags stored at the end of the file.
pub(crate) fn strip_trailing_tags<R: Read + Seek>(
    src: &mut Source<R>,
    start: u64,
    mut end: u64,
) -> io::Result<u64> {
    // Each pass removes one tag; tags stack in any order (APE before ID3v1, Lyrics3 between).
    for _ in 0..16 {
        let before = end;
        if end >= start + 128 {
            let b = src.window(end - 128, 3)?;
            if b == b"TAG" {
                end -= 128;
                // "Enhanced" ID3v1 adds 227 bytes in front.
                if end >= start + 227 && src.window(end - 227, 4)? == b"TAG+" {
                    end -= 227;
                }
                continue;
            }
        }
        if end >= start + 32 {
            let b = src.window(end - 32, 32)?.to_vec();
            if b.len() == 32 && &b[..8] == b"APETAGEX" {
                let size = u32::from_le_bytes([b[12], b[13], b[14], b[15]]) as u64;
                let flags = u32::from_le_bytes([b[20], b[21], b[22], b[23]]);
                let total = size + if flags & 0x8000_0000 != 0 { 32 } else { 0 };
                if total >= 32 && end - start >= total {
                    end -= total;
                    continue;
                }
            }
        }
        if end >= start + 15 {
            let b = src.window(end - 15, 15)?.to_vec();
            if b.len() == 15 && &b[6..] == b"LYRICS200" {
                let digits = std::str::from_utf8(&b[..6]).ok();
                if let Some(size) = digits.and_then(|d| d.parse::<u64>().ok()) {
                    if end - start >= size + 15 {
                        end -= size + 15;
                        continue;
                    }
                }
            }
            if &b[6..] == b"LYRICSEND" {
                // Lyrics3 v1: up to 5100 bytes of lyrics between LYRICSBEGIN and LYRICSEND.
                let from = end.saturating_sub(5100 + 20).max(start);
                let w = src.window(from, (end - from) as usize)?.to_vec();
                if let Some(p) = find(&w, b"LYRICSBEGIN") {
                    end = from + p as u64;
                    continue;
                }
            }
        }
        if end >= start + 10 {
            let b = src.window(end - 10, 10)?.to_vec();
            if b.len() == 10 && &b[..3] == b"3DI" && b[6..10].iter().all(|&x| x < 0x80) {
                let size = b[6..10].iter().fold(0u64, |a, &x| (a << 7) | x as u64);
                if end - start >= size + 20 {
                    end -= size + 20;
                    continue;
                }
            }
        }
        if end == before {
            break;
        }
    }
    Ok(end)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn id3v2_sizes() {
        assert_eq!(
            id3v2_len(b"ID3\x04\x00\x00\x00\x00\x02\x01xx"),
            Some(10 + 257)
        );
        assert_eq!(id3v2_len(b"ID3\x04\x00\x10\x00\x00\x00\x05"), Some(25));
        assert_eq!(id3v2_len(b"ID3\x04\x00\x00\x00\x00\x80\x00"), None);
        assert_eq!(id3v2_len(b"ID3\x04"), None);
        assert_eq!(id3v2_len(b"\xFF\xFB\x90\x64\0\0\0\0\0\0"), None);
    }

    #[test]
    fn end_tag_sizes() {
        let mut ape = b"APETAGEX".to_vec();
        ape.extend_from_slice(&2000u32.to_le_bytes());
        ape.extend_from_slice(&72u32.to_le_bytes());
        ape.extend_from_slice(&2u32.to_le_bytes());
        ape.extend_from_slice(&0xA000_0000u32.to_le_bytes());
        ape.extend_from_slice(&[0; 8]);
        assert_eq!(end_tag_len(&ape), Some(104));
        ape[23] = 0x80;
        assert_eq!(end_tag_len(&ape), Some(32));
        assert_eq!(end_tag_len(&ape[..31]), None);
        assert_eq!(end_tag_len(b"TAGtitle"), Some(128));
        assert_eq!(end_tag_len(b"\xFF\xFB\x90\x64"), None);
    }

    #[test]
    fn strips_stacked_trailing_tags() {
        let mut f = vec![0x55u8; 1000];
        // APEv2 with header (32) + 40 bytes of items + footer (32): size field = 72.
        let mut ape = b"APETAGEX".to_vec();
        ape.extend_from_slice(&2000u32.to_le_bytes());
        ape.extend_from_slice(&72u32.to_le_bytes());
        ape.extend_from_slice(&0u32.to_le_bytes());
        ape.extend_from_slice(&0xA000_0000u32.to_le_bytes());
        ape.extend_from_slice(&[0; 8]);
        f.extend_from_slice(&ape);
        f.extend_from_slice(&[1; 40]);
        let mut footer = ape.clone();
        footer[20..24].copy_from_slice(&0x8000_0000u32.to_le_bytes());
        f.extend_from_slice(&footer);
        // Lyrics3 v2: "LYRICSBEGIN" + body, 6-digit size, LYRICS200.
        let body = b"LYRICSBEGININDxx";
        f.extend_from_slice(body);
        f.extend_from_slice(format!("{:06}", body.len()).as_bytes());
        f.extend_from_slice(b"LYRICS200");
        // ID3v1.
        let mut v1 = b"TAG".to_vec();
        v1.resize(128, b' ');
        f.extend_from_slice(&v1);
        let len = f.len() as u64;
        let mut src = Source::new(Cursor::new(f)).unwrap();
        assert_eq!(strip_trailing_tags(&mut src, 0, len).unwrap(), 1000);
    }

    #[test]
    fn finds_mpeg_in_riff() {
        let mut f = b"RIFF\0\0\0\0WAVE".to_vec();
        f.extend_from_slice(b"fmt ");
        f.extend_from_slice(&30u32.to_le_bytes());
        f.extend_from_slice(&0x55u16.to_le_bytes());
        f.extend_from_slice(&[0; 28]);
        f.extend_from_slice(b"fact");
        f.extend_from_slice(&4u32.to_le_bytes());
        f.extend_from_slice(&[0; 4]);
        f.extend_from_slice(b"data");
        f.extend_from_slice(&100u32.to_le_bytes());
        let start = f.len() as u64;
        f.extend_from_slice(&[0xFF; 100]);
        let mut src = Source::new(Cursor::new(f)).unwrap();
        match riff(&mut src).unwrap() {
            Wrapper::Riff(r) => assert_eq!(
                r,
                Region {
                    start,
                    end: start + 100
                }
            ),
            _ => panic!("not found"),
        }
        let mut src = Source::new(Cursor::new(
            b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0".to_vec(),
        ))
        .unwrap();
        assert!(matches!(riff(&mut src).unwrap(), Wrapper::OtherRiff));
    }
}
