// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The channel elements a stream's access units carry and where each channel plays: from the
//! channel configuration (ISO/IEC 14496-3 Table 1.19) or from a program config element.
//!
//! The decoder keeps its channels in element order (a channel pair's two channels side by side)
//! and writes them out in the desktop's canonical order, that of the WAVE speaker bits
//! (`lj_core::channel_layout`): front left, front right, front centre, LFE, back left, back
//! right, front left and right of centre, back centre, side left, side right. Channels whose
//! speaker the canonical order has no place for (a third front pair, a second LFE) come after the
//! placed ones, in element order, without a speaker.

use lj_core::channel_layout::speaker::*;
use lj_core::{ChannelLayout, MatrixMixdown};

use crate::config::{Pce, PceElement};

/// What kind of channel element a slot takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Single,
    Pair,
    Lfe,
}

/// One channel element the programme expects in every access unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Slot {
    pub kind: Kind,
    /// The element_instance_tag a program config element gives it; `None` for a channel
    /// configuration, whose elements are taken in the order they come.
    pub tag: Option<u8>,
    /// Its first channel in the decoder's element order.
    pub first: usize,
}

impl Slot {
    pub fn channels(&self) -> usize {
        if self.kind == Kind::Pair {
            2
        } else {
            1
        }
    }
}

/// See the module text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Program {
    pub slots: Vec<Slot>,
    /// `output[c]`: where the decoder's channel `c` (element order) goes in the output.
    pub output: Vec<usize>,
    pub layout: ChannelLayout,
}

impl Program {
    /// Channels of the programme.
    pub fn channels(&self) -> usize {
        self.output.len()
    }

    /// A programme of one single channel element: the only one that may carry parametric stereo.
    pub fn is_mono(&self) -> bool {
        self.slots.len() == 1 && self.slots[0].kind == Kind::Single
    }

    /// The elements of channel configuration `config` (1 to 7, 11 and 12), in the order the
    /// standard sends them.
    pub fn from_configuration(config: i32) -> Option<Program> {
        use Kind::*;
        let c = FRONT_CENTER;
        let lr = [FRONT_LEFT, FRONT_RIGHT];
        let back = [BACK_LEFT, BACK_RIGHT];
        let side = [SIDE_LEFT, SIDE_RIGHT];
        let elements: Vec<(Kind, [u32; 2])> = match config {
            1 => vec![(Single, [c, 0])],
            2 => vec![(Pair, lr)],
            3 => vec![(Single, [c, 0]), (Pair, lr)],
            // Centre, front pair, back centre ("Cs").
            4 => vec![(Single, [c, 0]), (Pair, lr), (Single, [BACK_CENTER, 0])],
            5 => vec![(Single, [c, 0]), (Pair, lr), (Pair, back)],
            6 => vec![
                (Single, [c, 0]),
                (Pair, lr),
                (Pair, back),
                (Lfe, [LOW_FREQUENCY, 0]),
            ],
            // 7.1 "front wide" of the 2005 table: centre, the inner front pair (left and right
            // of centre), the outer front pair, the surround pair, LFE.
            7 => vec![
                (Single, [c, 0]),
                (Pair, [FRONT_LEFT_OF_CENTER, FRONT_RIGHT_OF_CENTER]),
                (Pair, lr),
                (Pair, back),
                (Lfe, [LOW_FREQUENCY, 0]),
            ],
            // 6.1: centre, front pair, surround pair, back centre, LFE.
            11 => vec![
                (Single, [c, 0]),
                (Pair, lr),
                (Pair, side),
                (Single, [BACK_CENTER, 0]),
                (Lfe, [LOW_FREQUENCY, 0]),
            ],
            // 7.1 with surround and rear surround pairs.
            12 => vec![
                (Single, [c, 0]),
                (Pair, lr),
                (Pair, side),
                (Pair, back),
                (Lfe, [LOW_FREQUENCY, 0]),
            ],
            _ => return None,
        };
        let tagged: Vec<(Kind, Option<u8>, [u32; 2])> =
            elements.into_iter().map(|(k, p)| (k, None, p)).collect();
        Some(Self::build(&tagged, None))
    }

