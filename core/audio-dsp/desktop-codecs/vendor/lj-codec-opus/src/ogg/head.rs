// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
// Android subset modified by LatentJam. See desktop-codecs/README.md.

//! The Ogg Opus headers (RFC 7845 section 5): the identification header `OpusHead` and the
//! comment header `OpusTags` (recognised and skipped).

use lj_core::{Error, Result};

/// The parsed `OpusHead`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpusHead {
    pub version: u8,
    /// Output channels.
    pub channels: usize,
    /// Samples (at 48 kHz) to drop from the start of the decoded stream.
    pub pre_skip: u32,
    /// The encoder's input rate: information only; output is always 48 kHz.
    pub input_rate: u32,
    /// Output gain in Q7.8 dB, applied by the decoder.
    pub output_gain: i16,
    /// Channel mapping family (0, 1 or 255 are decoded).
    pub family: u8,
    pub streams: usize,
    pub coupled: usize,
    /// Output channel -> decoded channel (`255` = silent).
    pub mapping: Vec<u8>,
}

/// True when `p` starts with the `OpusHead` magic.
pub fn is_head_packet(p: &[u8]) -> bool {
    p.len() >= 8 && &p[..8] == b"OpusHead"
}

/// True when `p` starts with the `OpusTags` magic.
pub fn is_tags_packet(p: &[u8]) -> bool {
    p.len() >= 8 && &p[..8] == b"OpusTags"
}

fn bad(why: &str) -> Error {
    Error::Decode(format!("Ogg Opus: {why}"))
}

/// Parses an `OpusHead` packet.
pub fn parse_head(p: &[u8]) -> Result<OpusHead> {
    if !is_head_packet(p) {
        return Err(bad("not an OpusHead packet"));
    }
    if p.len() < 19 {
        return Err(bad("OpusHead too short"));
    }
    let version = p[8];
    // Major version 0 is this specification; a later major version is incompatible.
    if version & 0xF0 != 0 {
        return Err(Error::Unsupported(format!(
            "Ogg Opus: header version {version} not supported"
        )));
    }
    let channels = p[9] as usize;
    if channels == 0 {
        return Err(bad("zero channels"));
    }
    let pre_skip = u16::from_le_bytes([p[10], p[11]]) as u32;
    let input_rate = u32::from_le_bytes([p[12], p[13], p[14], p[15]]);
    let output_gain = i16::from_le_bytes([p[16], p[17]]);
    let family = p[18];
    if family != 0 {
        return Err(bad("mobile: mapped Opus channels"));
    }
    let (streams, coupled, mapping) = if family == 0 {
        if channels > 2 {
            return Err(bad("mapping family 0 with more than two channels"));
        }
        (1, channels - 1, (0..channels as u8).collect())
    } else {
        if p.len() < 21 + channels {
            return Err(bad("channel mapping table too short"));
        }
        let streams = p[19] as usize;
        let coupled = p[20] as usize;
        if streams == 0 || coupled > streams || streams + coupled > 255 {
            return Err(bad("bad stream counts"));
        }
        let mapping: Vec<u8> = p[21..21 + channels].to_vec();
        if mapping
            .iter()
            .any(|&m| m != 255 && m as usize >= streams + coupled)
        {
            return Err(bad("channel mapping refers to a missing stream"));
        }
        match family {
            1 if channels > 8 => return Err(bad("mapping family 1 with more than 8 channels")),
            1 | 255 => {}
            // Family 2 (ambisonics) uses the same table; decoding it as discrete channels is
            // what RFC 8486 allows a player without a renderer to do. Family 3 needs a demixing
            // matrix, and unknown families are not decodable.
            2 => {}
            f => {
                return Err(Error::Unsupported(format!(
                    "Ogg Opus: channel mapping family {f} not supported"
                )))
            }
        }
        (streams, coupled, mapping)
    };
    Ok(OpusHead {
        version,
        channels,
        pre_skip,
        input_rate,
        output_gain,
        family,
        streams,
        coupled,
        mapping,
    })
}

/// Interleaved output order: for mapping families 0 and 1 the stream uses the Vorbis channel
/// order (RFC 7845 section 5.1.1.2), which becomes the conventional WAVE/SMPTE order here, as
/// `lj-codec-vorbis` does. Entry `o` is the decoded channel written at output position `o`.
/// Other families keep their order.
pub fn output_channel_order(family: u8, channels: usize) -> Vec<usize> {
    if family > 1 {
        return (0..channels).collect();
    }
    match channels {
        // L C R -> L R C
        3 => vec![0, 2, 1],
        // FL C FR RL RR -> FL FR C RL RR
        5 => vec![0, 2, 1, 3, 4],
        // FL C FR RL RR LFE -> FL FR C LFE RL RR
        6 => vec![0, 2, 1, 5, 3, 4],
        // FL C FR SL SR RC LFE -> FL FR C LFE RC SL SR
        7 => vec![0, 2, 1, 6, 5, 3, 4],
        // FL C FR SL SR RL RR LFE -> FL FR C LFE RL RR SL SR
        8 => vec![0, 2, 1, 7, 5, 6, 3, 4],
        n => (0..n).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(ch: u8, family: u8, extra: &[u8]) -> Vec<u8> {
        let mut v = b"OpusHead".to_vec();
        v.extend_from_slice(&[1, ch, 0x38, 0x01, 0x80, 0xBB, 0, 0, 0x00, 0x01, family]);
        v.extend_from_slice(extra);
        v
    }

    #[test]
    fn family0_stereo() {
        let h = parse_head(&head(2, 0, &[])).unwrap();
        assert_eq!(h.channels, 2);
        assert_eq!(h.pre_skip, 312);
        assert_eq!(h.input_rate, 48000);
        assert_eq!(h.output_gain, 256);
        assert_eq!((h.streams, h.coupled), (1, 1));
    }

    #[test]
    fn family1_51() {
        let h = parse_head(&head(6, 1, &[4, 2, 0, 4, 1, 2, 3, 5])).unwrap();
        assert_eq!((h.streams, h.coupled), (4, 2));
        assert_eq!(h.mapping, vec![0, 4, 1, 2, 3, 5]);
    }

    #[test]
    fn rejects_bad() {
        assert!(parse_head(&head(3, 0, &[])).is_err());
        assert!(parse_head(&head(2, 1, &[1, 1, 0, 2])).is_err());
        assert!(parse_head(&head(9, 1, &[9, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8])).is_err());
        let mut v = head(2, 0, &[]);
        v[8] = 16;
        assert!(parse_head(&v).is_err());
        assert!(parse_head(b"OpusHead").is_err());
    }
}
