// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `Crossfade.kt`: the smooth-transition rules (plain fades, overlaps between two tracks,
//! album seams that are left alone) and the gain curves the renderer applies per sample.
//!
//! Every gain function here is pure and allocation-free, for the audio thread.

use std::collections::HashMap;

use crate::kt::{coerce_in_f32, min_f32, pow_f32, tanh_f32};
use crate::model::TrackDescriptor;

/// The slider's contract: transitions can soften up to this many seconds each side.
pub const MAX_CROSSFADE_SECONDS: i32 = 12;

/// Fine enough to keep short gain ramps smooth instead of stepping audibly.
pub const GAIN_RAMP_TICK_MS: i64 = 20;

/// How long a newly learned normalization value takes to reach its target.
pub const NORMALIZATION_RAMP_MS: i64 = 400;

/// How late an overlap may begin and still play its next track from the cued opening.
pub const LATE_OVERLAP_START_MS: i64 = 100;

/// How far ahead of an overlap the next track's opening is decoded.
pub const CROSSFADE_PREROLL_LEAD_MS: i64 = 10_000;

/// Opening decoded beyond the overlap itself. A track can end later than its header's duration
/// says; the overlap then runs on into this margin instead of running out of the next track.
pub const CROSSFADE_INTRO_MARGIN_MS: i64 = 2_000;

/// How quickly an overlap that lost its next track (a queue edit) lets that track go.
pub const CROSSFADE_CANCEL_MS: i64 = 300;

/// The knee of [`soft_clip`] where two tracks sound together (Kotlin's default argument).
pub const SOFT_CLIP_KNEE: f32 = 0.8;

const HALF_PI: f64 = std::f64::consts::PI / 2.0;

/// A persisted or programmatic value degrades to the nearest legal one, never to a crash.
pub fn sanitize_crossfade_seconds(value: i32) -> i32 {
    value.clamp(0, MAX_CROSSFADE_SECONDS)
}

/// Amplitude factor for smooth transitions: rises over the first `fade_ms` of a track and falls
/// over its last `fade_ms`.
///
/// The fallback for a seam that cannot overlap (see [`overlap_length_ms`]): the join stays where
/// it is and only stops being abrupt. Tracks shorter than two fades scale both slopes to halves so
/// a rise and a fall always fit. An unknown duration fades in only: never a surprise mute in the
/// middle of a stream whose end the player cannot see. Kotlin's defaults are `fade_in = true`,
/// `fade_out = true`.
pub fn crossfade_factor(
    position_ms: i64,
    duration_ms: i64,
    fade_ms: i64,
    fade_in: bool,
    fade_out: bool,
) -> f32 {
    if fade_ms <= 0 {
        return 1.0;
    }
    let position = position_ms.max(0);
    if duration_ms <= 0 {
        if !fade_in {
            return 1.0;
        }
        return coerce_in_f32(position.min(fade_ms) as f32 / fade_ms as f32, 0.0, 1.0);
    }
    let effective_fade = fade_ms.min(duration_ms / 2);
    if effective_fade <= 0 {
        return 1.0;
    }
    let rise = if fade_in {
        position.min(effective_fade) as f32 / effective_fade as f32
    } else {
        1.0
    };
    let remaining = duration_ms.wrapping_sub(position).max(0);
    let fall = if fade_out {
        remaining.min(effective_fade) as f32 / effective_fade as f32
    } else {
        1.0
    };
    coerce_in_f32(min_f32(rise, fall), 0.0, 1.0)
}

