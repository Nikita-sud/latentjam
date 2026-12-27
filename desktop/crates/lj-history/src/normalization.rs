// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listening log as the statistics page reads it (port of `ListeningNormalization.kt`): in
//! start order, without exact duplicates, with a pause-and-resume of one playback joined back into
//! one listen, and cut into sessions.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_library::name_key::name_key;

use crate::kotlin;
use crate::types::{
    saturating_duration_add, CancellationCheck, Cancelled, ListenEvent, TrackDescriptor, TrackId,
};

/// 2020-01-01 UTC: a listen logged before it comes from a clock that was not set and does not mark
/// where the log began.
pub const PLAUSIBLE_START_MS: i64 = 1_577_836_800_000;
/// 2002-01-01 UTC: the floor for an imported ([ListenEvent::is_imported]) listen.
pub const PLAUSIBLE_IMPORT_START_MS: i64 = 1_009_843_200_000;
/// Longest pause inside one session, measured from the previous listen's end.
pub const SESSION_GAP_MS: i64 = 30 * 60 * 1000;
/// How much earlier than the previous listen's end a start may be before it reads as a clock break.
pub const OVERLAP_TOLERANCE_MS: i64 = 15_000;
/// Longest pause after which a resumed half still joins the listen it continues.
pub const RESUME_WINDOW_MS: i64 = 6 * 60 * 60 * 1000;
/// Slack in the resume-position test.
pub const RESUME_POSITION_SLACK_MS: i64 = 5_000;
const SKIP_THRESHOLD_MS: i64 = 30_000;
const CANCELLATION_CHECK_MASK: usize = 1023;

/// The normalised log. [events] reuses the input's own `Arc`s; only joined listens are new. The
/// side vectors are indexed like [events].
#[derive(Clone, Debug, Default)]
pub struct NormalizedHistory {
    pub events: Vec<Arc<ListenEvent>>,
    /// Session of each event; ids rise with time from 0.
    pub session_ids: Vec<i32>,
    /// True where the event starts well before the previous one ended (a clock jump, or two
    /// devices' logs merged). No session or step crosses it.
    pub breaks_before: Vec<bool>,
    /// Start of the first event that [marks_log_start] (of the first event when none does), or
    /// none for an empty log.
    pub log_start_ms: Option<i64>,
    /// The start and the time heard of each part of a joined listen, by its index in [events].
    pub(crate) halves: HashMap<usize, Vec<(i64, i64)>>,
}

