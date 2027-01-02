// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where each channel of decoded audio plays.
//!
//! Every desktop decoder gives its channels in one order, the canonical order of the whole
//! pipeline: the order of the speaker bits of WAVE_FORMAT_EXTENSIBLE's `dwChannelMask` (front
//! left, front right, front centre, LFE, back left, back right, ...). A decoder whose format stores
//! its channels in another order (Vorbis, Opus, ALAC, AAC) reorders them itself, so that the rest of
//! the player (the downmix above all) needs to know one order only. It is also the order of FLAC's
//! channel assignments 0-7 (RFC 9639) and of a WAVE file with a channel mask.
//!
//! A [`ChannelLayout`] names the speaker of each channel as such a mask: the first
//! `mask.count_ones()` channels play from the mask's speakers in ascending bit order, any channels
//! after them have no known speaker.

/// Speaker bits of WAVE_FORMAT_EXTENSIBLE's `dwChannelMask` (the `SPEAKER_*` values), in the
/// canonical order.
pub mod speaker {
    pub const FRONT_LEFT: u32 = 0x1;
    pub const FRONT_RIGHT: u32 = 0x2;
    pub const FRONT_CENTER: u32 = 0x4;
    pub const LOW_FREQUENCY: u32 = 0x8;
    pub const BACK_LEFT: u32 = 0x10;
    pub const BACK_RIGHT: u32 = 0x20;
    pub const FRONT_LEFT_OF_CENTER: u32 = 0x40;
    pub const FRONT_RIGHT_OF_CENTER: u32 = 0x80;
    pub const BACK_CENTER: u32 = 0x100;
    pub const SIDE_LEFT: u32 = 0x200;
    pub const SIDE_RIGHT: u32 = 0x400;
    pub const TOP_CENTER: u32 = 0x800;
    pub const TOP_FRONT_LEFT: u32 = 0x1000;
    pub const TOP_FRONT_CENTER: u32 = 0x2000;
    pub const TOP_FRONT_RIGHT: u32 = 0x4000;
    pub const TOP_BACK_LEFT: u32 = 0x8000;
    pub const TOP_BACK_CENTER: u32 = 0x10000;
    pub const TOP_BACK_RIGHT: u32 = 0x20000;
    /// Every bit WAVE defines.
    pub const ALL: u32 = 0x3FFFF;
}

use speaker::*;

/// The downmix an AAC program config element asks for (ISO/IEC 14496-3, `matrix_mixdown_idx` and
/// `pseudo_surround_enable`): only meaningful for a 3/2 programme (front centre, left, right and two
/// surrounds, LFE or not).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatrixMixdown {
    /// 0..=3: the surround gain A of the standard's table (1/sqrt 2, 1/2, 1/(2 sqrt 2), 0).
    pub index: u8,
    /// The surrounds go into the stereo pair in opposite phase (a matrix-surround encode).
    pub pseudo_surround: bool,
}

/// Where each channel plays; see the module text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelLayout {
    pub channels: u16,
    /// Speaker bits of the first `mask.count_ones()` channels; never more bits than channels.
    pub mask: u32,
    /// A downmix the stream itself asks for, if any.
    pub matrix_mixdown: Option<MatrixMixdown>,
}

impl ChannelLayout {
    /// The conventional layout for `channels` channels, as FLAC (RFC 9639 section 9.1.3) and
    /// WAVE_FORMAT_EXTENSIBLE's defaults have it: mono is the front centre; 2 front left and right;
    /// 3 adds the centre; 4 is quadraphonic (front and back pairs); 5 is 5.0 and 6 is 5.1 (back
    /// surrounds); 7 is 6.1 (back centre and side surrounds); 8 is 7.1 (back and side surrounds).
    /// More channels have no known speakers.
    pub fn default_for(channels: u16) -> ChannelLayout {
        let mask = match channels {
            1 => FRONT_CENTER,
            2 => FRONT_LEFT | FRONT_RIGHT,
            3 => FRONT_LEFT | FRONT_RIGHT | FRONT_CENTER,
            4 => FRONT_LEFT | FRONT_RIGHT | BACK_LEFT | BACK_RIGHT,
            5 => FRONT_LEFT | FRONT_RIGHT | FRONT_CENTER | BACK_LEFT | BACK_RIGHT,
            6 => FRONT_LEFT | FRONT_RIGHT | FRONT_CENTER | LOW_FREQUENCY | BACK_LEFT | BACK_RIGHT,
            7 => {
                FRONT_LEFT
                    | FRONT_RIGHT
                    | FRONT_CENTER
                    | LOW_FREQUENCY
                    | BACK_CENTER
                    | SIDE_LEFT
                    | SIDE_RIGHT
            }
            8 => {
                FRONT_LEFT
                    | FRONT_RIGHT
                    | FRONT_CENTER
                    | LOW_FREQUENCY
                    | BACK_LEFT
                    | BACK_RIGHT
                    | SIDE_LEFT
                    | SIDE_RIGHT
            }
            _ => 0,
        };
        ChannelLayout {
            channels,
            mask,
            matrix_mixdown: None,
        }
    }

