// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The history log as SMART's personal evidence reads it (port of `personalListen` in
//! `PersonalEvidence.kt`, with the `PersonalListen` record of the SMART module).
//!
//! Not ported: `personalTrack`, which keys a track by the SMART module's `songVersionKey`; it
//! belongs with the SMART port.

use crate::types::{ListenEvent, ListenStart, PickSurface, TrackId};

/// The parent id a For You queue logs.
pub const FOR_YOU_PARENT: &str = "foryou";
const SMART_SHUFFLE_MODE: &str = "SMART";

/// How a listen started, as the personal evidence reads it (`PersonalStart`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PersonalStart {
    Pick,
    Queued,
    Auto,
    SkipNext,
    SkipPrevious,
    Repeat,
    Imported,
    Unknown,
}

/// One listen as the personal evidence reads it (`PersonalListen`); the pick surface is the
/// history's own [PickSurface].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonalListen {
    pub track_id: TrackId,
    pub started_at_ms: i64,
    pub listened_ms: Option<i64>,
    pub completed: bool,
    pub skipped: bool,
    pub start: PersonalStart,
    pub surface: Option<PickSurface>,
    pub smart_sourced: bool,
    pub for_you: bool,
    pub album_parent: bool,
    pub shuffle_off: bool,
    pub played_ms: i64,
    pub personal_changed: bool,
}

/// `personalListen`.
pub fn personal_listen(event: &ListenEvent) -> PersonalListen {
    let origin = event.origin.as_ref();
    let start = if event.is_imported() {
        PersonalStart::Imported
    } else {
        match origin.and_then(|o| o.start) {
            Some(ListenStart::UserPick) => PersonalStart::Pick,
            Some(ListenStart::Queued) => PersonalStart::Queued,
            Some(ListenStart::AutoAdvance) => PersonalStart::Auto,
            Some(ListenStart::SkipNext) => PersonalStart::SkipNext,
            Some(ListenStart::SkipPrevious) => PersonalStart::SkipPrevious,
            Some(ListenStart::Repeat) => PersonalStart::Repeat,
            None => PersonalStart::Unknown,
        }
    };
    // A For You suggestion: started from For You without a plan position, unless queued by hand.
    let for_you = origin.is_some_and(|o| {
        o.parent_id.as_deref() == Some(FOR_YOU_PARENT)
            && o.smart_plan_position.is_none()
            && o.start != Some(ListenStart::Queued)
    });
    PersonalListen {
        track_id: event.track_id.clone(),
        started_at_ms: event.started_at_ms,
        listened_ms: event.listened_ms,
        completed: event.completed,
        skipped: event.skipped,
        start,
        surface: origin.and_then(|o| o.pick_surface),
        smart_sourced: origin.is_some_and(|o| o.smart_plan_position.is_some())
            || for_you
            || (origin.is_none()
                && event.shuffle() == Some(SMART_SHUFFLE_MODE)
                && start != PersonalStart::Imported),
        for_you,
        album_parent: origin
            .and_then(|o| o.parent_id.as_deref())
            .is_some_and(|p| p.starts_with("album:")),
        shuffle_off: event.shuffle() == Some("OFF"),
        played_ms: event.played_ms,
        personal_changed: origin.and_then(|o| o.personal_changed) == Some(true),
    }
}
