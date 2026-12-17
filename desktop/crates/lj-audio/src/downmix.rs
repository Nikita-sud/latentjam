// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The one channel conversion of the player: a matrix from the decoder's channels (in the
//! canonical order of `lj_core::channel_layout`, with the speakers its [`ChannelLayout`] names)
//! to the device's.
//!
//! * The same count: unchanged.
//! * Mono to anything: the one channel on every speaker. Stereo to mono: the average. Stereo to
//!   more speakers: left and right, the rest silent. (As before this module.)
//! * More than two channels to stereo or mono: ITU-R BS.775 downmix. Front left and right go to
//!   their side at full level, the centre to both at -3 dB (0.7071), each surround (back or side)
//!   to its side at -3 dB, the back centre to both at -6 dB (0.5, the surround's -3 dB split over
//!   two speakers); mono is the sum of a speaker's two stereo coefficients times 0.7071, so the
//!   centre is 1, front left and right 0.7071 and the surrounds 0.5 (BS.775's 3/2 to 1/0). The LFE
//!   channel is left out, as BS.775 leaves it out: it carries what the main channels already hold
//!   down to their own low limit, and in a stereo pair it would add low end the mix never had.
//!   Speakers BS.775 has no place for: front left and right of centre are panned at constant
//!   power where they sit, halfway between their side and the centre (0.9239 / 0.3827); the top
//!   speakers go where their floor speaker goes, 3 dB lower; a channel without a known speaker
//!   goes to both sides at -6 dB.
//! * An AAC stream whose program config element asks for a matrix downmix
//!   ([`MatrixMixdown`], ISO/IEC 14496-3 `matrix_mixdown_idx`) of a 3/2 programme gets it instead
//!   of BS.775's: the surrounds at the stream's gain A (1/sqrt 2, 1/2, 1/(2 sqrt 2) or 0), in
//!   opposite phase when `pseudo_surround_enable` says the mix is a matrix-surround encode. Mono
//!   is the average of that pair.
//! * More than two channels to more than two speakers: a channel whose speaker the device has
//!   (taken to have the conventional layout for its count) goes there; any other is folded into
//!   the device's front pair with its stereo coefficients.
//!
//! No conversion may clip what the decoder gave inside full scale: when a device channel would
//! sum more than 1 in absolute coefficients, every coefficient is scaled down by the largest such
//! sum (for 5.1 to stereo by 1 / (1 + 2 * 0.7071) = 0.4142, -7.66 dB), so that full-scale input in
//! every channel, in any polarity, stays within full scale. This is a fixed gain per format, not
//! a limiter: it never pumps, and quiet passages keep their balance with loud ones. The matrix
//! downmix of the AAC standard is normalised the same way.

use lj_core::channel_layout::speaker::*;
use lj_core::{ChannelLayout, MatrixMixdown};

/// -3 dB.
const K: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// cos(pi / 8) and sin(pi / 8): constant-power pan halfway between a side and the centre.
const PAN_NEAR: f32 = 0.923_879_5;
const PAN_FAR: f32 = 0.382_683_43;

/// Left and right coefficients of a speaker in a stereo downmix (see the module text).
pub fn stereo_coefficients(speaker: Option<u32>) -> (f32, f32) {
    match speaker {
        Some(FRONT_LEFT) => (1.0, 0.0),
        Some(FRONT_RIGHT) => (0.0, 1.0),
        Some(FRONT_CENTER) => (K, K),
        Some(LOW_FREQUENCY) => (0.0, 0.0),
        Some(BACK_LEFT) | Some(SIDE_LEFT) => (K, 0.0),
        Some(BACK_RIGHT) | Some(SIDE_RIGHT) => (0.0, K),
        Some(BACK_CENTER) => (0.5, 0.5),
        Some(FRONT_LEFT_OF_CENTER) => (PAN_NEAR, PAN_FAR),
        Some(FRONT_RIGHT_OF_CENTER) => (PAN_FAR, PAN_NEAR),
        Some(TOP_FRONT_LEFT) => (K, 0.0),
        Some(TOP_FRONT_RIGHT) => (0.0, K),
        Some(TOP_FRONT_CENTER) | Some(TOP_CENTER) => (0.5, 0.5),
        Some(TOP_BACK_LEFT) => (0.5, 0.0),
        Some(TOP_BACK_RIGHT) => (0.0, 0.5),
        Some(TOP_BACK_CENTER) => (0.5 * K, 0.5 * K),
        _ => (0.5, 0.5),
    }
}

