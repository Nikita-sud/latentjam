// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Statistics page's numbers, worked out off the window's thread from the listening log
//! with lj-history's own summaries (the phone's `ListeningOverviews`, `ListeningInsights`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use lj_history::insights::{
    self, HabitInsights, InsightsOptions, PeriodInsights, PersonalLink, PersonalLinks,
    StatsPlaylist,
};
use lj_history::overview::{self, ListeningOverview, OverviewOptions};
use lj_history::types::{ListenEvent, TrackDescriptor, TrackId};
use lj_history::LocalTimePoint;
use lj_library::AutoPlaylistKind;
use lj_smart::personal::model::PersonalModel;
use lj_smart_service::SmartService;
use lj_tags::{artist_credits, genre_tags};

use super::library::Lib;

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
    /// When it was worked out, and that day.
    pub now_ms: i64,
    pub today: i64,
    /// The day the longest session began.
    pub longest_session_day: Option<i64>,
}

impl StatsData {
    /// Nothing was ever listened to; a quiet period alone is not that.
    pub fn is_empty(&self) -> bool {
        self.habits.log_start_ms.is_none()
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
pub fn catalog(lib: &Lib) -> HashMap<TrackId, TrackDescriptor> {
    // Song by song beside the catalog's own rows: a folder shown as an album gives its songs one.
    (lib.core.iter().enumerate())
        .map(|(i, t)| {
            let id = TrackId::new(&t.id.0);
            let mut d = TrackDescriptor::new(id.clone());
            d.title = Some(t.title.clone());
            let artist = t.credit_line();
            d.artist = (!artist.is_empty()).then_some(artist);
            d.album = lib.album(i).map(str::to_string);
            d.album_artist = t.album_artist.clone();
            d.genre = t.genre.clone();
            d.year = t.year;
            d.original_year = t.original_year;
            d.artists = (lib.tracks.get(i)).map_or_else(Vec::new, |t| t.artists.clone());
            d.track_number = t.track_number.map(|n| n as i32);
            (id, d)
        })
        .collect()
}

/// The playlists the log attributes plays to, by the ids it names them with (`loadStatsPlaylists`).
/// The automatic ones other than the favourites change with every listen: they have no members.
pub fn stats_playlists(own: &[lj_library::Playlist], favourites: &[String]) -> Vec<StatsPlaylist> {
    let set = |ids: &[String]| ids.iter().map(TrackId::new).collect();
    own.iter()
        .map(|p| StatsPlaylist {
            id: format!("playlist:{}", p.id),
            members: Some(set(&p.track_ids)),
        })
        .chain(AutoPlaylistKind::ALL.into_iter().map(|kind| StatsPlaylist {
            id: format!("auto:{}", kind.name()),
            members: (kind == AutoPlaylistKind::Favorites).then(|| set(favourites)),
        }))
        .collect()
}

/// SMART's habits as the statistics read them.
struct Links(Arc<PersonalModel>);

impl PersonalLinks for Links {
    fn is_empty(&self) -> bool {
        self.0.song_count() == 0
    }
    fn song_of(&self, id: &TrackId) -> i32 {
        self.0.song_of(id)
    }
    fn strong_links(&self) -> Vec<PersonalLink> {
        let own = self.0.strong_links();
        own.into_iter()
            .map(|l| PersonalLink {
                from: l.from,
                to: l.to,
                sessions: l.sessions,
                smart_placed: l.smart_placed,
            })
            .collect()
    }
}

/// What the page reads beside the log and the library.
#[derive(Default)]
pub struct Extras<'a> {
    pub playlists: &'a [StatsPlaylist],
    pub personal: Option<&'a dyn PersonalLinks>,
    /// The album each track is filed under on the Albums page.
    pub album_keys: HashMap<String, String>,
}

/// Works the page out. `offset_of` gives the local offset of an instant (ms).
pub fn compute(
    events: &[Arc<ListenEvent>],
    catalog: &HashMap<TrackId, TrackDescriptor>,
    period: Period,
    now_ms: i64,
    offset_of: &dyn Fn(i64) -> i64,
    utc: bool,
    extras: &Extras<'_>,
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
    // As the Artists and Genres pages list them: a collaboration counts for each artist, a track
    // tagged "Rock; Pop" for both genres.
    let artists_of =
        |d: &TrackDescriptor| artist_credits::of(&d.artists, d.artist.as_deref(), None);
    let genres_of = |d: &TrackDescriptor| genre_tags::split(d.genre.as_deref());
    let album_of = |d: &TrackDescriptor| extras.album_keys.get(d.id.as_str()).cloned();
    let mut io = InsightsOptions::new(&tp);
    io.playlists = extras.playlists;
    io.personal = extras.personal;
    io.artists_of = &artists_of;
    io.genres_of = Some(&genres_of);
    io.album_of = &album_of;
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
    let over_time = (habits.slipping_away.iter().map(|t| &t.track_id))
        .chain(habits.year_ago.iter().map(|t| &t.track_id))
        .chain(habits.sequences.iter().flat_map(|q| [&q.from, &q.to]));
    over_time.for_each(&mut name);
    let longest_session_day =
        (period_insights.sessions.as_ref()).map(|session| tp(session.longest_start_ms).epoch_day);
    StatsData {
        period,
        overview,
        period_insights,
        habits,
        names,
        utc,
        now_ms,
        today,
        longest_session_day,
    }
}

/// What [`load`] reads, taken on the window's thread.
pub struct Load {
    pub data: PathBuf,
    pub lib: Arc<Lib>,
    pub smart: Arc<SmartService>,
    pub playlists: Vec<StatsPlaylist>,
    pub period: Period,
    pub clock: super::clock::Clock,
}

/// Reads the log and works the page out.
pub fn load(l: &Load) -> Result<StatsData, String> {
    let history = lj_history::ListeningHistory::new(
        lj_history::files::FileHistoryStore::in_directory(&l.data),
    );
    let events = history.all_events().map_err(|e| e.to_string())?;
    let zone = l.clock.zone();
    let personal = l.smart.personal_model().map(Links);
    let extras = Extras {
        playlists: &l.playlists,
        personal: personal.as_ref().map(|p| p as &dyn PersonalLinks),
        album_keys: lj_library::catalog::album_keys(&l.lib.tracks)
            .into_iter()
            .map(|(id, key)| (id.0, key))
            .collect(),
    };
    Ok(compute(
        &events,
        &catalog(&l.lib),
        l.period,
        l.clock.now_ms(),
        &|ms| zone.offset_ms(ms),
        zone.is_fallback(),
        &extras,
    ))
}

impl StatsData {
    /// A song's title and artist as its row shows them.
    pub fn song_name(&self, id: &str) -> (String, String) {
        let (title, artist) = self.names.get(id).cloned().unwrap_or_default();
        match artist.trim().is_empty() {
            true => (title, crate::strings::unknown_artist().to_string()),
            false => (title, artist),
        }
    }
}

/// One bar of "Your rhythm".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChartBar {
    /// The day, month or year, counted from a fixed one: it names the bar.
    pub key: i64,
    pub ago: i64,
    pub plays: i32,
    pub played_ms: i64,
}