    /// The elements a program config element lists, front, side, back, then LFE, each with the
    /// speakers its place gives it: the first single front element is the centre, the outermost
    /// front pair the front left and right, the pair inside it left and right of centre; the
    /// first side pair the side surrounds; the outermost back pair the back surrounds and a back
    /// single element the back centre. A 3/2 programme with its surrounds in the side group
    /// keeps them as side speakers. Anything else has no speaker.
    pub fn from_pce(p: &Pce) -> Program {
        let mut taken = 0u32;
        let mut place = |want: [u32; 2], pair: bool| -> [u32; 2] {
            let fits = if pair {
                want[0] != 0 && taken & (want[0] | want[1]) == 0
            } else {
                want[0] != 0 && taken & want[0] == 0
            };
            if !fits {
                return [0, 0];
            }
            taken |= want[0] | if pair { want[1] } else { 0 };
            want
        };
        let mut list: Vec<(Kind, Option<u8>, [u32; 2])> = Vec::new();
        let kind = |e: &PceElement| if e.is_cpe { Kind::Pair } else { Kind::Single };
        let front = p.front();
        let front_pairs: Vec<usize> = (0..front.len()).filter(|&i| front[i].is_cpe).collect();
        for (i, e) in front.iter().enumerate() {
            let want = if e.is_cpe {
                let rank_from_outside =
                    front_pairs.len() - 1 - front_pairs.iter().position(|&x| x == i).unwrap_or(0);
                match rank_from_outside {
                    0 => [FRONT_LEFT, FRONT_RIGHT],
                    1 => [FRONT_LEFT_OF_CENTER, FRONT_RIGHT_OF_CENTER],
                    _ => [0, 0],
                }
            } else {
                [FRONT_CENTER, 0]
            };
            list.push((kind(e), Some(e.tag), place(want, e.is_cpe)));
        }
        for e in p.side() {
            let want = if e.is_cpe {
                [SIDE_LEFT, SIDE_RIGHT]
            } else {
                [0, 0]
            };
            list.push((kind(e), Some(e.tag), place(want, e.is_cpe)));
        }
        for e in p.back() {
            let want = if e.is_cpe {
                [BACK_LEFT, BACK_RIGHT]
            } else {
                [BACK_CENTER, 0]
            };
            list.push((kind(e), Some(e.tag), place(want, e.is_cpe)));
        }
        for &tag in p.lfe() {
            list.push((Kind::Lfe, Some(tag), place([LOW_FREQUENCY, 0], false)));
        }
        let mixdown = p
            .matrix_mixdown
            .map(|(index, pseudo_surround)| MatrixMixdown {
                index,
                pseudo_surround,
            });
        Self::build(&list, mixdown)
    }

    fn build(elements: &[(Kind, Option<u8>, [u32; 2])], mixdown: Option<MatrixMixdown>) -> Program {
        let mut slots = Vec::with_capacity(elements.len());
        let mut speakers = Vec::new();
        for &(kind, tag, place) in elements {
            let first = speakers.len();
            slots.push(Slot { kind, tag, first });
            speakers.push(place[0]);
            if kind == Kind::Pair {
                speakers.push(place[1]);
            }
        }
        let mask = speakers.iter().fold(0u32, |m, &s| m | s);
        let placed = mask.count_ones() as usize;
        let mut unplaced = 0;
        let output = speakers
            .iter()
            .map(|&s| {
                if s != 0 {
                    (mask & (s - 1)).count_ones() as usize
                } else {
                    unplaced += 1;
                    placed + unplaced - 1
                }
            })
            .collect::<Vec<_>>();
        let layout = ChannelLayout {
            channels: output.len() as u16,
            mask,
            matrix_mixdown: mixdown,
        };
        Program {
            slots,
            output,
            layout,
        }
    }