/// True when `next` is the track that follows `previous` on the same album: the seam the artist
/// wrote (a live set, a segued concept album, a symphony's movements) is not a transition to
/// soften. Same album title and album artist (the display artist when untagged), and the next track
/// number on the same disc or track 1 of the next disc. Missing numbering never counts.
pub fn continues_album(previous: Option<&TrackDescriptor>, next: Option<&TrackDescriptor>) -> bool {
    let (Some(previous), Some(next)) = (previous, next) else {
        return false;
    };
    if previous.id == next.id {
        return false;
    }
    let Some(album) = previous
        .album
        .as_deref()
        .map(kt_trim)
        .filter(|it| !it.is_empty())
    else {
        return false;
    };
    match next.album.as_deref() {
        Some(next_album) if equals_ignore_case(album, kt_trim(next_album)) => {}
        _ => return false,
    }
    let previous_artist = previous
        .album_artist
        .as_deref()
        .or(previous.artist.as_deref())
        .map(kt_trim);
    let next_artist = next
        .album_artist
        .as_deref()
        .or(next.artist.as_deref())
        .map(kt_trim);
    match (previous_artist, next_artist) {
        (Some(p), Some(n)) if !p.is_empty() && equals_ignore_case(p, n) => {}
        _ => return false,
    }
    let Some(track) = previous.track_number else {
        return false;
    };
    let Some(next_track) = next.track_number else {
        return false;
    };
    let disc = previous.disc_number.unwrap_or(1);
    let next_disc = next.disc_number.unwrap_or(1);
    (next_disc == disc && next_track == track.wrapping_add(1))
        || (next_disc == disc.wrapping_add(1) && next_track == 1)
}

/// Whether a track's start and its end may fade: an album seam played in order is left alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FadeEdges {
    pub fade_in: bool,
    pub fade_out: bool,
}

impl FadeEdges {
    pub const BOTH: FadeEdges = FadeEdges {
        fade_in: true,
        fade_out: true,
    };
}

/// [`FadeEdges`] of the queue's rows that are not [`FadeEdges::BOTH`], keyed by each row's player
/// index (`media_indices`, parallel to `rows`, which are in the order they play): no fade where
/// [`continues_album`] joins a row to its neighbour. Per row, not per track: an album row queued
/// again with Play next keeps the album's seams. Only those rows are kept, so a 50 000-row queue
/// costs a map of its album seams. With `repeats_itself` each row's neighbour is itself.
pub fn queue_fade_edges(
    rows: &[Option<TrackDescriptor>],
    media_indices: &[i32],
    repeats_itself: bool,
) -> HashMap<i32, FadeEdges> {
    let mut edges = HashMap::new();
    for (index, current) in rows.iter().enumerate() {
        let Some(current) = current.as_ref() else {
            continue;
        };
        let Some(&media_index) = media_indices.get(index) else {
            continue;
        };
        let previous = if repeats_itself {
            Some(current)
        } else if index == 0 {
            None
        } else {
            rows[index - 1].as_ref()
        };
        let next = if repeats_itself {
            Some(current)
        } else {
            rows.get(index + 1).and_then(Option::as_ref)
        };
        let row_edges = FadeEdges {
            fade_in: !continues_album(previous, Some(current)),
            fade_out: !continues_album(Some(current), next),
        };
        if row_edges != FadeEdges::BOTH {
            edges.insert(media_index, row_edges);
        }
    }
    edges
}

/// dB-linear interpolation avoids a newly measured track dropping several dB in one audio buffer.
/// Kotlin's default `duration_ms` is [`NORMALIZATION_RAMP_MS`].
pub fn normalization_ramp_volume(from: f32, to: f32, elapsed_ms: i64, duration_ms: i64) -> f32 {
    let start = coerce_in_f32(from, 0.0, 1.0);
    let target = coerce_in_f32(to, 0.0, 1.0);
    if duration_ms <= 0 || elapsed_ms >= duration_ms {
        return target;
    }
    if elapsed_ms <= 0 || start == target {
        return start;
    }
    let progress = elapsed_ms as f32 / duration_ms as f32;
    if start > 0.0 && target > 0.0 {
        coerce_in_f32(start * pow_f32(target / start, progress), 0.0, 1.0)
    } else {
        coerce_in_f32(start + (target - start) * progress, 0.0, 1.0)
    }
}