/// The chart's bars, a bar a day, a month or a year by the log's length (`ActivityCard`). Days
/// before the log began are not quiet days: they are not drawn.
pub fn chart(d: &StatsData) -> Vec<ChartBar> {
    let p = &d.period_insights;
    if p.activity_scale != insights::ActivityScale::Day {
        let bars = p.activity.iter().map(|b| ChartBar {
            key: i64::from(b.key),
            ago: i64::from(b.ago),
            plays: b.plays,
            played_ms: b.played_ms,
        });
        return bars.collect();
    }
    let days = &d.overview.daily_listening;
    let last = days.last().map_or(d.today, |x| x.epoch_day);
    let bars = days.iter().map(|x| ChartBar {
        key: x.epoch_day,
        ago: last - x.epoch_day,
        plays: x.plays,
        played_ms: x.played_ms,
    });
    let all: Vec<ChartBar> = bars.collect();
    let since = |b: &&ChartBar| p.log_start_day.is_none_or(|start| b.key >= start);
    let logged: Vec<ChartBar> = all.iter().filter(since).copied().collect();
    if logged.is_empty() {
        all.last().copied().into_iter().collect()
    } else {
        logged
    }
}

/// A share as a whole percent.
pub fn percent_of(share: f32) -> u32 {
    (share.clamp(0.0, 1.0) * 100.0).round() as u32
}

