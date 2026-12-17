// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The AudioSpecificConfig (ISO/IEC 14496-3, 1.6.2.1), parsed as the phone decoder's
//! `parseAudioSpecificConfig` does for mono and stereo, and beyond it the multichannel
//! configurations and the program config element of GASpecificConfig (4.4.1), plus [`refusal`]: a plain-words reason for a configuration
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
    /// The program config element of a channel configuration 0 stream, when the configuration
    /// carries it (GASpecificConfig).
    pub pce: Option<Pce>,
    /// Channel configuration 0 with nothing after the GASpecificConfig flags: the program config
    /// element comes in the first access unit (as in an ADTS stream, whose header has no room for
    /// one).
    pub pce_in_band: bool,
}

/// Most elements a program config element lists per group (its 4-bit counts).
pub const PCE_MAX_ELEMENTS: usize = 15;

/// One front, side or back element of a program config element.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PceElement {
    pub is_cpe: bool,
    pub tag: u8,
}

/// A program_config_element (ISO/IEC 14496-3, 4.4.1.1 and 4.5.1.2): which channel elements a
/// programme has, and where they play. Front elements are listed from the centre outwards, side
/// elements from front to back, back elements from the outside to the centre.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pce {
    pub tag: u8,
    pub object_type: u8,
    pub sample_rate_index: u8,
    pub front: [PceElement; PCE_MAX_ELEMENTS],
    pub front_count: u8,
    pub side: [PceElement; PCE_MAX_ELEMENTS],
    pub side_count: u8,
    pub back: [PceElement; PCE_MAX_ELEMENTS],
    pub back_count: u8,
    pub lfe: [u8; 3],
    pub lfe_count: u8,
    pub assoc_data_count: u8,
    pub coupling_count: u8,
    pub mono_mixdown: Option<u8>,
    pub stereo_mixdown: Option<u8>,
    /// `matrix_mixdown_idx` and `pseudo_surround_enable`.
    pub matrix_mixdown: Option<(u8, bool)>,
}

impl Pce {
    pub fn front(&self) -> &[PceElement] {
        &self.front[..self.front_count as usize]
    }

    pub fn side(&self) -> &[PceElement] {
        &self.side[..self.side_count as usize]
    }

    pub fn back(&self) -> &[PceElement] {
        &self.back[..self.back_count as usize]
    }

    pub fn lfe(&self) -> &[u8] {
        &self.lfe[..self.lfe_count as usize]
    }

    /// Audio channels of the programme (coupling channels and data elements are none).
    pub fn channels(&self) -> usize {
        let count = |e: &[PceElement]| e.iter().map(|x| 1 + x.is_cpe as usize).sum::<usize>();
        count(self.front()) + count(self.side()) + count(self.back()) + self.lfe().len()
    }
}

/// Reads a program_config_element. Its byte_alignment() counts from the start of `bits` (the
/// AudioSpecificConfig, or the raw_data_block it sits in). `None` when it is cut short.
pub(crate) fn read_pce(bits: &mut BitReader) -> Option<Pce> {
    let mut p = Pce {
        tag: bits.read(4) as u8,
        object_type: bits.read(2) as u8,
        sample_rate_index: bits.read(4) as u8,
        front_count: bits.read(4) as u8,
        side_count: bits.read(4) as u8,
        back_count: bits.read(4) as u8,
        lfe_count: bits.read(2) as u8,
        assoc_data_count: bits.read(3) as u8,
        coupling_count: bits.read(4) as u8,
        ..Pce::default()
    };
    if bits.read(1) != 0 {
        p.mono_mixdown = Some(bits.read(4) as u8);
    }
    if bits.read(1) != 0 {
        p.stereo_mixdown = Some(bits.read(4) as u8);
    }
    if bits.read(1) != 0 {
        let index = bits.read(2) as u8;
        p.matrix_mixdown = Some((index, bits.read(1) != 0));
    }
    let mut elements = |list: &mut [PceElement; PCE_MAX_ELEMENTS], count: u8| {
        for e in list.iter_mut().take(count as usize) {
            e.is_cpe = bits.read(1) != 0;
            e.tag = bits.read(4) as u8;
        }
    };
    elements(&mut p.front, p.front_count);
    elements(&mut p.side, p.side_count);
    elements(&mut p.back, p.back_count);
    for i in 0..p.lfe_count as usize {
        p.lfe[i] = bits.read(4) as u8;
    }
    for _ in 0..p.assoc_data_count {
        bits.read(4);
    }
    for _ in 0..p.coupling_count {
        bits.read(1); // cc_element_is_ind_sw
        bits.read(4);
    }
    bits.align();
    let comment = bits.read(8) as usize;
    bits.skip(comment * 8);
    if bits.overrun() {
        return None;
    }
    Some(p)
}

/// The channel configurations this decoder takes besides 0 (a program config element): those of
/// ISO/IEC 14496-3 Table 1.19 up to 7 (7 as the 2005 edition has it: eight channels with a centre,
/// an inner and an outer front pair, a surround pair and LFE), and 11 and 12 of the later editions
/// (6.1 with a back centre; 7.1 with side and back surround pairs).
pub fn configuration_supported(channel_configuration: i32) -> bool {
    matches!(channel_configuration, 1..=7 | 11 | 12)
}

/// Most audio channels a stream may have here.
pub const MAX_CHANNELS: usize = 8;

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
    if c.channel_configuration == 0 {
        if bits.left() == 0 {
            c.pce_in_band = true;
        } else {
            let pce = read_pce(&mut bits)?;
            if pce.channels() == 0 || pce.channels() > MAX_CHANNELS {
                return None;
            }
            c.pce = Some(pce);
        }
    } else if !configuration_supported(c.channel_configuration) {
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
    if channels == 0 && bits.left() > 0 {
        match read_pce(&mut bits) {
            None => return Some("the program config element is cut short".into()),
            Some(p) if p.channels() == 0 || p.channels() > MAX_CHANNELS => {
                return Some(format!(
                    "a program of {} channels is not supported (1 to {MAX_CHANNELS})",
                    p.channels()
                ))
            }
            Some(_) => {}
        }
    } else if channels != 0 && !configuration_supported(channels) {
        return Some(format!(
            "channel configuration {channels} is not supported (only 0 to 7, 11 and 12)"
        ));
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