/// How long two tracks actually overlap at a seam: the setting, but never more than a third of
/// either track. A track can be overlapped at both ends, so a third each side leaves it at least a
/// third heard on its own. Zero when either length is unknown: an overlap must know where the
/// outgoing track ends.
pub fn overlap_length_ms(fade_ms: i64, outgoing_ms: i64, incoming_ms: i64) -> i64 {
    if fade_ms <= 0 || outgoing_ms <= 0 || incoming_ms <= 0 {
        return 0;
    }
    fade_ms.min(outgoing_ms / 3).min(incoming_ms / 3).max(0)
}

/// Outgoing amplitude at `progress` (0..1) through an overlap. With [`overlap_in_gain`] the two
/// powers sum to one, so two unrelated songs keep a steady loudness instead of dipping.
pub fn overlap_out_gain(progress: f32) -> f32 {
    (coerce_in_f32(progress, 0.0, 1.0) as f64 * HALF_PI).cos() as f32
}

/// Incoming amplitude at `progress` (0..1) through an overlap; see [`overlap_out_gain`].
pub fn overlap_in_gain(progress: f32) -> f32 {
    (coerce_in_f32(progress, 0.0, 1.0) as f64 * HALF_PI).sin() as f32
}

/// True once the next track's opening should be decoded so it is ready before the overlap begins:
/// [`CROSSFADE_PREROLL_LEAD_MS`] ahead of it, which leaves time for a slow storage read.
pub fn prerolls_now(position_ms: i64, duration_ms: i64, overlap_ms: i64) -> bool {
    overlap_ms > 0
        && duration_ms > 0
        && duration_ms.wrapping_sub(position_ms.max(0))
            <= overlap_ms.wrapping_add(CROSSFADE_PREROLL_LEAD_MS)
}

/// Keeps a sum of two full-scale songs out of hard clipping: unchanged below the knee, and a smooth
/// approach to full scale above it. Only an overlap ever reaches the knee: one normalised track
/// never exceeds full scale on its own. Kotlin's default `knee` is [`SOFT_CLIP_KNEE`].
pub fn soft_clip(sample: f32, knee: f32) -> f32 {
    let magnitude = sample.abs();
    if magnitude <= knee || knee >= 1.0 {
        return sample;
    }
    let over = (magnitude - knee) / (1.0 - knee);
    let limited = knee + (1.0 - knee) * tanh_f32(over);
    if sample < 0.0 {
        -limited
    } else {
        limited
    }
}

/// The knee for an overlap's sum, from how much both tracks sound (`presence`, 0..1): full scale
/// (no limiting) where one track plays alone, so nothing changes at either end of the overlap,
/// sliding down to [`SOFT_CLIP_KNEE`] as both become audible.
pub fn overlap_knee(presence: f32) -> f32 {
    1.0 - (1.0 - SOFT_CLIP_KNEE) * coerce_in_f32(presence, 0.0, 1.0)
}