/// `parts` as whole percents of their sum that add up to 100 (`wholePercents`): each is rounded
/// down, and the points left over go to the parts that lost the most, the larger part first on a
/// tie. All zeros when there is nothing to share.
pub fn whole_percents(parts: &[i64]) -> Vec<u32> {
    // Wider than the parts: a damaged history's times may be as long as an i64 holds.
    let total: i128 = parts.iter().map(|p| i128::from((*p).max(0))).sum();
    if total <= 0 {
        return vec![0; parts.len()];
    }
    let exact: Vec<f64> = (parts.iter())
        .map(|p| (*p).max(0) as f64 * 100.0 / total as f64)
        .collect();
    let mut out: Vec<u32> = exact.iter().map(|e| *e as u32).collect();
    let mut order: Vec<usize> = (0..parts.len()).collect();
    let lost = |i: usize| exact[i] - exact[i].trunc();
    order.sort_by(|&a, &b| (lost(b).total_cmp(&lost(a))).then(exact[b].total_cmp(&exact[a])));
    // Rounded down, the parts leave less than a point each.
    let left = 100u32.saturating_sub(out.iter().sum()) as usize;
    for i in order.iter().take(left) {
        out[*i] += 1;
    }
    out
}

/// The finished, partly heard and skipped shares of all starts, adding up to 100
/// (`listeningShares`): when finished and skipped both round up, the skipped share gives the
/// point back.
pub fn listening_shares(finished: f32, skipped: f32) -> [u32; 3] {
    let finished = percent_of(finished);
    let skipped = percent_of(skipped).min(100 - finished);
    [finished, 100 - finished - skipped, skipped]
}

/// The five most played decades in the order of the years, each with its share of the plays of
/// all of them (`decadeShares`).
pub fn decade_shares(decades: &[insights::DecadePlays]) -> Vec<(i32, u32)> {
    let plays: Vec<i64> = decades.iter().map(|d| i64::from(d.plays)).collect();
    let percents = whole_percents(&plays);
    let mut order: Vec<usize> = (0..decades.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(decades[i].plays));
    order.truncate(5);
    order.sort_by_key(|&i| decades[i].decade);
    (order.into_iter())
        .map(|i| (decades[i].decade, percents[i]))
        .collect()
}

