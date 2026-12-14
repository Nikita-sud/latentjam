// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The statistics page's period overview (port of `ListeningOverview.kt`). Pure and
//! clock-injected: every figure is reproducible from a log snapshot.

use std::collections::HashSet;
use std::sync::Arc;

use crate::kotlin;
use crate::linked::LinkedMap;
use crate::time::LocalTimePoint;
use crate::types::{saturating_duration_add, CancellationCheck, Cancelled, ListenEvent, TrackId};

const TOP_LIMIT: usize = 10;
const CANCELLATION_CHECK_MASK: usize = 1023;
const MAX_CHART_DAYS: i32 = 60;

/// One track's listening weight inside an overview period.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackListening {
    pub track_id: TrackId,
    pub plays: i32,
    pub played_ms: i64,
}

/// One artist's listening weight inside an overview period.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtistListening {
    pub artist: String,
    pub plays: i32,
    pub played_ms: i64,
}

/// Listening totals for the rolling window immediately before the selected period.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListeningPeriodTotals {
    pub plays: i32,
    pub played_ms: i64,
}

/// One local calendar day's listening, including an explicit zero on quiet days.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DailyListening {
    pub epoch_day: i64,
    pub plays: i32,
    pub played_ms: i64,
}

/// Everything the statistics page states about a period (`ListeningOverview`). Plays count only
/// listens that were not skipped; listening time, streaks, distinct and new tracks include skipped
/// starts; the completion and skip rates are shares of all starts.
#[derive(Clone, Debug, PartialEq)]
pub struct ListeningOverview {
    pub plays: i32,
    pub played_ms: i64,
    pub distinct_tracks: i32,
    pub completion_rate: f32,
    pub skip_rate: f32,
    pub plays_by_hour: Vec<i32>,
    pub current_streak_days: i32,
    pub longest_streak_days: i32,
    pub top_tracks: Vec<TrackListening>,
    pub top_artists: Vec<ArtistListening>,
    pub active_days: i32,
    pub distinct_artists: i32,
    pub new_tracks: i32,
    pub repeat_plays: i32,
    pub library_tracks_heard: i32,
    pub daily_listening: Vec<DailyListening>,
    pub smart_plays: i32,
    pub previous_period: Option<ListeningPeriodTotals>,
}

/// The optional arguments of `ListeningOverviews.summarize`, with its defaults.
pub struct OverviewOptions<'a> {
    /// The calendar mapping (the phone's `localTimePoint`).
    pub time_point_of: &'a dyn Fn(i64) -> LocalTimePoint,
    /// Whether a track is still in the library (default: all are).
    pub include_track: &'a dyn Fn(&TrackId) -> bool,
    /// Calendar dates shown, clamped to 1..60, ending today (default 30).
    pub chart_days: i32,
}

impl<'a> OverviewOptions<'a> {
    pub fn new(time_point_of: &'a dyn Fn(i64) -> LocalTimePoint) -> Self {
        OverviewOptions {
            time_point_of,
            include_track: &|_| true,
            chart_days: 30,
        }
    }
}

#[derive(Default)]
struct ListeningTotal {
    plays: i32,
    played_ms: i64,
}

impl ListeningTotal {
    fn add(&mut self, plays: i32, played_ms: i64) {
        self.plays = self.plays.wrapping_add(plays);
        self.played_ms = saturating_duration_add(self.played_ms, played_ms);
    }
}

/// `ListeningOverviews.summarize` without a cancellation check.
pub fn summarize(
    events: &[Arc<ListenEvent>],
    artist_of: &dyn Fn(&TrackId) -> Option<String>,
    since_ms: Option<i64>,
    now_ms: i64,
    options: &OverviewOptions<'_>,
) -> ListeningOverview {
    match summarize_with(events, artist_of, since_ms, now_ms, options, &mut || Ok(())) {
        Ok(overview) => overview,
        Err(Cancelled) => unreachable!("the check never cancels"),
    }
}

