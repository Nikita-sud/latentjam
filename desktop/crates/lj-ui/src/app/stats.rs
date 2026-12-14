// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Statistics page's numbers, worked out off the window's thread from the listening log
//! with lj-history's own summaries (the phone's `ListeningOverviews`, `ListeningInsights`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use lj_history::insights::{self, HabitInsights, InsightsOptions, PeriodInsights};
use lj_history::overview::{self, ListeningOverview, OverviewOptions};
use lj_history::types::{ListenEvent, TrackDescriptor, TrackId};
use lj_history::LocalTimePoint;

pub const DAY_MS: i64 = 86_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Period {
    Week,
    #[default]
    Month,
    All,
}

impl Period {
    pub fn days(self) -> Option<i32> {
        match self {
            Period::Week => Some(7),
            Period::Month => Some(30),
            Period::All => None,
        }
    }
}

/// What the page shows.
#[derive(Clone, Debug)]
pub struct StatsData {
    pub period: Period,
    pub overview: ListeningOverview,
    pub period_insights: PeriodInsights,
    pub habits: HabitInsights,
    /// Title and artist of the tracks the cards name.
    pub names: HashMap<String, (String, String)>,
    /// Days are counted in UTC: the time zone could not be read (always so on Windows for now).
    pub utc: bool,
}

impl StatsData {
    pub fn is_empty(&self) -> bool {
        self.overview.plays == 0 && self.overview.played_ms == 0
    }
}

/// The phone's chart length for All time: from the first day of the log to today, 1..=59 days;
/// 30 with no log.
pub fn all_time_days(today: i64, log_start_day: Option<i64>) -> i32 {
    match log_start_day {
        Some(start) => (today - start + 1).clamp(1, 59) as i32,
        None => 30,
    }
}

/// The library as the statistics read it.
pub fn catalog(core: &[lj_core::Track]) -> HashMap<TrackId, TrackDescriptor> {
    core.iter()
        .map(|t| {
            let id = TrackId::new(&t.id.0);
            let mut d = TrackDescriptor::new(id.clone());
            d.title = Some(t.title.clone());
            let artist = t.artist_line();
            d.artist = (!artist.is_empty()).then_some(artist);
            d.album = t.album.clone();
            d.album_artist = t.album_artist.clone();
            d.genre = t.genre.clone();
            d.year = t.year;
            d.artists = t.artists.clone();
            d.track_number = t.track_number.map(|n| n as i32);
            (id, d)
        })
        .collect()
}

/// Works the page out. `offset_of` gives the local offset of an instant (ms).
pub fn compute(
    events: &[Arc<ListenEvent>],
    catalog: &HashMap<TrackId, TrackDescriptor>,
    period: Period,
    now_ms: i64,
    offset_of: &dyn Fn(i64) -> i64,
    utc: bool,
) -> StatsData {
    let tp = |ms: i64| LocalTimePoint::at(ms, offset_of(ms));
    let today = tp(now_ms).epoch_day;
    let normalized = lj_history::normalize(events, now_ms);
    let log_start_day = normalized
        .events
        .first()
        .map(|e| tp(e.started_at_ms).epoch_day);
    let since = period.days().map(|d| now_ms - i64::from(d) * DAY_MS);
    let in_library = |id: &TrackId| catalog.contains_key(id);
    let artist_of =
        |id: &TrackId| -> Option<String> { catalog.get(id).and_then(|d| d.artist.clone()) };
    let mut o = OverviewOptions::new(&tp);
    o.include_track = &in_library;
    o.chart_days = period
        .days()
        .unwrap_or_else(|| all_time_days(today, log_start_day));
    let overview = overview::summarize(&normalized.events, &artist_of, since, now_ms, &o);
    let io = InsightsOptions::new(&tp);
    let period_insights = insights::period(&normalized, catalog, since, now_ms, &io);
    let habits = insights::habits(&normalized, catalog, catalog.len() as i32, now_ms, &io);
    let mut names = HashMap::new();
    let mut name = |id: &TrackId| {
        if let Some(d) = catalog.get(id) {
            names.insert(
                id.as_str().to_string(),
                (
                    d.title.clone().unwrap_or_default(),
                    d.artist.clone().unwrap_or_default(),
                ),
            );
        }
    };
    for t in &overview.top_tracks {
        name(&t.track_id);
    }
    for r in &habits.on_repeat {
        if let insights::RepeatRow::Track { track_id, .. } = r {
            name(track_id);
        }
    }
    StatsData {
        period,
        overview,
        period_insights,
        habits,
        names,
        utc,
    }
}