/// Shares of the day's parts in listening time: night 0–6, morning 6–12, afternoon 12–18,
/// evening 18–24 (the phone's buckets), in whole percents that add up to 100.
pub fn day_parts(by_hour: &[i64]) -> [u32; 4] {
    let part = |i: usize| {
        (by_hour.iter().skip(i * 6).take(6)).fold(0i64, |sum, ms| sum.saturating_add(*ms))
    };
    let percents = whole_percents(&[part(0), part(1), part(2), part(3)]);
    [percents[0], percents[1], percents[2], percents[3]]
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
        let none_else = Extras::default();
        let week = compute(&events, &cat, Period::Week, now, &|_| 0, true, &none_else);
        assert_eq!(week.overview.plays, 2);
        assert!(!week.is_empty());
        assert_eq!(week.overview.daily_listening.len(), 7);
        let all = compute(&events, &cat, Period::All, now, &|_| 0, true, &none_else);
        assert_eq!(all.overview.plays, 3);
        assert_eq!(all.overview.daily_listening.len(), 41);
        assert_eq!(all.names.get("a").unwrap().0, "Clocks");
        let none = compute(&[], &cat, Period::Month, now, &|_| 0, false, &none_else);
        assert!(none.is_empty());
        // The chart starts with the log, not 30 days back; a quiet period is not an empty log.
        let young = [ev("a", now - 3 * DAY_MS, 200_000, true, false)];
        let month = compute(&young, &cat, Period::Month, now, &|_| 0, true, &none_else);
        assert_eq!(month.overview.daily_listening.len(), 30);
        let days = chart(&month);
        assert_eq!(days.len(), 4);
        assert_eq!((days[0].ago, days[0].plays, days[3].ago), (3, 1, 0));
        let old = [ev("a", now - 900 * DAY_MS, 200_000, true, false)];
        let quiet = compute(&old, &cat, Period::Week, now, &|_| 0, true, &none_else);
        assert!(!quiet.is_empty() && quiet.overview.plays == 0);
        // Over two years: a bar a year.
        let years = compute(&old, &cat, Period::All, now, &|_| 0, true, &none_else);
        assert_eq!(
            years.period_insights.activity_scale,
            insights::ActivityScale::Year
        );
        assert_eq!(chart(&years).last().unwrap().ago, 0);
    }

    #[test]
    fn a_song_without_an_artist_says_so() {
        let now = 1_800_000_000_000;
        let mut d = TrackDescriptor::new(TrackId::new("a"));
        d.title = Some("Tune".into());
        let cat = HashMap::from([(TrackId::new("a"), d)]);
        let events = [ev("a", now - 5_000_000, 200_000, true, false)];
        let extras = Extras::default();
        let s = compute(&events, &cat, Period::Week, now, &|_| 0, true, &extras);
        let unknown = crate::strings::unknown_artist().to_string();
        assert_eq!(s.song_name("a"), ("Tune".to_string(), unknown));
    }

    #[test]
    fn genres_and_artists_split_as_their_pages_and_playlists_count_their_plays() {
        let now = 1_800_000_000_000;
        let mut d = TrackDescriptor::new(TrackId::new("a"));
        d.genre = Some("Rock; Pop".into());
        d.artists = vec!["Sting".into(), "Shaggy".into()];
        d.artist = Some("Sting, Shaggy".into());
        let cat = HashMap::from([(TrackId::new("a"), d)]);
        let events: Vec<_> = (0..6)
            .map(|i| {
                let mut e = (*ev("a", now - i * DAY_MS - 5_000_000, 200_000, true, false)).clone();
                e.origin = Some(lj_history::types::ListenOrigin {
                    parent_id: Some("playlist:7".into()),
                    ..Default::default()
                });
                Arc::new(e)
            })
            .collect();
        let own = lj_library::Playlist::new("7", "Mine", vec!["a".into()]);
        let playlists = stats_playlists(&[own], &["b".into()]);
        assert_eq!(playlists.len(), 5);
        assert_eq!(playlists[1].id, "auto:FAVORITES");
        assert!(playlists[1].members.is_some() && playlists[2].members.is_none());
        let extras = Extras {
            playlists: &playlists,
            ..Extras::default()
        };
        let d = compute(&events, &cat, Period::Month, now, &|_| 0, true, &extras);
        let names = |rows: &[insights::RankedName]| -> Vec<String> {
            rows.iter().map(|r| r.name.clone()).collect()
        };
        let p = &d.period_insights;
        assert_eq!(names(p.top_genres.as_ref().unwrap()), ["Rock", "Pop"]);
        assert_eq!(names(&p.top_artists), ["Sting", "Shaggy"]);
        assert_eq!(names(p.top_playlists.as_ref().unwrap()), ["playlist:7"]);
        assert!(matches!(
            d.habits.on_repeat.as_slice(),
            [insights::RepeatRow::Playlist { playlist_id, .. }] if playlist_id == "playlist:7"
        ));
    }

    #[test]
    fn percents_add_up_to_a_hundred() {
        assert_eq!(whole_percents(&[1, 1, 1]), [34, 33, 33]);
        assert_eq!(whole_percents(&[125, 875]), [12, 88]);
        assert_eq!(whole_percents(&[0, 0]), [0, 0]);
        assert!(whole_percents(&[]).is_empty());
        assert_eq!(listening_shares(0.125, 0.875), [13, 0, 87]);
        assert_eq!(listening_shares(0.5, 0.2), [50, 30, 20]);
        let d = |decade, plays| insights::DecadePlays { decade, plays };
        let shown = decade_shares(&[
            d(1950, 1),
            d(1960, 9),
            d(1970, 10),
            d(1980, 20),
            d(1990, 30),
            d(2000, 30),
        ]);
        assert_eq!(
            shown,
            [(1960, 9), (1970, 10), (1980, 20), (1990, 30), (2000, 30)]
        );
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

    #[test]
    fn absurd_times_still_share_a_hundred() {
        const MAX: i64 = i64::MAX;
        assert_eq!(whole_percents(&[MAX, MAX]), [50, 50]);
        assert_eq!(
            whole_percents(&[MAX, 1, MAX, MAX, MAX]),
            [25, 0, 25, 25, 25]
        );
        assert_eq!(whole_percents(&[MAX, i64::MIN]), [100, 0]);
        assert_eq!(day_parts(&[MAX; 24]), [25; 4]);
        // As a damaged history or a backup brings them.
        let now = 1_800_000_000_000;
        let events: Vec<_> = (0..12)
            .map(|i| ev("a", now - i * DAY_MS / 4, MAX, true, false))
            .collect();
        let none_else = Extras::default();
        let d = compute(
            &events,
            &HashMap::from([(TrackId::new("a"), TrackDescriptor::new(TrackId::new("a")))]),
            Period::Week,
            now,
            &|_| 0,
            true,
            &none_else,
        );
        let parts = day_parts(&d.period_insights.listened_ms_by_hour);
        assert_eq!(parts.iter().sum::<u32>(), 100);
        let sessions = d.period_insights.sessions.unwrap();
        assert_eq!(sessions.longest_listened_ms, MAX);
        assert_eq!(sessions.median_listened_ms, MAX);
    }
}