/// `ListeningOverviews.summarize`. [since_ms] is the inclusive lower bound on the start; none means
/// the whole log.
pub fn summarize_with(
    events: &[Arc<ListenEvent>],
    artist_of: &dyn Fn(&TrackId) -> Option<String>,
    since_ms: Option<i64>,
    now_ms: i64,
    options: &OverviewOptions<'_>,
    cancellation_check: CancellationCheck<'_>,
) -> Result<ListeningOverview, Cancelled> {
    cancellation_check()?;
    let time_point_of = options.time_point_of;
    let today = time_point_of(now_ms.max(0)).epoch_day;
    let chart_count = options.chart_days.clamp(1, MAX_CHART_DAYS);
    let first_chart_day = today.wrapping_sub(i64::from(chart_count - 1));
    let mut daily_plays = vec![0i32; chart_count as usize];
    let mut daily_played_ms = vec![0i64; chart_count as usize];
    let period_start = since_ms.map(|s| s.max(0));
    // The previous window is [previous_start, period_start); the current one includes its start.
    let previous_start = period_start
        .filter(|start| *start <= now_ms)
        .map(|start| start.wrapping_sub(now_ms.wrapping_sub(start)).max(0));
    let mut plays = 0i32;
    let mut starts = 0i32;
    let mut played_ms = 0i64;
    let mut completions = 0i32;
    let mut skips = 0i32;
    let mut smart_plays = 0i32;
    let mut previous_plays = 0i32;
    let mut previous_played_ms = 0i64;
    let mut by_hour = [0i32; 24];
    let mut listening_days: HashSet<i64> = HashSet::new();
    let mut period_days: HashSet<i64> = HashSet::new();
    let mut tracks_before_period: HashSet<&TrackId> = HashSet::new();
    let mut per_track: LinkedMap<TrackId, ListeningTotal> = LinkedMap::new();
    for (index, event) in events.iter().enumerate() {
        if index & CANCELLATION_CHECK_MASK == 0 {
            cancellation_check()?;
        }
        if !(0..=now_ms).contains(&event.started_at_ms) {
            continue;
        }
        let point = time_point_of(event.started_at_ms);
        listening_days.insert(point.epoch_day);
        let duration = event.effective_listened_ms().max(0);
        if let Some(period_start) = period_start {
            if event.started_at_ms < period_start {
                tracks_before_period.insert(&event.track_id);
                if previous_start.is_some_and(|p| event.started_at_ms >= p) {
                    if !event.skipped {
                        previous_plays += 1;
                    }
                    previous_played_ms = saturating_duration_add(previous_played_ms, duration);
                }
                continue;
            }
        }
        starts += 1;
        let play = i32::from(!event.skipped);
        plays += play;
        played_ms = saturating_duration_add(played_ms, duration);
        // Completion wins when a corrupt or legacy event claims both outcomes.
        if event.completed {
            completions += 1;
        } else if event.skipped {
            skips += 1;
        }
        if event.shuffle() == Some("SMART") {
            smart_plays += play;
        }
        period_days.insert(point.epoch_day);
        if (0..=23).contains(&point.hour_of_day) {
            by_hour[point.hour_of_day as usize] += play;
        }
        if (first_chart_day..=today).contains(&point.epoch_day) {
            let day_index = point.epoch_day.wrapping_sub(first_chart_day) as usize;
            daily_plays[day_index] += play;
            daily_played_ms[day_index] =
                saturating_duration_add(daily_played_ms[day_index], duration);
        }
        per_track
            .get_or_insert_with(event.track_id.clone(), ListeningTotal::default)
            .add(play, duration);
    }

    let mut available_tracks: Vec<TrackListening> = Vec::new();
    let mut per_artist: LinkedMap<String, ListeningTotal> = LinkedMap::new();
    let mut known_artists: HashSet<String> = HashSet::new();
    let mut new_tracks = 0i32;
    for (index, (track_id, total)) in per_track.iter().enumerate() {
        if index & CANCELLATION_CHECK_MASK == 0 {
            cancellation_check()?;
        }
        if !tracks_before_period.contains(track_id) {
            new_tracks += 1;
        }
        let artist = artist_of(track_id).filter(|a| !kotlin::is_blank(a));
        if let Some(artist) = &artist {
            known_artists.insert(artist.clone());
        }
        if !(options.include_track)(track_id) {
            continue;
        }
        available_tracks.push(TrackListening {
            track_id: track_id.clone(),
            plays: total.plays,
            played_ms: total.played_ms,
        });
        if let Some(artist) = artist {
            per_artist
                .get_or_insert_with(artist, ListeningTotal::default)
                .add(total.plays, total.played_ms);
        }
    }
    let mut top_tracks: Vec<TrackListening> = available_tracks
        .iter()
        .filter(|t| t.plays > 0)
        .cloned()
        .collect();
    top_tracks.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.played_ms.cmp(&a.played_ms)));
    top_tracks.truncate(TOP_LIMIT);
    let mut top_artists: Vec<ArtistListening> = per_artist
        .iter()
        .map(|(artist, total)| ArtistListening {
            artist: artist.clone(),
            plays: total.plays,
            played_ms: total.played_ms,
        })
        .filter(|a| a.plays > 0)
        .collect();
    top_artists.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.played_ms.cmp(&a.played_ms)));
    top_artists.truncate(TOP_LIMIT);

    cancellation_check()?;
    let (current, longest) = streaks(&listening_days, today, cancellation_check)?;

    let rate = |count: i32| {
        if starts == 0 {
            0.0f32
        } else {
            count as f32 / starts as f32
        }
    };
    Ok(ListeningOverview {
        plays,
        played_ms,
        distinct_tracks: per_track.len() as i32,
        completion_rate: rate(completions),
        skip_rate: rate(skips),
        plays_by_hour: by_hour.to_vec(),
        current_streak_days: current,
        longest_streak_days: longest,
        top_tracks,
        top_artists,
        active_days: period_days.len() as i32,
        distinct_artists: known_artists.len() as i32,
        new_tracks,
        repeat_plays: per_track
            .values()
            .fold(0i32, |sum, t| sum.wrapping_add((t.plays - 1).max(0))),
        library_tracks_heard: available_tracks.len() as i32,
        daily_listening: (0..chart_count as usize)
            .map(|index| DailyListening {
                epoch_day: first_chart_day.wrapping_add(index as i64),
                plays: daily_plays[index],
                played_ms: daily_played_ms[index],
            })
            .collect(),
        smart_plays,
        previous_period: period_start.map(|_| ListeningPeriodTotals {
            plays: previous_plays,
            played_ms: previous_played_ms,
        }),
    })
}

/// A day counts once; the current streak survives an unfinished today.
fn streaks(
    days: &HashSet<i64>,
    today: i64,
    cancellation_check: CancellationCheck<'_>,
) -> Result<(i32, i32), Cancelled> {
    let mut sorted: Vec<i64> = days.iter().copied().collect();
    sorted.sort_unstable();
    let Some(&last) = sorted.last() else {
        return Ok((0, 0));
    };
    let mut longest = 1;
    let mut run = 1;
    for index in 1..sorted.len() {
        if index & CANCELLATION_CHECK_MASK == 0 {
            cancellation_check()?;
        }
        run = if sorted[index] == sorted[index - 1].wrapping_add(1) {
            run + 1
        } else {
            1
        };
        if run > longest {
            longest = run;
        }
    }
    let anchor = if last == today {
        today
    } else if last == today.wrapping_sub(1) {
        today.wrapping_sub(1)
    } else {
        return Ok((0, longest));
    };
    let mut current = 0i32;
    let mut cursor = anchor;
    while days.contains(&cursor) {
        if current as usize & CANCELLATION_CHECK_MASK == 0 {
            cancellation_check()?;
        }
        current += 1;
        cursor = cursor.wrapping_sub(1);
    }
    Ok((current, longest))
}