/// Reads the log and works the page out.
pub fn load(data: &Path, core: &[lj_core::Track], period: Period) -> Result<StatsData, String> {
    let history =
        lj_history::ListeningHistory::new(lj_history::files::FileHistoryStore::in_directory(data));
    let events = history.all_events().map_err(|e| e.to_string())?;
    let zone = lj_platform::LocalZone::system();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let cat = catalog(core);
    Ok(compute(
        &events,
        &cat,
        period,
        now,
        &|ms| zone.offset_ms(ms),
        zone.is_fallback(),
    ))
}

/// Shares of the day's parts in listening time: night 0–6, morning 6–12, afternoon 12–18,
/// evening 18–24 (the phone's buckets), in percent rounded to whole numbers.
pub fn day_parts(by_hour: &[i64]) -> [u32; 4] {
    let total: i64 = by_hour.iter().sum();
    if total <= 0 {
        return [0; 4];
    }
    let mut out = [0u32; 4];
    for (i, part) in out.iter_mut().enumerate() {
        let sum: i64 = by_hour.iter().skip(i * 6).take(6).sum();
        *part = ((sum as f64 / total as f64) * 100.0).round() as u32;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(id: &str, start: i64, played: i64, completed: bool, skipped: bool) -> Arc<ListenEvent> {
        Arc::new(ListenEvent {
            track_id: TrackId::new(id),
            started_at_ms: start,
            played_ms: played,
            track_duration_ms: Some(200_000),
            completed,
            skipped,
            shuffle_mode: Some(Arc::from("OFF")),
            listened_ms: Some(played),
            origin: None,
        })
    }

    #[test]
    fn a_period_counts_its_listens_and_empty_says_so() {
        let now = 1_800_000_000_000;
        let mut cat = HashMap::new();
        let mut d = TrackDescriptor::new(TrackId::new("a"));
        d.title = Some("Clocks".into());
        d.artist = Some("Coldplay".into());
        cat.insert(TrackId::new("a"), d);
        let events = vec![
            ev("a", now - 3 * DAY_MS, 200_000, true, false),
            ev("a", now - 2 * DAY_MS, 200_000, true, false),
            ev("a", now - 40 * DAY_MS, 200_000, true, false),
        ];
        let week = compute(&events, &cat, Period::Week, now, &|_| 0, true);
        assert_eq!(week.overview.plays, 2);
        assert!(!week.is_empty());
        assert_eq!(week.overview.daily_listening.len(), 7);
        let all = compute(&events, &cat, Period::All, now, &|_| 0, true);
        assert_eq!(all.overview.plays, 3);
        assert_eq!(all.overview.daily_listening.len(), 41);
        assert_eq!(all.names.get("a").unwrap().0, "Clocks");
        let none = compute(&[], &cat, Period::Month, now, &|_| 0, false);
        assert!(none.is_empty());
    }

    #[test]
    fn all_time_chart_length_is_the_phones() {
        assert_eq!(all_time_days(100, Some(100)), 1);
        assert_eq!(all_time_days(100, Some(90)), 11);
        assert_eq!(all_time_days(100, Some(0)), 59);
        assert_eq!(all_time_days(100, None), 30);
    }

    #[test]
    fn day_parts_add_up() {
        let mut h = vec![0i64; 24];
        h[2] = 10;
        h[19] = 30;
        assert_eq!(day_parts(&h), [25, 0, 0, 75]);
        assert_eq!(day_parts(&[0; 24]), [0; 4]);
    }
}