/// The surround gain A of ISO/IEC 14496-3's matrix downmix, by `matrix_mixdown_idx`.
pub const MATRIX_MIXDOWN_A: [f32; 4] = [K, 0.5, 0.5 * K, 0.0];

/// A 3/2 programme (front left, right and centre, two surrounds, LFE or not, nothing else): the
/// only one the AAC matrix downmix is defined for. Returns the channel indices of L, R, C, Ls, Rs.
fn three_two(layout: &ChannelLayout) -> Option<[usize; 5]> {
    let surround = if layout.mask & (BACK_LEFT | BACK_RIGHT) == BACK_LEFT | BACK_RIGHT {
        [BACK_LEFT, BACK_RIGHT]
    } else {
        [SIDE_LEFT, SIDE_RIGHT]
    };
    let core = FRONT_LEFT | FRONT_RIGHT | FRONT_CENTER | surround[0] | surround[1];
    if layout.mask & core != core
        || layout.mask & !(core | LOW_FREQUENCY) != 0
        || layout.mask.count_ones() != u32::from(layout.channels)
    {
        return None;
    }
    Some([
        layout.index_of(FRONT_LEFT)?,
        layout.index_of(FRONT_RIGHT)?,
        layout.index_of(FRONT_CENTER)?,
        layout.index_of(surround[0])?,
        layout.index_of(surround[1])?,
    ])
}

/// A conversion from `src` to `dst` channels; see the module text.
#[derive(Clone, Debug, PartialEq)]
pub struct Remix {
    src: usize,
    dst: usize,
    /// `dst` rows of `src` coefficients; empty for a copy.
    matrix: Vec<f32>,
}

impl Remix {
    /// The conversion of audio with `layout` to a device of `dst` channels.
    pub fn new(layout: &ChannelLayout, dst: usize) -> Remix {
        let src = usize::from(layout.channels);
        if src == dst || src == 0 || dst == 0 {
            return Remix {
                src,
                dst,
                matrix: Vec::new(),
            };
        }
        let mut m = vec![0.0f32; src * dst];
        if src == 1 {
            // Mono goes to every speaker.
            m.fill(1.0);
        } else if src == 2 {
            if dst == 1 {
                m[0] = 0.5;
                m[1] = 0.5;
            } else {
                m[0] = 1.0;
                m[src + 1] = 1.0;
            }
        } else if dst <= 2 {
            let mut lr = vec![(0.0f32, 0.0f32); src];
            match (layout.matrix_mixdown, three_two(layout)) {
                (
                    Some(MatrixMixdown {
                        index,
                        pseudo_surround,
                    }),
                    Some([l, r, c, ls, rs]),
                ) => {
                    let a = MATRIX_MIXDOWN_A[usize::from(index & 3)];
                    lr[l] = (1.0, 0.0);
                    lr[r] = (0.0, 1.0);
                    lr[c] = (K, K);
                    if pseudo_surround {
                        lr[ls] = (-a, a);
                        lr[rs] = (-a, a);
                    } else {
                        lr[ls] = (a, 0.0);
                        lr[rs] = (0.0, a);
                    }
                }
                _ => {
                    for (ch, x) in lr.iter_mut().enumerate() {
                        *x = stereo_coefficients(layout.speaker(ch));
                    }
                }
            }
            for (ch, &(l, r)) in lr.iter().enumerate() {
                if dst == 2 {
                    m[ch] = l;
                    m[src + ch] = r;
                } else if layout.matrix_mixdown.is_some() && three_two(layout).is_some() {
                    m[ch] = 0.5 * (l + r);
                } else {
                    m[ch] = K * (l + r);
                }
            }
        } else {
            let device = ChannelLayout::default_for(dst as u16);
            for ch in 0..src {
                let speaker = layout.speaker(ch);
                match speaker.and_then(|s| device.index_of(s)) {
                    Some(row) => m[row * src + ch] = 1.0,
                    None => {
                        let (l, r) = stereo_coefficients(speaker);
                        m[ch] = l;
                        m[src + ch] = r;
                    }
                }
            }
        }
        // Never more than full scale out of full scale in.
        let worst = (0..dst)
            .map(|row| {
                m[row * src..(row + 1) * src]
                    .iter()
                    .map(|c| c.abs())
                    .sum::<f32>()
            })
            .fold(0.0f32, f32::max);
        if worst > 1.0 {
            for c in m.iter_mut() {
                *c /= worst;
            }
        }
        Remix {
            src,
            dst,
            matrix: m,
        }
    }

