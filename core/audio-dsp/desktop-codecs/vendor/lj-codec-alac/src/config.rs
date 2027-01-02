// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.
//
// Derived from Apple Lossless Audio Codec sources (ALACDecoder.cpp, ALACAudioTypes.h),
// Copyright (c) 2011 Apple Inc., Apache License 2.0.

//! The ALAC magic cookie: `ALACSpecificConfig` and the optional channel layout atom after it.

use lj_core::{ChannelLayout, Error, Result};

/// Frame lengths above this are refused (Apple's encoder writes 4096; this keeps a decoder's
/// buffers at a few MB whatever a file claims).
pub const MAX_FRAME_LENGTH: u32 = 8192;

/// Sample rates above this are refused, as in WAVE files: buffers are sized by the rate.
const MAX_RATE: u32 = 4_000_000;

/// `ALACSpecificConfig` (all multi-byte fields big-endian in the cookie).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AlacConfig {
    pub frame_length: u32,
    pub compatible_version: u8,
    /// 16, 20, 24 or 32.
    pub bit_depth: u8,
    /// Rice adaptation parameters: `pb` (history multiplier), `mb` (initial history), `kb`
    /// (Rice parameter limit).
    pub pb: u8,
    pub mb: u8,
    pub kb: u8,
    pub num_channels: u8,
    pub max_run: u16,
    pub max_frame_bytes: u32,
    pub avg_bit_rate: u32,
    pub sample_rate: u32,
    /// `mChannelLayoutTag` of a `chan` atom following the config, if any.
    pub channel_layout_tag: Option<u32>,
}

/// Apple's channel layout tags for 1..=8 channels, one per count (ALACAudioTypes.h).
pub const DEFAULT_LAYOUT_TAGS: [u32; 8] = [
    (100 << 16) | 1, // Mono: C
    (101 << 16) | 2, // Stereo: L R
    (113 << 16) | 3, // MPEG_3_0_B: C L R
    (116 << 16) | 4, // MPEG_4_0_B: C L R Cs
    (120 << 16) | 5, // MPEG_5_0_D: C L R Ls Rs
    (124 << 16) | 6, // MPEG_5_1_D: C L R Ls Rs LFE
    (142 << 16) | 7, // AAC_6_1: C L R Ls Rs Cs LFE
    (127 << 16) | 8, // MPEG_7_1_B: C Lc Rc L R Ls Rs LFE
];

fn bad(msg: &str) -> Error {
    Error::Decode(format!("lj-codec-alac: {msg}"))
}

