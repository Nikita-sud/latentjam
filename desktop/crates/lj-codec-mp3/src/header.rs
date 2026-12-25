// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The 32-bit frame header shared by all three layers (ISO/IEC 11172-3 2.4.2.3, with the lower
//! sampling frequencies of 13818-3 and the unofficial but universal "MPEG-2.5" extension).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Version {
    Mpeg1,
    Mpeg2,
    Mpeg25,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Layer {
    I,
    II,
    III,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Stereo,
    JointStereo,
    DualChannel,
    Mono,
}

/// Bitrates in kbit/s by index; index 0 is free format and 15 is forbidden.
const BITRATES_V1: [[u16; 15]; 3] = [
    [
        0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
    ],
    [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
    ],
    [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ],
];
const BITRATES_V2: [[u16; 15]; 2] = [
    [
        0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
    ],
    [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
];
const RATES: [[u32; 3]; 3] = [
    [44100, 48000, 32000],
    [22050, 24000, 16000],
    [11025, 12000, 8000],
];

/// The free-format frame length cap; a real free-format frame is under 3 KB (MPEG-1) or 6 KB
/// (8 kHz MPEG-2.5).
pub(crate) const MAX_FREE_FRAME: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameHeader {
    pub version: Version,
    pub layer: Layer,
    /// A 16-bit CRC follows the header.
    pub protected: bool,
    pub bitrate_index: u8,
    /// Bits per second; 0 in free format.
    pub bitrate: u32,
    pub sample_rate_index: u8,
    pub sample_rate: u32,
    pub padding: bool,
    pub mode: Mode,
    pub mode_extension: u8,
    pub emphasis: u8,
    /// The four header bytes, for the CRC.
    pub raw: [u8; 4],
}

impl FrameHeader {
    /// Parses four bytes, or `None` when they cannot be a header (no sync, a reserved or
    /// forbidden value).
    pub fn parse(b: &[u8]) -> Option<FrameHeader> {
        let b: [u8; 4] = b.get(..4)?.try_into().ok()?;
        if b[0] != 0xFF || b[1] & 0xE0 != 0xE0 {
            return None;
        }
        let version = match (b[1] >> 3) & 3 {
            0 => Version::Mpeg25,
            2 => Version::Mpeg2,
            3 => Version::Mpeg1,
            _ => return None,
        };
        let layer = match (b[1] >> 1) & 3 {
            1 => Layer::III,
            2 => Layer::II,
            3 => Layer::I,
            _ => return None,
        };
        let protected = b[1] & 1 == 0;
        let bitrate_index = b[2] >> 4;
        let sample_rate_index = (b[2] >> 2) & 3;
        if bitrate_index == 15 || sample_rate_index == 3 {
            return None;
        }
        let emphasis = b[3] & 3;
        // Reserved; real files never use it, and rejecting it removes false syncs.
        if emphasis == 2 {
            return None;
        }
        // MPEG-2.5 was only ever defined for Layer III.
        if version == Version::Mpeg25 && layer != Layer::III {
            return None;
        }
        let vi = match version {
            Version::Mpeg1 => 0,
            Version::Mpeg2 => 1,
            Version::Mpeg25 => 2,
        };
        let kbps = match (version, layer) {
            (Version::Mpeg1, Layer::I) => BITRATES_V1[0][bitrate_index as usize],
            (Version::Mpeg1, Layer::II) => BITRATES_V1[1][bitrate_index as usize],
            (Version::Mpeg1, Layer::III) => BITRATES_V1[2][bitrate_index as usize],
            (_, Layer::I) => BITRATES_V2[0][bitrate_index as usize],
            (_, _) => BITRATES_V2[1][bitrate_index as usize],
        };
        let mode = match b[3] >> 6 {
            0 => Mode::Stereo,
            1 => Mode::JointStereo,
            2 => Mode::DualChannel,
            _ => Mode::Mono,
        };
        Some(FrameHeader {
            version,
            layer,
            protected,
            bitrate_index,
            bitrate: kbps as u32 * 1000,
            sample_rate_index,
            sample_rate: RATES[vi][sample_rate_index as usize],
            padding: (b[2] >> 1) & 1 == 1,
            mode,
            mode_extension: (b[3] >> 4) & 3,
            emphasis,
            raw: b,
        })
    }

    pub fn channels(&self) -> usize {
        if self.mode == Mode::Mono {
            1
        } else {
            2
        }
    }

    /// MPEG-2 or MPEG-2.5 ("lower sampling frequencies").
    pub fn lsf(&self) -> bool {
        self.version != Version::Mpeg1
    }

    pub fn free_format(&self) -> bool {
        self.bitrate_index == 0
    }

    pub fn samples_per_frame(&self) -> usize {
        match self.layer {
            Layer::I => 384,
            Layer::II => 1152,
            Layer::III if self.lsf() => 576,
            Layer::III => 1152,
        }
    }

    /// Bytes per slot: padding adds one slot.
    pub fn slot_bytes(&self) -> usize {
        if self.layer == Layer::I {
            4
        } else {
            1
        }
    }

    /// Slots per frame for a bitrate, without padding (`spf / 8 * bitrate / rate`).
    pub fn slots_for(&self, bitrate: u32) -> usize {
        let per = match self.layer {
            Layer::I => 12,
            Layer::II => 144,
            Layer::III if self.lsf() => 72,
            Layer::III => 144,
        };
        (per * bitrate as u64 / self.sample_rate as u64) as usize
    }

    /// Whole frame length in bytes including the header, or `None` in free format.
    pub fn frame_len(&self) -> Option<usize> {
        if self.free_format() {
            return None;
        }
        Some((self.slots_for(self.bitrate) + self.padding as usize) * self.slot_bytes())
    }

    /// Free-format frame length given the stream's unpadded length.
    pub fn len_with_base(&self, base: usize) -> usize {
        base + self.padding as usize * self.slot_bytes()
    }

    /// Layer III side information bytes.
    pub fn side_info_len(&self) -> usize {
        match (self.lsf(), self.channels()) {
            (false, 1) => 17,
            (false, _) => 32,
            (true, 1) => 9,
            (true, _) => 17,
        }
    }

    /// Offset of the first byte after the header and its CRC.
    pub fn data_start(&self) -> usize {
        if self.protected {
            6
        } else {
            4
        }
    }

    /// The fields that stay fixed through one stream: two headers that differ here are not of
    /// the same stream (or one is a false sync). The channel count stays fixed too, but where files
    /// were joined; it is compared apart.
    pub fn same_stream(&self, o: &FrameHeader) -> bool {
        self.version == o.version
            && self.layer == o.layer
            && self.sample_rate_index == o.sample_rate_index
            && self.free_format() == o.free_format()
    }

    /// The bitrate a free-format frame of `base` unpadded bytes stands for.
    pub fn free_bitrate(&self, base: usize) -> u32 {
        let slots = (base / self.slot_bytes()) as u64;
        let per = match self.layer {
            Layer::I => 12,
            Layer::II => 144,
            Layer::III if self.lsf() => 72,
            Layer::III => 144,
        };
        (slots * self.sample_rate as u64 / per) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_headers() {
        // MPEG-1 Layer III, 128 kbit/s, 44.1 kHz, joint stereo, no CRC.
        let h = FrameHeader::parse(&[0xFF, 0xFB, 0x90, 0x64]).unwrap();
        assert_eq!(h.version, Version::Mpeg1);
        assert_eq!(h.layer, Layer::III);
        assert!(!h.protected);
        assert_eq!(h.bitrate, 128_000);
        assert_eq!(h.sample_rate, 44100);
        assert_eq!(h.mode, Mode::JointStereo);
        assert_eq!(h.frame_len(), Some(417));
        assert_eq!(h.samples_per_frame(), 1152);
        assert_eq!(h.side_info_len(), 32);
        // The same with padding.
        let h = FrameHeader::parse(&[0xFF, 0xFB, 0x92, 0x64]).unwrap();
        assert_eq!(h.frame_len(), Some(418));
        // MPEG-2 Layer III 64 kbit/s 22.05 kHz mono with CRC.
        let h = FrameHeader::parse(&[0xFF, 0xF2, 0x80, 0xC0]).unwrap();
        assert_eq!(h.version, Version::Mpeg2);
        assert!(h.protected);
        assert_eq!(h.bitrate, 64_000);
        assert_eq!(h.sample_rate, 22050);
        assert_eq!(h.channels(), 1);
        assert_eq!(h.frame_len(), Some(208));
        assert_eq!(h.samples_per_frame(), 576);
        assert_eq!(h.side_info_len(), 9);
        // MPEG-2.5 8 kHz 8 kbit/s.
        let h = FrameHeader::parse(&[0xFF, 0xE3, 0x18, 0xC0]).unwrap();
        assert_eq!(h.version, Version::Mpeg25);
        assert_eq!(h.sample_rate, 8000);
        assert_eq!(h.bitrate, 8000);
        assert_eq!(h.frame_len(), Some(72));
        // Layer I 384 kbit/s 48 kHz: 12*384000/48000 = 96 slots of 4 bytes.
        let h = FrameHeader::parse(&[0xFF, 0xFF, 0xC4, 0x00]).unwrap();
        assert_eq!(h.layer, Layer::I);
        assert_eq!(h.frame_len(), Some(384));
        // Layer II 192 kbit/s 48 kHz.
        let h = FrameHeader::parse(&[0xFF, 0xFD, 0xA4, 0x00]).unwrap();
        assert_eq!(h.layer, Layer::II);
        assert_eq!(h.frame_len(), Some(576));
        // Free format.
        let h = FrameHeader::parse(&[0xFF, 0xFB, 0x00, 0x00]).unwrap();
        assert!(h.free_format());
        assert_eq!(h.frame_len(), None);
        assert_eq!(h.free_bitrate(417), 127_706);
    }

    #[test]
    fn rejects_reserved_values() {
        assert!(FrameHeader::parse(&[0xFF, 0xFB, 0xF0, 0x00]).is_none()); // bitrate 15
        assert!(FrameHeader::parse(&[0xFF, 0xFB, 0x9C, 0x00]).is_none()); // rate 3
        assert!(FrameHeader::parse(&[0xFF, 0xF9, 0x90, 0x00]).is_none()); // layer 0
        assert!(FrameHeader::parse(&[0xFF, 0xEB, 0x90, 0x00]).is_none()); // version 01
        assert!(FrameHeader::parse(&[0xFF, 0xFB, 0x90, 0x02]).is_none()); // emphasis 2
        assert!(FrameHeader::parse(&[0xFF, 0xE5, 0x90, 0x00]).is_none()); // 2.5 Layer II
        assert!(FrameHeader::parse(&[0xFE, 0xFB, 0x90, 0x00]).is_none()); // no sync
        assert!(FrameHeader::parse(&[0xFF, 0xFB]).is_none()); // short
    }
}
