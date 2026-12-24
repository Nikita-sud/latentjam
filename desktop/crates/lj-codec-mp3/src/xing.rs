// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The tag frames encoders put first: Xing/Info (frame count, byte count, seek TOC) with the
//! LAME extension (encoder delay and padding, which make gapless playback possible), and
//! Fraunhofer's VBRI. Such a frame is a valid MPEG frame of silence and is never played.

use crate::crc::lame_crc;
use crate::header::{FrameHeader, Layer};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagKind {
    /// "Xing": written for VBR streams.
    Xing,
    /// "Info": the same layout, written for CBR streams.
    Info,
    Vbri,
}

/// What a tag frame says about the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagInfo {
    pub kind: TagKind,
    /// Audio frames in the stream (the tag frame itself not counted). `None` too when the tag
    /// says 0: its writer never filled the count in.
    pub frames: Option<u32>,
    pub bytes: Option<u32>,
    /// The Xing seek table: 100 entries, byte position / file size * 256 at each percent.
    pub toc: Option<[u8; 100]>,
    /// Encoder delay and padding in samples from the LAME extension.
    pub gapless: Option<(u32, u32)>,
    /// The encoder string of the LAME extension ("LAME3.100", "Lavc61.3."...).
    pub encoder: Option<String>,
    /// The LAME tag's own CRC matched (`None` without a LAME tag).
    pub lame_crc_ok: Option<bool>,
}

/// Reads a tag frame, or `None` when `frame` is an ordinary audio frame.
pub fn parse(h: &FrameHeader, frame: &[u8]) -> Option<TagInfo> {
    if h.layer != Layer::III {
        return None;
    }
    // Xing sits right after the side information (after the CRC when there is one; some
    // writers leave the CRC bit set but put the tag where it would be without it).
    let at = h.data_start() + h.side_info_len();
    for off in [at, at - (h.data_start() - 4)] {
        if let Some(t) = parse_xing(frame, off) {
            return Some(t);
        }
    }
    parse_vbri(frame)
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    let s = b.get(at..at + 2)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

fn parse_xing(frame: &[u8], off: usize) -> Option<TagInfo> {
    let id = frame.get(off..off + 4)?;
    let kind = match id {
        b"Xing" => TagKind::Xing,
        b"Info" => TagKind::Info,
        _ => return None,
    };
    let flags = be32(frame, off + 4)?;
    let mut p = off + 8;
    let mut t = TagInfo {
        kind,
        frames: None,
        bytes: None,
        toc: None,
        gapless: None,
        encoder: None,
        lame_crc_ok: None,
    };
    if flags & 1 != 0 {
        t.frames = be32(frame, p).filter(|&n| n > 0);
        p += 4;
    }
    if flags & 2 != 0 {
        t.bytes = be32(frame, p);
        p += 4;
    }
    if flags & 4 != 0 {
        if let Some(s) = frame.get(p..p + 100) {
            let mut toc = [0u8; 100];
            toc.copy_from_slice(s);
            t.toc = Some(toc);
        }
        p += 100;
    }
    if flags & 8 != 0 {
        p += 4;
    }
    // The LAME extension: 9 bytes of encoder string, then fixed fields; delay and padding are
    // two 12-bit numbers at offset 21, the tag CRC at offset 34 covers the frame's first 190
    // bytes.
    if let Some(l) = frame.get(p..p + 36) {
        let enc = &l[..9];
        if enc[0].is_ascii_alphabetic() {
            let text: String = enc
                .iter()
                .take_while(|&&c| c.is_ascii_graphic() || c == b' ')
                .map(|&c| c as char)
                .collect();
            let crc_ok = frame.get(..190).map(lame_crc) == be16(l, 34);
            let known = enc.starts_with(b"LAME") || enc.starts_with(b"Lav");
            if known || crc_ok {
                let delay = ((l[21] as u32) << 4) | (l[22] as u32 >> 4);
                let padding = (((l[22] & 0x0F) as u32) << 8) | l[23] as u32;
                t.gapless = Some((delay, padding));
            }
            t.encoder = Some(text);
            t.lame_crc_ok = Some(crc_ok);
        }
    }
    Some(t)
}

fn parse_vbri(frame: &[u8]) -> Option<TagInfo> {
    // Always 32 bytes after the four header bytes, whatever the mode.
    let off = 36;
    if frame.get(off..off + 4)? != b"VBRI" {
        return None;
    }
    let bytes = be32(frame, off + 10)?;
    let frames = be32(frame, off + 14)?;
    Some(TagInfo {
        kind: TagKind::Vbri,
        frames: Some(frames).filter(|&n| n > 0),
        bytes: Some(bytes),
        toc: None,
        gapless: None,
        encoder: None,
        lame_crc_ok: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_info_frame_with_lame_extension() {
        let h = FrameHeader::parse(&[0xFF, 0xFB, 0x90, 0x64]).unwrap();
        let mut f = vec![0u8; 417];
        f[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        let at = 4 + 32;
        f[at..at + 4].copy_from_slice(b"Info");
        f[at + 4..at + 8].copy_from_slice(&0x0Fu32.to_be_bytes());
        f[at + 8..at + 12].copy_from_slice(&1234u32.to_be_bytes());
        f[at + 12..at + 16].copy_from_slice(&999_999u32.to_be_bytes());
        for i in 0..100 {
            f[at + 16 + i] = (i * 2) as u8;
        }
        let l = at + 16 + 100 + 4;
        f[l..l + 9].copy_from_slice(b"LAME3.100");
        // delay 576 = 0x240, padding 1234 = 0x4D2 -> 24 0 4D 2 -> bytes 0x24 0x04 0xD2
        f[l + 21] = 0x24;
        f[l + 22] = 0x04;
        f[l + 23] = 0xD2;
        let crc = lame_crc(&f[..190]);
        f[l + 34..l + 36].copy_from_slice(&crc.to_be_bytes());
        let t = parse(&h, &f).unwrap();
        assert_eq!(t.kind, TagKind::Info);
        assert_eq!(t.frames, Some(1234));
        assert_eq!(t.bytes, Some(999_999));
        assert_eq!(t.toc.unwrap()[50], 100);
        assert_eq!(t.gapless, Some((576, 1234)));
        assert_eq!(t.encoder.as_deref(), Some("LAME3.100"));
        assert_eq!(t.lame_crc_ok, Some(true));
        // An ordinary frame.
        let g = vec![0u8; 417];
        assert!(parse(&h, &g).is_none());
    }

    #[test]
    fn reads_a_vbri_frame() {
        let h = FrameHeader::parse(&[0xFF, 0xFB, 0x90, 0x64]).unwrap();
        let mut f = vec![0u8; 417];
        f[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
        f[36..40].copy_from_slice(b"VBRI");
        f[40..42].copy_from_slice(&1u16.to_be_bytes()); // version
        f[46..50].copy_from_slice(&123_456u32.to_be_bytes());
        f[50..54].copy_from_slice(&789u32.to_be_bytes());
        let t = parse(&h, &f).unwrap();
        assert_eq!(t.kind, TagKind::Vbri);
        assert_eq!(t.frames, Some(789));
        assert_eq!(t.bytes, Some(123_456));
        assert_eq!(t.gapless, None);
    }
}