impl AlacConfig {
    /// Parses a magic cookie as Apple's decoder does: an optional `frma` atom (12 bytes) and an
    /// optional `alac` atom header (12 bytes) may precede the 24-byte config; a `chan` atom may
    /// follow it.
    pub fn parse(cookie: &[u8]) -> Result<Self> {
        let mut c = cookie;
        if c.len() >= 8 && &c[4..8] == b"frma" {
            c = c.get(12..).unwrap_or(&[]);
        }
        if c.len() >= 8 && &c[4..8] == b"alac" {
            c = c.get(12..).unwrap_or(&[]);
        }
        if c.len() < 24 {
            return Err(bad("magic cookie shorter than ALACSpecificConfig"));
        }
        let u32_at = |i: usize| u32::from_be_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]]);
        let mut cfg = AlacConfig {
            frame_length: u32_at(0),
            compatible_version: c[4],
            bit_depth: c[5],
            pb: c[6],
            mb: c[7],
            kb: c[8],
            num_channels: c[9],
            max_run: u16::from_be_bytes([c[10], c[11]]),
            max_frame_bytes: u32_at(12),
            avg_bit_rate: u32_at(16),
            sample_rate: u32_at(20),
            channel_layout_tag: None,
        };
        let rest = &c[24..];
        if rest.len() >= 24 && &rest[4..8] == b"chan" {
            cfg.channel_layout_tag =
                Some(u32::from_be_bytes([rest[12], rest[13], rest[14], rest[15]]));
        }
        if cfg.compatible_version > 0 {
            return Err(Error::Unsupported(format!(
                "lj-codec-alac: ALAC compatible version {} (only 0 exists)",
                cfg.compatible_version
            )));
        }
        if !matches!(cfg.bit_depth, 16 | 20 | 24 | 32) {
            return Err(Error::Unsupported(format!(
                "lj-codec-alac: ALAC bit depth {}",
                cfg.bit_depth
            )));
        }
        if !(1..=2).contains(&cfg.num_channels) {
            return Err(bad(&format!("{} channels", cfg.num_channels)));
        }
        if cfg.frame_length == 0 || cfg.frame_length > MAX_FRAME_LENGTH {
            return Err(Error::Unsupported(format!(
                "lj-codec-alac: frame length {}",
                cfg.frame_length
            )));
        }
        if cfg.sample_rate > MAX_RATE {
            return Err(bad(&format!("sample rate {}", cfg.sample_rate)));
        }
        Ok(cfg)
    }

    /// Output position of each bitstream channel for the conventional (WAV / SMPTE) order:
    /// `order[o]` is the bitstream channel that goes to output channel `o`. Apple's layouts
    /// (bitstream order) and the output:
    ///
    /// | ch | bitstream (Apple)       | output                  |
    /// |----|-------------------------|-------------------------|
    /// | 1  | C                       | C                       |
    /// | 2  | L R                     | L R                     |
    /// | 3  | C L R                   | L R C                   |
    /// | 4  | C L R Cs                | L R C Cs                |
    /// | 5  | C L R Ls Rs             | L R C Ls Rs             |
    /// | 6  | C L R Ls Rs LFE         | L R C LFE Ls Rs         |
    /// | 7  | C L R Ls Rs Cs LFE      | L R C LFE Ls Rs Cs      |
    /// | 8  | C Lc Rc L R Ls Rs LFE   | L R C LFE Ls Rs Lc Rc   |
    ///
    /// The output is the WAVE_FORMAT_EXTENSIBLE speaker order (ffmpeg's "3.0", "4.0", "5.0",
    /// "5.1", "6.1(back)", "7.1(wide)"), with Apple's surrounds taken as back channels, as
    /// ffmpeg's ALAC encoder and decoder take them.
    ///
    /// A cookie whose `chan` atom names a layout other than Apple's one for that channel count
    /// keeps the bitstream order (its meaning is not known here).
    /// Where the channels of [`output_order`](Self::output_order) play, as WAVE speaker bits:
    /// Apple's surrounds are back speakers, `Cs` the back centre and `Lc Rc` front left and
    /// right of centre (so 4 channels are FL FR FC BC, 7 are FL FR FC LFE BL BR BC and 8 are
    /// FL FR FC LFE BL BR FLC FRC). A layout this decoder does not know (a `chan` atom with
    /// another tag) has no known speakers.
    pub fn channel_layout(&self) -> ChannelLayout {
        let n = self.num_channels as usize;
        let known = self
            .channel_layout_tag
            .is_none_or(|tag| DEFAULT_LAYOUT_TAGS.get(n.wrapping_sub(1)) == Some(&tag));
        let mask = match n {
            _ if !known => 0,
            1 => 0x4,
            2 => 0x3,
            3 => 0x7,
            4 => 0x107,
            5 => 0x37,
            6 => 0x3F,
            7 => 0x13F,
            8 => 0xFF,
            _ => 0,
        };
        ChannelLayout {
            channels: n as u16,
            mask,
            matrix_mixdown: None,
        }
    }

    pub fn output_order(&self) -> Vec<usize> {
        let n = self.num_channels as usize;
        if let Some(tag) = self.channel_layout_tag {
            if DEFAULT_LAYOUT_TAGS.get(n.wrapping_sub(1)) != Some(&tag) {
                return (0..n).collect();
            }
        }
        match n {
            3 => vec![1, 2, 0],
            4 => vec![1, 2, 0, 3],
            5 => vec![1, 2, 0, 3, 4],
            6 => vec![1, 2, 0, 5, 3, 4],
            7 => vec![1, 2, 0, 6, 3, 4, 5],
            8 => vec![3, 4, 0, 7, 5, 6, 1, 2],
            _ => (0..n).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie() -> Vec<u8> {
        let mut c = 4096u32.to_be_bytes().to_vec();
        c.extend_from_slice(&[0, 24, 40, 10, 14, 6]);
        c.extend_from_slice(&255u16.to_be_bytes());
        c.extend_from_slice(&1234u32.to_be_bytes());
        c.extend_from_slice(&5678u32.to_be_bytes());
        c.extend_from_slice(&96000u32.to_be_bytes());
        c
    }

    #[test]
    fn parses_plain_and_wrapped_cookies() {
        let plain = AlacConfig::parse(&cookie()).unwrap();
        assert_eq!(plain.frame_length, 4096);
        assert_eq!(plain.bit_depth, 24);
        assert_eq!((plain.pb, plain.mb, plain.kb), (40, 10, 14));
        assert_eq!(plain.num_channels, 6);
        assert_eq!(plain.max_run, 255);
        assert_eq!(plain.max_frame_bytes, 1234);
        assert_eq!(plain.avg_bit_rate, 5678);
        assert_eq!(plain.sample_rate, 96000);
        assert_eq!(plain.output_order(), vec![1, 2, 0, 5, 3, 4]);

        // frma + alac atom headers in front, chan atom behind (as in a QuickTime 'wave').
        let mut w = vec![0, 0, 0, 12];
        w.extend_from_slice(b"frmaalac");
        w.extend_from_slice(&[0, 0, 0, 36]);
        w.extend_from_slice(b"alac");
        w.extend_from_slice(&[0; 4]);
        w.extend_from_slice(&cookie());
        w.extend_from_slice(&[0, 0, 0, 24]);
        w.extend_from_slice(b"chan");
        w.extend_from_slice(&[0; 4]);
        w.extend_from_slice(&((121u32 << 16) | 6).to_be_bytes()); // MPEG_5_1_A: L R C LFE Ls Rs
        w.extend_from_slice(&[0; 8]);
        let wrapped = AlacConfig::parse(&w).unwrap();
        assert_eq!(wrapped.channel_layout_tag, Some((121 << 16) | 6));
        assert_eq!(wrapped.output_order(), vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn refuses_bad_cookies() {
        let with = |i: usize, v: u8| {
            let mut c = cookie();
            c[i] = v;
            AlacConfig::parse(&c)
        };
        assert!(with(4, 1).is_err()); // compatible version
        assert!(with(5, 18).is_err()); // bit depth
        assert!(with(9, 0).is_err()); // channels
        assert!(with(9, 9).is_err());
        assert!(with(1, 0x40).is_err()); // frame length 0x40001000
        assert!(with(20, 0xFF).is_err()); // sample rate near 2^32
        assert!(AlacConfig::parse(&cookie()[..23]).is_err());
        assert!(AlacConfig::parse(&[]).is_err());
    }
}