/// The current track's envelope on a player that overlaps tracks deck by deck: its start, then
/// its end, multiplied.
///
/// The start is the rest of the overlap that brought the track in (`rise_ms`, a sine rise on its
/// own position), else nothing at all for a track that came in through an overlap
/// (`joined_by_overlap`: its rise is over and it must not fade in again), else the plain fade-in.
/// The end follows an overlap's out-curve whenever one is cued, sounding or let go (`curve_ms`),
/// 1 until that overlap begins, and the plain fade-out only when there is none: a plain fade
/// before a shorter overlap would sink the track and the curve would then lift it back. Met at
/// sound edges, the rise begins at the track's first sound (`rise_from_ms`) and the out-curve ends
/// at its last (`curve_end_ms`), silent after it. A fade entry's overlap (`holds_curve`) keeps the
/// track at its own level to that end: its fade-out does the leaving.
///
/// Kotlin's defaults: `rise_from_ms = 0`, `curve_end_ms = duration_ms`, `holds_curve = false`.
#[allow(clippy::too_many_arguments)]
pub fn deck_envelope(
    position_ms: i64,
    duration_ms: i64,
    fade_ms: i64,
    edges: FadeEdges,
    rise_ms: i64,
    joined_by_overlap: bool,
    curve_ms: i64,
    rise_from_ms: i64,
    curve_end_ms: i64,
    holds_curve: bool,
) -> f32 {
    let start = if rise_ms > 0 && position_ms < rise_from_ms.wrapping_add(rise_ms) {
        overlap_in_gain(position_ms.wrapping_sub(rise_from_ms) as f32 / rise_ms as f32)
    } else if joined_by_overlap {
        1.0
    } else if fade_ms > 0 && edges.fade_in {
        crossfade_factor(position_ms, duration_ms, fade_ms, true, false)
    } else {
        1.0
    };
    let end = if curve_ms > 0 && duration_ms > 0 {
        let progress =
            position_ms.wrapping_sub(curve_end_ms.wrapping_sub(curve_ms)) as f32 / curve_ms as f32;
        if progress >= 1.0 {
            0.0
        } else if holds_curve {
            1.0
        } else {
            overlap_out_gain(progress)
        }
    } else if fade_ms > 0 && edges.fade_out {
        crossfade_factor(position_ms, duration_ms, fade_ms, false, true)
    } else {
        1.0
    };
    start * end
}

/// Where the next track starts when an overlap begins at `position_ms` of an outgoing track of
/// `duration_ms`: 0 (its cued opening) when the overlap starts on time, which on a player that
/// looks every few milliseconds means up to [`LATE_OVERLAP_START_MS`] late; otherwise as far into
/// the next track as the overlap has got, so both curves run on one clock.
pub fn late_overlap_start_ms(position_ms: i64, duration_ms: i64, overlap_ms: i64) -> i64 {
    let late = position_ms.wrapping_sub(duration_ms.wrapping_sub(overlap_ms));
    if late > LATE_OVERLAP_START_MS {
        late
    } else {
        0
    }
}

/// How much of the next track's opening to decode ahead for a seam that may sound over `heard_ms`
/// of it: its leading silence, the overlap, the outgoing track's trailing silence.
///
/// At the join the player plays on from the rest of this opening while its decoder works through
/// its own copy of all of it, so the rest must last as long as that takes. A decoder of small
/// packets gets through about ten times real time; half of what is heard, at least
/// [`CROSSFADE_INTRO_MARGIN_MS`], asks three times.
pub fn intro_capture_ms(heard_ms: i64) -> i64 {
    heard_ms.wrapping_add(CROSSFADE_INTRO_MARGIN_MS.max(heard_ms / 2))
}

/// Kotlin's `CharSequence.trim()` on the JVM: drops leading and trailing chars for which
/// `Char.isWhitespace()` holds (`Character.isWhitespace || Character.isSpaceChar`).
fn kt_trim(s: &str) -> &str {
    s.trim_matches(kt_is_whitespace)
}

fn kt_is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{9}'..='\u{D}'
            | '\u{1C}'..='\u{20}'
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// Kotlin's `String.equals(other, ignoreCase = true)`: the same number of UTF-16 units, each pair
/// equal, or equal upper-cased, or equal lower-cased after upper-casing (one char to one char, as
/// `Char.uppercaseChar()` maps).
fn equals_ignore_case(a: &str, b: &str) -> bool {
    if a.encode_utf16().count() != b.encode_utf16().count() {
        return false;
    }
    let mut left = a.chars();
    let mut right = b.chars();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) => {
                if x == y {
                    continue;
                }
                let ux = upper_char(x);
                let uy = upper_char(y);
                if ux == uy || lower_char(ux) == lower_char(uy) {
                    continue;
                }
                return false;
            }
            // Same UTF-16 length but a surrogate pair against two BMP chars: they differ.
            _ => return false,
        }
    }
}

fn upper_char(c: char) -> char {
    let mut it = c.to_uppercase();
    match (it.next(), it.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

fn lower_char(c: char) -> char {
    let mut it = c.to_lowercase();
    match (it.next(), it.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

#[cfg(test)]
mod tests;
