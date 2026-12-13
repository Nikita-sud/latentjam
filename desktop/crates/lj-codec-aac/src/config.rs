// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The AudioSpecificConfig (ISO/IEC 14496-3, 1.6.2.1), parsed exactly as the phone decoder's
//! `parseAudioSpecificConfig` does, plus [`refusal`]: a plain-words reason for a configuration
//! the decoder does not take (it decides nothing, it only names what [`parse`] turned down).

use crate::bits::BitReader;

pub const SAMPLE_RATES: [i32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];

/// What an AudioSpecificConfig says about its stream (`ljaac::StreamConfig`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamConfig {
    /// 2 = AAC-LC after resolving the SBR / PS wrappers.
    pub object_type: i32,
    /// Of the AAC-LC core.
    pub sample_rate_index: i32,
    /// Of the AAC-LC core.
    pub sample_rate: i32,
    pub channel_configuration: i32,
    /// SBR explicitly present (object type 5 or 29, or the backward-compatible extension).
    pub sbr_signalled: bool,
    /// SBR explicitly absent (backward-compatible extension with sbrPresentFlag 0).
    pub sbr_absent: bool,
    pub ps_signalled: bool,
    pub extension_sample_rate: i32,
}

fn object_type(bits: &mut BitReader) -> i32 {
    let mut t = bits.read_i(5);
    if t == 31 {
        t = 32 + bits.read_i(6);
    }
    t
}

/// The rate and its index; the index is -1 for an explicit rate that is none of the table's,
/// and 13 or 14 (reserved) with rate 0.
fn sample_rate(bits: &mut BitReader) -> (i32, i32) {
    let index = bits.read_i(4);
    if index == 15 {
        let rate = bits.read_i(24);
        let mut found = -1;
        for (i, &r) in SAMPLE_RATES.iter().enumerate() {
            if r == rate {
                found = i as i32;
            }
        }
        return (rate, found);
    }
    let rate = if index < 13 {
        SAMPLE_RATES[index as usize]
    } else {
        0
    };
    (rate, index)
}

/// Parses an AudioSpecificConfig. `None` when it is damaged or names a stream this decoder does
/// not take.
pub fn parse(data: &[u8]) -> Option<StreamConfig> {
    let mut bits = BitReader::new(data);
    let mut c = StreamConfig {
        object_type: object_type(&mut bits),
        ..StreamConfig::default()
    };
    let (rate, index) = sample_rate(&mut bits);
    c.sample_rate = rate;
    c.sample_rate_index = index;
    c.channel_configuration = bits.read_i(4);
    if c.object_type == 5 || c.object_type == 29 {
        c.sbr_signalled = true;
        c.ps_signalled = c.object_type == 29;
        c.extension_sample_rate = sample_rate(&mut bits).0;
        c.object_type = object_type(&mut bits);
    }
    if c.object_type != 2
        || c.sample_rate <= 0
        || c.sample_rate_index < 0
        || c.sample_rate_index > 12
    {
        return None;
    }
    if bits.read(1) != 0 {
        return None; // 960-sample frames
    }
    if bits.read(1) != 0 {
        bits.read(14); // depends on a core coder
    }
    bits.read(1); // extension flag: nothing follows for AAC-LC
    if bits.overrun() {
        return None;
    }
    if c.channel_configuration != 1 && c.channel_configuration != 2 {
        return None;
    }
    if !c.sbr_signalled
        && bits.left() >= 16
        && bits.read(11) == 0x2b7
        && object_type(&mut bits) == 5
    {
        if bits.read(1) != 0 {
            c.sbr_signalled = true;
            c.extension_sample_rate = sample_rate(&mut bits).0;
            if bits.left() >= 12 && bits.read(11) == 0x548 {
                c.ps_signalled = bits.read(1) != 0;
            }
        } else {
            c.sbr_absent = true;
        }
    }
    Some(c)
}

/// Why the decoder turns this configuration down, in plain words, or `None` when [`parse`] and
/// the decoder's own checks would take it. Only for error messages.
pub fn refusal(data: &[u8]) -> Option<String> {
    if data.len() < 2 {
        return Some(format!(
            "an AudioSpecificConfig of {} bytes is too short",
            data.len()
        ));
    }
    let mut bits = BitReader::new(data);
    let first = object_type(&mut bits);
    let (rate, index) = sample_rate(&mut bits);
    let channels = bits.read_i(4);
    let mut ot = first;
    let mut ext = 0;
    if first == 5 || first == 29 {
        ext = sample_rate(&mut bits).0;
        ot = object_type(&mut bits);
    }
    if ot != 2 {
        let name = match ot {
            0 => "null",
            1 => "AAC Main",
            3 => "AAC SSR",
            4 => "AAC LTP",
            6 => "AAC Scalable",
            17 => "ER AAC LC",
            19 => "ER AAC LTP",
            20 => "ER AAC Scalable",
            22 => "ER BSAC",
            23 => "ER AAC LD",
            39 => "ER AAC ELD",
            42 => "USAC (xHE-AAC)",
            _ => "a non-AAC-LC",
        };
        return Some(format!(
            "audio object type {ot} ({name}) is not supported: only AAC-LC, HE-AAC and HE-AAC v2"
        ));
    }
    if rate <= 0 || !(0..=12).contains(&index) {
        return Some(format!(
            "sample rate {rate} (index {index}) is not one of the standard's"
        ));
    }
    if bits.read(1) != 0 {
        return Some("960-sample frames are not supported".into());
    }
    if bits.read(1) != 0 {
        bits.read(14);
    }
    bits.read(1);
    if bits.overrun() {
        return Some("the AudioSpecificConfig is cut short".into());
    }
    if channels != 1 && channels != 2 {
        return Some(if channels == 0 {
            "channel configuration 0 (a program config element) is not supported".into()
        } else {
            format!("channel configuration {channels} (more than two channels) is not supported")
        });
    }
    let c = parse(data)?;
    if c.sbr_signalled {
        if !(8000..=48000).contains(&c.sample_rate) {
            return Some(format!(
                "SBR on a core of {} Hz is not supported",
                c.sample_rate
            ));
        }
        if c.extension_sample_rate != 2 * c.sample_rate {
            return Some(format!(
                "SBR that keeps the core's sample rate ({} Hz core, {} Hz output) is not supported",
                c.sample_rate,
                if ext != 0 {
                    ext
                } else {
                    c.extension_sample_rate
                }
            ));
        }
    }
    None
}