impl NormalizedHistory {
    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// Whether [event]'s start may mark where the log began.
pub fn marks_log_start(event: &ListenEvent) -> bool {
    event.started_at_ms >= PLAUSIBLE_START_MS
        || (event.started_at_ms >= PLAUSIBLE_IMPORT_START_MS && event.is_imported())
}

fn log_start_of(events: &[Arc<ListenEvent>]) -> i64 {
    let first = &events[0];
    if marks_log_start(first) {
        return first.started_at_ms;
    }
    events
        .iter()
        .find(|e| marks_log_start(e))
        .map(|e| e.started_at_ms)
        .unwrap_or(first.started_at_ms)
}

struct Normalizer {
    joined: Vec<Arc<ListenEvent>>,
    breaks: Vec<bool>,
    ends: Vec<i64>,
    session_ids: Vec<i32>,
    halves: HashMap<usize, Vec<(i64, i64)>>,
    session: i32,
    last_end: i64,
    /// The last listen was resumed after a pause longer than a session has: the next one begins
    /// another.
    broken_inside: bool,
}

impl Normalizer {
    fn accept(&mut self, event: &Arc<ListenEvent>) {
        let previous = self.joined.last().cloned();
        // 2. Overlap breaks, judged on uncapped ends.
        let overlap = previous.as_ref().is_some_and(|p| {
            p.listened_ms.is_some()
                && event.listened_ms.is_some()
                && event.started_at_ms < self.last_end.wrapping_sub(OVERLAP_TOLERANCE_MS)
        });
        // 3. A resumed half joins the listen it continues.
        if let Some(previous) = &previous {
            if !overlap && continues_listen(previous, self.last_end, event) {
                let last = self.joined.len() - 1;
                self.halves
                    .entry(last)
                    .or_insert_with(|| {
                        vec![(previous.started_at_ms, previous.listened_ms.unwrap_or(0))]
                    })
                    .push((event.started_at_ms, event.listened_ms.unwrap_or(0)));
                self.joined[last] = Arc::new(join(previous, event));
                if event.started_at_ms.saturating_sub(self.last_end) > SESSION_GAP_MS {
                    self.broken_inside = true;
                }
                self.last_end = event
                    .started_at_ms
                    .wrapping_add(event.listened_ms.unwrap_or(0));
                self.ends[last] = self.last_end;
                return;
            }
        }
        let position = self.joined.len();
        if previous.is_some() {
            // 4. The previous listen is final now: its end, capped at this start, cuts sessions.
            let previous_end = self.ends[position - 1].min(event.started_at_ms);
            if overlap
                || self.broken_inside
                || event.started_at_ms.wrapping_sub(previous_end) > SESSION_GAP_MS
            {
                self.session = self.session.wrapping_add(1);
            }
        }
        self.broken_inside = false;
        self.joined.push(Arc::clone(event));
        self.breaks.push(overlap);
        self.session_ids.push(self.session);
        self.last_end = event
            .started_at_ms
            .wrapping_add(event.effective_listened_ms().max(0));
        self.ends.push(self.last_end);
    }
}

/// `ListeningNormalization.normalize` without a cancellation check.
pub fn normalize(events: &[Arc<ListenEvent>], now_ms: i64) -> NormalizedHistory {
    normalize_with(events, now_ms, &mut || Ok(())).unwrap_or_default()
}

/// `ListeningNormalization.normalize`: [cancellation_check] is asked first and every 1,024 events.
pub fn normalize_with(
    events: &[Arc<ListenEvent>],
    now_ms: i64,
    cancellation_check: CancellationCheck<'_>,
) -> Result<NormalizedHistory, Cancelled> {
    cancellation_check()?;
    // Out-of-range timestamps are excluded everywhere; a stable sort keeps the store's order among
    // equal starts.
    let in_window = |start: i64| (0..=now_ms).contains(&start);
    let mut in_range = true;
    let mut ordered = true;
    for (position, event) in events.iter().enumerate() {
        let start = event.started_at_ms;
        if !in_window(start) {
            in_range = false;
        }
        if position > 0 && start < events[position - 1].started_at_ms {
            ordered = false;
        }
    }
    let input: Cow<'_, [Arc<ListenEvent>]> = if in_range && ordered {
        Cow::Borrowed(events)
    } else {
        let mut copy: Vec<Arc<ListenEvent>> = if in_range {
            events.to_vec()
        } else {
            events
                .iter()
                .filter(|e| in_window(e.started_at_ms))
                .cloned()
                .collect()
        };
        copy.sort_by_key(|e| e.started_at_ms);
        Cow::Owned(copy)
    };
    if input.is_empty() {
        return Ok(NormalizedHistory::default());
    }

    let mut state = Normalizer {
        joined: Vec::with_capacity(input.len()),
        breaks: Vec::with_capacity(input.len()),
        ends: Vec::with_capacity(input.len()),
        session_ids: Vec::with_capacity(input.len()),
        halves: HashMap::new(),
        session: 0,
        last_end: i64::MIN,
        broken_inside: false,
    };
    // 1. Exact duplicates by (track, start): keep the copy that knows its origin, else the first.
    let mut index = 0;
    while index < input.len() {
        if index & CANCELLATION_CHECK_MASK == 0 {
            cancellation_check()?;
        }
        let start = input[index].started_at_ms;
        let mut end = index + 1;
        while end < input.len() && input[end].started_at_ms == start {
            end += 1;
        }
        if end - index == 1 {
            state.accept(&input[index]);
        } else {
            let group = &input[index..end];
            let mut seen: HashSet<&TrackId> = HashSet::new();
            for (position, event) in group.iter().enumerate() {
                if !seen.insert(&event.track_id) {
                    continue;
                }
                let with_origin = group[position..]
                    .iter()
                    .find(|it| it.track_id == event.track_id && it.origin.is_some());
                state.accept(with_origin.unwrap_or(event));
            }
        }
        index = end;
    }
    let log_start_ms = Some(log_start_of(&state.joined));
    Ok(NormalizedHistory {
        events: state.joined,
        session_ids: state.session_ids,
        breaks_before: state.breaks,
        log_start_ms,
        halves: state.halves,
    })
}

