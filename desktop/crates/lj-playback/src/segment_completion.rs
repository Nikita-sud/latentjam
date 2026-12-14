// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `SegmentCompletion.kt`: what it means when the file player says a scheduled segment is
//! finished. It says so when the segment has played out, and also when it is emptied without
//! having played: stopped here (told apart by a token), or by the system stopping the output. And
//! the end of a track can come while nothing can move on: paused, or with the output stopped. Pure,
//! so the tests hold every row; the engine and the controller only gather the facts.

use crate::model::StartCause;

/// What the player's notice says about the segment itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SegmentEnd {
    /// A segment that was replaced here (a seek, a load): nothing.
    Stale,
    /// The segment played to its end.
    PlayedOut,
    /// The system emptied the player mid-track: nothing is scheduled any more, and the track has
    /// not ended.
    Flushed,
}

/// `token_current`: the notice is for the segment now cued. A running output only reports segments
/// it played, also for a file whose audio stops short of its stated length. On a stopped output the
/// notice is a real end only when the last frame known to have sounded (`rendered_frame`) is within
/// `tolerance_frames` of the segment's end (`segment_end_frame`): the stop then came with the end,
/// and at most that much of the tail is lost.
pub fn segment_end(
    token_current: bool,
    engine_running: bool,
    rendered_frame: i64,
    segment_end_frame: i64,
    tolerance_frames: i64,
) -> SegmentEnd {
    if !token_current {
        SegmentEnd::Stale
    } else if engine_running || rendered_frame >= segment_end_frame.wrapping_sub(tolerance_frames) {
        SegmentEnd::PlayedOut
    } else {
        SegmentEnd::Flushed
    }
}

/// What the controller does with a row that played out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ItemEnd {
    /// Not the row at the playhead any more: nothing.
    Ignore,
    /// Move on now: the next track, a repeat, or the overlap's track taking over.
    Advance,
    /// Nothing can move on now; the row is remembered as ended, and the next Play moves on instead
    /// of replaying it.
    Remember,
}

/// `playing` is what the app means; `pause_fading`: a pause is still fading out, with the output
/// rendering; `output_running`: the output renders; `overlap_sounding`: the next track is already
/// sounding under this one's end, and takes over even inside a pause's fade. `hold_at_end`:
/// playback is held to this track (the sleep timer's end of track): it stops at the row's end
/// instead of starting the next track for the timer to pause a moment in. Kotlin's default
/// `hold_at_end` is `false`.
pub fn item_end(
    current_item: bool,
    playing: bool,
    pause_fading: bool,
    output_running: bool,
    overlap_sounding: bool,
    hold_at_end: bool,
) -> ItemEnd {
    if !current_item {
        ItemEnd::Ignore
    } else if playing && output_running && hold_at_end && !overlap_sounding {
        ItemEnd::Remember
    } else if (playing && output_running) || (pause_fading && output_running && overlap_sounding) {
        ItemEnd::Advance
    } else {
        ItemEnd::Remember
    }
}

/// Whether moving on with no row ahead stops playback. It does when the track ended; a Next pressed
/// on the last row changes nothing.
pub fn stops_with_nothing_ahead(cause: StartCause) -> bool {
    cause != StartCause::SkipNext
}

/// The whole table: what a player's notice comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompletionMeaning {
    Ignore,
    CueAgain,
    Advance,
    RememberEnded,
}

#[allow(clippy::too_many_arguments)]
pub fn completion_meaning(
    token_current: bool,
    engine_running: bool,
    rendered_frame: i64,
    segment_end_frame: i64,
    tolerance_frames: i64,
    current_item: bool,
    playing: bool,
    pause_fading: bool,
    overlap_sounding: bool,
) -> CompletionMeaning {
    match segment_end(
        token_current,
        engine_running,
        rendered_frame,
        segment_end_frame,
        tolerance_frames,
    ) {
        SegmentEnd::Stale => CompletionMeaning::Ignore,
        SegmentEnd::Flushed => CompletionMeaning::CueAgain,
        SegmentEnd::PlayedOut => {
            match item_end(
                current_item,
                playing,
                pause_fading,
                engine_running,
                overlap_sounding,
                false,
            ) {
                ItemEnd::Ignore => CompletionMeaning::Ignore,
                ItemEnd::Advance => CompletionMeaning::Advance,
                ItemEnd::Remember => CompletionMeaning::RememberEnded,
            }
        }
    }
}

/// Whether a Play on a row remembered as ended (`end_remembered`) plays out its last frame, so that
/// its end is reported again and playback moves on, instead of the finished track starting over.
/// Only when there is something to move on to: at the end of the queue a Play starts the last
/// track again, as it always did.
pub fn plays_out_remembered_end(
    end_remembered: bool,
    repeat_one: bool,
    smart: bool,
    rows_ahead: i32,
) -> bool {
    end_remembered && (repeat_one || smart || rows_ahead > 0)
}

#[cfg(test)]
mod tests;