    /// `channels` channels on the speakers of `mask` (a WAVE `dwChannelMask`). Undefined bits are
    /// dropped, and so are the highest bits when the mask names more speakers than there are
    /// channels (as WAVE_FORMAT_EXTENSIBLE says to do). A mask of 0 means the speakers are not
    /// named: the conventional layout for the count is taken.
    pub fn from_mask(channels: u16, mask: u32) -> ChannelLayout {
        let mut mask = mask & ALL;
        if mask == 0 {
            return ChannelLayout::default_for(channels);
        }
        while mask.count_ones() > u32::from(channels) {
            mask &= !(1 << (31 - mask.leading_zeros()));
        }
        ChannelLayout {
            channels,
            mask,
            matrix_mixdown: None,
        }
    }

    /// The speaker bit of channel `index`, or `None` for a channel without a known speaker (and
    /// past the last channel).
    pub fn speaker(&self, index: usize) -> Option<u32> {
        if index >= usize::from(self.channels) {
            return None;
        }
        let mut rest = self.mask;
        let mut i = 0;
        while rest != 0 {
            let bit = rest.isolate_lowest_one();
            if i == index {
                return Some(bit);
            }
            rest &= !bit;
            i += 1;
        }
        None
    }

    /// The channel that plays from `bit`, if any.
    pub fn index_of(&self, bit: u32) -> Option<usize> {
        if self.mask & bit == 0 || bit.count_ones() != 1 {
            return None;
        }
        Some((self.mask & (bit - 1)).count_ones() as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_layouts_have_one_speaker_per_channel_up_to_eight() {
        for n in 1..=8u16 {
            let l = ChannelLayout::default_for(n);
            assert_eq!(l.mask.count_ones(), u32::from(n), "{n} channels");
        }
        assert_eq!(ChannelLayout::default_for(6).mask, 0x3F);
        assert_eq!(ChannelLayout::default_for(8).mask, 0x63F);
        assert_eq!(ChannelLayout::default_for(9).mask, 0);
    }

    #[test]
    fn speakers_come_in_ascending_bit_order() {
        let l = ChannelLayout::default_for(7);
        let s: Vec<_> = (0..8).map(|i| l.speaker(i)).collect();
        assert_eq!(
            s,
            [
                Some(FRONT_LEFT),
                Some(FRONT_RIGHT),
                Some(FRONT_CENTER),
                Some(LOW_FREQUENCY),
                Some(BACK_CENTER),
                Some(SIDE_LEFT),
                Some(SIDE_RIGHT),
                None
            ]
        );
        assert_eq!(l.index_of(SIDE_LEFT), Some(5));
        assert_eq!(l.index_of(BACK_LEFT), None);
    }

    #[test]
    fn a_mask_is_cut_to_the_channel_count() {
        let l = ChannelLayout::from_mask(2, 0x3F);
        assert_eq!(l.mask, FRONT_LEFT | FRONT_RIGHT);
        let l = ChannelLayout::from_mask(3, 0);
        assert_eq!(l, ChannelLayout::default_for(3));
        let l = ChannelLayout::from_mask(4, FRONT_LEFT | FRONT_RIGHT);
        assert_eq!((l.speaker(1), l.speaker(2)), (Some(FRONT_RIGHT), None));
        assert_eq!(ChannelLayout::from_mask(2, 0x8000_0003).mask, 0x3);
    }
}