/// [events] in log order with every resumed half folded into the listen it continues. A joined
/// listen starts as late as its time heard allows, so that it ends where the resumed half ended.
pub fn join_resumed(events: &[Arc<ListenEvent>]) -> Vec<Arc<ListenEvent>> {
    let mut joined: Option<Vec<Arc<ListenEvent>>> = None;
    let mut previous: Option<Arc<ListenEvent>> = None;
    let mut previous_end = i64::MIN;
    for (position, event) in events.iter().enumerate() {
        match &previous {
            Some(last) if resumes(last, previous_end, event) => {
                let out = joined.get_or_insert_with(|| {
                    let mut out = Vec::with_capacity(events.len());
                    out.extend_from_slice(&events[..position]);
                    out
                });
                let heard_before = last.listened_ms.unwrap_or(0);
                let mut whole = join(last, event);
                whole.started_at_ms = event
                    .started_at_ms
                    .wrapping_sub(heard_before)
                    .max(last.started_at_ms);
                let whole = Arc::new(whole);
                let tail = out.len() - 1;
                out[tail] = Arc::clone(&whole);
                previous = Some(whole);
                previous_end = resumed_end(event);
            }
            _ => {
                if let Some(out) = joined.as_mut() {
                    out.push(Arc::clone(event));
                }
                previous = Some(Arc::clone(event));
                previous_end = listen_end(event);
            }
        }
    }
    joined.unwrap_or_else(|| events.to_vec())
}

/// Where a listen that stands alone ended.
pub fn listen_end(event: &ListenEvent) -> i64 {
    event
        .started_at_ms
        .wrapping_add(event.effective_listened_ms().max(0))
}

/// Where a listen ended once [resumed] was folded into it.
pub fn resumed_end(resumed: &ListenEvent) -> i64 {
    resumed
        .started_at_ms
        .wrapping_add(resumed.listened_ms.unwrap_or(0))
}

/// Whether [event] is the resumed half of [previous], the line before it, which ended at
/// [previous_end].
pub fn resumes(previous: &ListenEvent, previous_end: i64, event: &ListenEvent) -> bool {
    event.started_at_ms >= previous_end.wrapping_sub(OVERLAP_TOLERANCE_MS)
        && continues_listen(previous, previous_end, event)
}

fn continues_listen(previous: &ListenEvent, previous_end: i64, event: &ListenEvent) -> bool {
    let Some(origin) = &event.origin else {
        return false;
    };
    if origin.start.is_some() || event.track_id != previous.track_id {
        return false;
    }
    let Some(listened) = event.listened_ms else {
        return false;
    };
    if previous.listened_ms.is_none() {
        return false;
    }
    if event.started_at_ms.wrapping_sub(previous_end) > RESUME_WINDOW_MS {
        return false;
    }
    event.played_ms.wrapping_sub(listened)
        >= previous.played_ms.wrapping_sub(RESUME_POSITION_SLACK_MS)
}

/// The two halves of one playback as one listen.
pub fn join(first: &ListenEvent, resumed: &ListenEvent) -> ListenEvent {
    let listened = saturating_duration_add(
        first.listened_ms.unwrap_or(0),
        resumed.listened_ms.unwrap_or(0),
    );
    let completed = first.completed || resumed.completed;
    let played_ms = first.played_ms.max(resumed.played_ms);
    ListenEvent {
        played_ms,
        track_duration_ms: first.track_duration_ms.or(resumed.track_duration_ms),
        completed,
        skipped: !completed && listened < SKIP_THRESHOLD_MS,
        listened_ms: Some(listened),
        // The listener left where the resumed half ended, however far the first one had come.
        left_at_ms: Some(resumed.leaving_position_ms()).filter(|at| *at < played_ms),
        ..first.clone()
    }
}

/// The key the library's Artists page groups an artist's spellings by; empty means unknown.
pub fn listening_artist_key(artist: Option<&str>) -> String {
    name_key(artist).unwrap_or_default()
}

/// The artists a track is credited to when the caller has no artist list to split its credit with:
/// the tags' ARTISTS list when read, else the display credit split only at semicolons.
pub fn listening_credits(track: &TrackDescriptor) -> Vec<String> {
    if !track.artists.is_empty() {
        return track.artists.clone();
    }
    let Some(artist) = &track.artist else {
        return Vec::new();
    };
    let split: Vec<String> = artist
        .split(';')
        .map(|part| kotlin::trim(part).to_owned())
        .filter(|part| !part.is_empty())
        .collect();
    if split.is_empty() {
        vec![artist.clone()]
    } else {
        split
    }
}
