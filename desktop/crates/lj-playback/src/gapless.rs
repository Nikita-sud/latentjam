// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `GaplessJoin.kt`: a seam without a gap. The next track of an album that runs on (a live
//! record, a mix, the movements of one work) is queued on the same output right behind the current
//! one, and the two play sample after sample. Everything else keeps the plain seam, where the next
//! track is loaded when the current one has ended. Pure rules; the engine queues and the controller
//! adopts the row.

/// How long before the end of a track its successor is queued: time to open the file, little time
/// for the queue to change.
pub const GAPLESS_LEAD_MS: i64 = 3_000;

/// How often the join is looked at near a seam.
pub const GAPLESS_NEAR_TICK_MS: i64 = 50;

/// At most how seldom the join is looked at far from a seam.
pub const GAPLESS_IDLE_TICK_MS: i64 = 1_000;

/// Whether the row after the current one may be queued behind it. Only with smooth transitions off
/// (they overlap the tracks instead), never for a track that follows itself or under repeat-one,
/// never while the sleep timer holds the player to the end of this track, and only for the next
/// track of the same album: any other pair has silence at its edges, and keeps the plain seam.
/// The engine adds its own conditions (a local file of the same sample rate and channel count).
pub fn gapless_join_wanted(
    crossfade_ms: i64,
    repeat_one: bool,
    finishing_track: bool,
    file_backend: bool,
    next_is_local_file: bool,
    next_is_same_track: bool,
    continues_album: bool,
) -> bool {
    crossfade_ms <= 0
        && !repeat_one
        && !finishing_track
        && file_backend
        && next_is_local_file
        && !next_is_same_track
        && continues_album
}

/// Whether the current track is near enough to its end ([`GAPLESS_LEAD_MS`]) for the next one to
/// be queued now.
pub fn within_gapless_lead(position_ms: i64, duration_ms: i64) -> bool {
    duration_ms > 0 && duration_ms.wrapping_sub(position_ms) <= GAPLESS_LEAD_MS
}

/// Where the queued track's segment "starts" on the output's clock: the clock counts on through
/// the seam, so with the previous segment begun at `previous_segment_start` of a file
/// `previous_length` frames long, frame f of the next file is played at clock time
/// f - (previous_segment_start - previous_length).
pub fn seam_segment_start(previous_segment_start: i64, previous_length: i64) -> i64 {
    previous_segment_start.wrapping_sub(previous_length)
}

/// What the controller does when the engine says the queued track has begun.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SeamAdoption {
    /// The row that was queued is still the one that follows: it becomes the current row, already
    /// sounding.
    Adopt,
    /// The queue changed in the last moment, or the join is not known here: the row that should
    /// follow is loaded the plain way.
    Reload,
}

pub fn seam_adoption(
    join_known: bool,
    queued_row_still_next: bool,
    generation_as_expected: bool,
) -> SeamAdoption {
    if join_known && queued_row_still_next && generation_as_expected {
        SeamAdoption::Adopt
    } else {
        SeamAdoption::Reload
    }
}

/// When to look again: soon near the seam, else when the lead begins.
pub fn gapless_tick_ms(position_ms: i64, duration_ms: i64) -> i64 {
    if duration_ms <= 0 {
        return GAPLESS_IDLE_TICK_MS;
    }
    let until_lead = duration_ms
        .wrapping_sub(GAPLESS_LEAD_MS)
        .wrapping_sub(position_ms);
    until_lead.clamp(GAPLESS_NEAR_TICK_MS, GAPLESS_IDLE_TICK_MS)
}

#[cfg(test)]
mod tests;