    /// The slot an element of `kind` with `tag` fills, given the slots `filled` already: for a
    /// channel configuration the next one of its kind; for a program config element the first
    /// unfilled one of its kind with the same tag, else the first unfilled one of its kind.
    pub fn slot_for(&self, kind: Kind, tag: u8, filled: &[bool]) -> Option<usize> {
        let open = |i: &usize| !filled[*i] && self.slots[*i].kind == kind;
        (0..self.slots.len())
            .filter(open)
            .find(|&i| self.slots[i].tag.is_none_or(|t| t == tag))
            .or_else(|| (0..self.slots.len()).find(open))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configurations_come_out_in_the_canonical_order() {
        // 5.1: C, L R, Ls Rs, LFE -> FL FR FC LFE BL BR.
        let p = Program::from_configuration(6).unwrap();
        assert_eq!(p.output, [2, 0, 1, 4, 5, 3]);
        assert_eq!(p.layout, ChannelLayout::default_for(6));
        // 7.1 front wide: C, Lc Rc, L R, Ls Rs, LFE -> FL FR FC LFE BL BR FLC FRC.
        let p = Program::from_configuration(7).unwrap();
        assert_eq!(p.output, [2, 6, 7, 0, 1, 4, 5, 3]);
        assert_eq!(p.layout.mask, 0xFF);
        let p = Program::from_configuration(4).unwrap();
        assert_eq!(p.output, [2, 0, 1, 3]);
        assert_eq!(
            p.layout.mask,
            FRONT_LEFT | FRONT_RIGHT | FRONT_CENTER | BACK_CENTER
        );
        assert_eq!(
            Program::from_configuration(11).unwrap().layout,
            ChannelLayout::default_for(7)
        );
        assert_eq!(
            Program::from_configuration(12).unwrap().layout,
            ChannelLayout::default_for(8)
        );
        assert!(Program::from_configuration(8).is_none());
        assert!(Program::from_configuration(1).unwrap().is_mono());
    }

    /// ISO/IEC 14496-3 Table 1.19 (channelConfiguration): the elements of each configuration in
    /// the order they are sent, and the speaker of each of their channels. The masks pin the
    /// WAVE_FORMAT_EXTENSIBLE speaker bits `lj_core` gives these speakers.
    #[test]
    fn table_1_19_elements_in_order_and_their_speakers() {
        use Kind::*;
        let (c, l, r) = (FRONT_CENTER, FRONT_LEFT, FRONT_RIGHT);
        type Elements<'a> = &'a [(Kind, &'a [u32])];
        let cases: [(i32, Elements, u32); 9] = [
            (1, &[(Single, &[c])], 0x4),
            (2, &[(Pair, &[l, r])], 0x3),
            (3, &[(Single, &[c]), (Pair, &[l, r])], 0x7),
            // Cs, the rear surround centre.
            (
                4,
                &[(Single, &[c]), (Pair, &[l, r]), (Single, &[BACK_CENTER])],
                0x107,
            ),
            (
                5,
                &[
                    (Single, &[c]),
                    (Pair, &[l, r]),
                    (Pair, &[BACK_LEFT, BACK_RIGHT]),
                ],
                0x37,
            ),
            (
                6,
                &[
                    (Single, &[c]),
                    (Pair, &[l, r]),
                    (Pair, &[BACK_LEFT, BACK_RIGHT]),
                    (Lfe, &[LOW_FREQUENCY]),
                ],
                0x3F,
            ),
            // Centre, left and right centre front (inner pair), left and right outside front
            // (outer pair), surround pair, LFE.
            (
                7,
                &[
                    (Single, &[c]),
                    (Pair, &[FRONT_LEFT_OF_CENTER, FRONT_RIGHT_OF_CENTER]),
                    (Pair, &[l, r]),
                    (Pair, &[BACK_LEFT, BACK_RIGHT]),
                    (Lfe, &[LOW_FREQUENCY]),
                ],
                0xFF,
            ),
            // 6.1: surround pair, rear surround centre (Cs), LFE.
            (
                11,
                &[
                    (Single, &[c]),
                    (Pair, &[l, r]),
                    (Pair, &[SIDE_LEFT, SIDE_RIGHT]),
                    (Single, &[BACK_CENTER]),
                    (Lfe, &[LOW_FREQUENCY]),
                ],
                0x70F,
            ),
            // 7.1: surround pair (Ls Rs), rear surround pair (Lsr Rsr), LFE.
            (
                12,
                &[
                    (Single, &[c]),
                    (Pair, &[l, r]),
                    (Pair, &[SIDE_LEFT, SIDE_RIGHT]),
                    (Pair, &[BACK_LEFT, BACK_RIGHT]),
                    (Lfe, &[LOW_FREQUENCY]),
                ],
                0x63F,
            ),
        ];
        for (config, elements, mask) in cases {
            let p = Program::from_configuration(config).unwrap();
            assert_eq!(p.layout.mask, mask, "configuration {config}");
            assert_eq!(p.slots.len(), elements.len(), "configuration {config}");
            for (slot, (kind, speakers)) in p.slots.iter().zip(elements) {
                assert_eq!(slot.kind, *kind, "configuration {config}");
                for (k, &speaker) in speakers.iter().enumerate() {
                    let at = p.output[slot.first + k];
                    assert_eq!(
                        p.layout.speaker(at),
                        Some(speaker),
                        "configuration {config}, element channel {}",
                        slot.first + k
                    );
                }
            }
        }
        // 0 is a program config element's; 8 to 10 and 15 are reserved; 13 (22.2) and 14 (7.1
        // with a front height pair) are not decoded.
        for config in [0, 8, 9, 10, 13, 14, 15] {
            assert!(Program::from_configuration(config).is_none(), "{config}");
            assert!(!crate::config::configuration_supported(config));
        }
    }

    fn el(is_cpe: bool, tag: u8) -> PceElement {
        PceElement { is_cpe, tag }
    }

    #[test]
    fn a_program_config_element_places_its_elements() {
        let mut p = Pce::default();
        p.front[..3].copy_from_slice(&[el(false, 0), el(true, 0), el(true, 1)]);
        p.front_count = 3;
        p.side[0] = el(true, 2);
        p.side_count = 1;
        p.back[..2].copy_from_slice(&[el(true, 3), el(false, 1)]);
        p.back_count = 2;
        p.lfe[..2].copy_from_slice(&[0, 1]);
        p.lfe_count = 2;
        p.matrix_mixdown = Some((1, true));
        let prog = Program::from_pce(&p);
        // C | Lc Rc | L R | Sl Sr | Bl Br | Cs | LFE | LFE2 (no speaker).
        assert_eq!(prog.channels(), 12);
        assert_eq!(prog.layout.mask, 0x7FF);
        assert_eq!(prog.output, [2, 6, 7, 0, 1, 9, 10, 4, 5, 8, 3, 11]);
        assert_eq!(
            prog.layout.matrix_mixdown,
            Some(MatrixMixdown {
                index: 1,
                pseudo_surround: true
            })
        );
        // Tags pick the slot; an unknown tag takes the first open one of its kind.
        let filled = vec![false; prog.slots.len()];
        assert_eq!(prog.slot_for(Kind::Pair, 1, &filled), Some(2));
        assert_eq!(prog.slot_for(Kind::Single, 1, &filled), Some(5));
        assert_eq!(prog.slot_for(Kind::Pair, 9, &filled), Some(1));
        assert_eq!(prog.slot_for(Kind::Lfe, 1, &filled), Some(7));
    }
}