    /// Source and device channel counts.
    pub fn channels(&self) -> (usize, usize) {
        (self.src, self.dst)
    }

    /// The coefficient of source channel `src` in device channel `dst` (1 or 0 for a copy).
    pub fn coefficient(&self, dst: usize, src: usize) -> f32 {
        if self.matrix.is_empty() {
            return if dst == src { 1.0 } else { 0.0 };
        }
        self.matrix[dst * self.src + src]
    }

    /// Appends `input` (interleaved, whole frames of the source's channels) to `out`, converted.
    pub fn process(&self, input: &[f32], out: &mut Vec<f32>) {
        if self.matrix.is_empty() {
            out.extend_from_slice(input);
            return;
        }
        out.reserve(input.len() / self.src * self.dst);
        for frame in input.chunks_exact(self.src) {
            for row in self.matrix.chunks_exact(self.src) {
                let mut sum = 0.0f32;
                for (x, c) in frame.iter().zip(row) {
                    sum += x * c;
                }
                out.push(sum);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-6
    }

    const G51: f32 = 1.0 / (1.0 + 2.0 * K); // 0.4142: 5.1 to stereo normalisation

    #[test]
    fn five_one_to_stereo_is_bs775_scaled_to_full_scale() {
        let r = Remix::new(&ChannelLayout::default_for(6), 2);
        // FL FR FC LFE BL BR.
        let want = [[1.0, 0.0, K, 0.0, K, 0.0], [0.0, 1.0, K, 0.0, 0.0, K]];
        for (row, w) in want.iter().enumerate() {
            for (ch, &c) in w.iter().enumerate() {
                assert!(
                    close(r.coefficient(row, ch), c * G51),
                    "row {row} channel {ch}: {}",
                    r.coefficient(row, ch)
                );
            }
        }
        // Mono: L and R 0.7071, C 1, surrounds 0.5, over their sum 3.414.
        let m = Remix::new(&ChannelLayout::default_for(6), 1);
        let want = [K, K, 1.0, 0.0, 0.5, 0.5];
        let sum: f32 = want.iter().sum();
        for (ch, &c) in want.iter().enumerate() {
            assert!(close(m.coefficient(0, ch), c / sum), "channel {ch}");
        }
    }

    /// The largest absolute output sample for full-scale input of every sign pattern.
    fn worst_peak(r: &Remix) -> f32 {
        let (src, _) = r.channels();
        let mut worst = 0.0f32;
        for signs in 0..1u32 << src {
            let frame: Vec<f32> = (0..src)
                .map(|c| if signs >> c & 1 == 1 { -1.0 } else { 1.0 })
                .collect();
            let mut out = Vec::new();
            r.process(&frame, &mut out);
            worst = out.iter().fold(worst, |w, &x| w.max(x.abs()));
        }
        worst
    }

    #[test]
    fn full_scale_input_on_every_channel_never_clips() {
        let mut layouts: Vec<ChannelLayout> = (3..=8).map(ChannelLayout::default_for).collect();
        layouts.push(ChannelLayout::from_mask(8, 0xFF)); // 7.1 front wide
        layouts.push(ChannelLayout::from_mask(4, 0x107));
        layouts.push(ChannelLayout {
            channels: 10,
            mask: 0x3F,
            matrix_mixdown: None,
        });
        for index in 0..4 {
            for pseudo_surround in [false, true] {
                let mut l = ChannelLayout::default_for(6);
                l.matrix_mixdown = Some(MatrixMixdown {
                    index,
                    pseudo_surround,
                });
                layouts.push(l);
            }
        }
        for l in &layouts {
            for dst in 1..usize::from(l.channels) {
                let r = Remix::new(l, dst);
                let peak = worst_peak(&r);
                assert!(peak <= 1.0 + 1e-6, "{l:?} to {dst}: peak {peak}");
            }
        }
        // What the scaling buys, 5.1 to stereo: in-phase full scale in all six channels.
        let r = Remix::new(&ChannelLayout::default_for(6), 2);
        let mut out = Vec::new();
        r.process(&[1.0; 6], &mut out);
        let unscaled = 1.0 + 2.0 * K;
        assert!(close(out[0], 1.0) && close(out[1], 1.0), "{out:?}");
        eprintln!(
            "5.1 to stereo, full scale in phase on every channel: peak {:.4} unscaled ({:+.2} dBFS), {:.4} scaled",
            unscaled,
            20.0 * unscaled.log10(),
            out[0]
        );
    }

    #[test]
    fn an_aac_matrix_mixdown_replaces_bs775_for_a_three_two_programme() {
        for (index, a) in MATRIX_MIXDOWN_A.iter().enumerate() {
            let mut l = ChannelLayout::default_for(6);
            l.matrix_mixdown = Some(MatrixMixdown {
                index: index as u8,
                pseudo_surround: false,
            });
            let r = Remix::new(&l, 2);
            let g = 1.0 / (1.0 + K + a);
            let want = [[1.0, 0.0, K, 0.0, *a, 0.0], [0.0, 1.0, K, 0.0, 0.0, *a]];
            for (row, w) in want.iter().enumerate() {
                for (ch, &c) in w.iter().enumerate() {
                    assert!(
                        close(r.coefficient(row, ch), c * g),
                        "A {a} row {row} ch {ch}"
                    );
                }
            }
            // Pseudo surround: both surrounds, opposite phase in the left channel.
            l.matrix_mixdown = Some(MatrixMixdown {
                index: index as u8,
                pseudo_surround: true,
            });
            let r = Remix::new(&l, 2);
            let g = 1.0 / (1.0 + K + 2.0 * a);
            let want = [[1.0, 0.0, K, 0.0, -a, -a], [0.0, 1.0, K, 0.0, *a, *a]];
            for (row, w) in want.iter().enumerate() {
                for (ch, &c) in w.iter().enumerate() {
                    assert!(
                        close(r.coefficient(row, ch), c * g),
                        "pseudo A {a} row {row} ch {ch}"
                    );
                }
            }
            // Its mono: the surrounds cancel.
            let m = Remix::new(&l, 1);
            assert!(close(m.coefficient(0, 4), 0.0) && close(m.coefficient(0, 5), 0.0));
        }
        // Not a 3/2 programme (7.1): BS.775 whatever the stream asks.
        let mut l = ChannelLayout::default_for(8);
        l.matrix_mixdown = Some(MatrixMixdown {
            index: 3,
            pseudo_surround: false,
        });
        let r = Remix::new(&l, 2);
        assert!(r.coefficient(0, 4) > 0.0);
    }

    #[test]
    fn other_speakers_and_counts() {
        // 7.1 front wide: FLC panned between left and centre.
        let r = Remix::new(&ChannelLayout::from_mask(8, 0xFF), 2);
        let g = r.coefficient(0, 0);
        assert!(close(r.coefficient(0, 6) / g, PAN_NEAR));
        assert!(close(r.coefficient(1, 6) / g, PAN_FAR));
        // Channels without a speaker go to both sides at -6 dB.
        let r = Remix::new(
            &ChannelLayout {
                channels: 3,
                mask: 0,
                matrix_mixdown: None,
            },
            2,
        );
        assert!(close(r.coefficient(0, 2), r.coefficient(1, 2)));
        // 7.1 to a 5.1 device: the side pair folds into the front pair.
        let r = Remix::new(&ChannelLayout::default_for(8), 6);
        let g = 1.0 / (1.0 + K);
        assert!(close(r.coefficient(0, 0), g) && close(r.coefficient(0, 6), K * g));
        assert!(close(r.coefficient(4, 4), g) && close(r.coefficient(3, 3), g));
        // 5.1 to an 8-channel device: each to its own speaker, nothing scaled.
        let r = Remix::new(&ChannelLayout::default_for(6), 8);
        for ch in 0..6 {
            assert!(close(r.coefficient(ch, ch), 1.0));
        }
        // The two-channel rules stay as they were.
        let mut out = Vec::new();
        Remix::new(&ChannelLayout::default_for(1), 2).process(&[0.5, -0.5], &mut out);
        assert_eq!(out, [0.5, 0.5, -0.5, -0.5]);
        out.clear();
        Remix::new(&ChannelLayout::default_for(2), 1).process(&[1.0, 0.0], &mut out);
        assert_eq!(out, [0.5]);
        out.clear();
        Remix::new(&ChannelLayout::default_for(2), 3).process(&[1.0, 2.0], &mut out);
        assert_eq!(out, [1.0, 2.0, 0.0]);
        out.clear();
        Remix::new(&ChannelLayout::default_for(6), 6)
            .process(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], &mut out);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    }

    /// Noise of a fixed seed, about -20 dBFS RMS, one independent stream per channel.
    fn noise(frames: usize, channels: usize, active: &[usize]) -> Vec<f32> {
        let mut seed = 0x2545_f491u32;
        let mut out = vec![0.0f32; frames * channels];
        for f in 0..frames {
            for &c in active {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                out[f * channels + c] = ((seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.346;
            }
        }
        out
    }

    fn lufs(samples: &[f32], channels: usize) -> f64 {
        let mut m = lj_dsp::ebur128::Ebur128::new(channels, 48_000).unwrap();
        m.add_frames(samples);
        m.loudness_global()
    }

    #[test]
    fn loudness_of_the_downmix_against_its_source() {
        // BS.1770 loudness (5.1 weights: L R C 1, LFE 0, surrounds 1.41) of the source and of
        // its stereo downmix, for surround noise in all five main channels, for a mix whose sound
        // is all in front, and for one in left and right only.
        let r = Remix::new(&ChannelLayout::default_for(6), 2);
        let frames = 48_000 * 5;
        for (what, active) in [
            ("all five main channels", &[0usize, 1, 2, 4, 5][..]),
            ("front three", &[0, 1, 2][..]),
            ("front left and right only", &[0, 1][..]),
        ] {
            let src = noise(frames, 6, active);
            let mut out = Vec::new();
            r.process(&src, &mut out);
            let before = lufs(&src, 6);
            let after = lufs(&out, 2);
            let peak_in = src.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
            let peak_out = out.iter().fold(0.0f32, |m, &x| m.max(x.abs()));
            eprintln!(
                "{what}: source {before:.2} LUFS, stereo downmix {after:.2} LUFS ({:+.2} LU); sample peak {peak_in:.3} -> {peak_out:.3}",
                after - before
            );
            assert!(peak_out <= peak_in * (1.0 + 2.0 * K) * G51 + 1e-6);
            // The scaling costs 20 log10(0.4142) = -7.66 dB against an unscaled BS.775 downmix.
            assert!(after < before);
        }
    }
}
