// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The statistics page's behavioural facts (port of `ListeningInsights.kt`): "you lately" and "over
//! time" ([habits]) and the period-filtered facts the overview does not state ([period]).
//!
//! Pure and clock-injected. Ties are broken as on the phone: stable sorts over the order the Kotlin
//! code iterated, including the iteration order of two `java.util.HashMap`s (see
//! [kotlin::java_hash_map_order]).

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use lj_library::name_key::name_key;

use crate::kotlin;
use crate::linked::{LinkedMap, LinkedSet};
use crate::normalization::{listening_artist_key, listening_credits, NormalizedHistory};
use crate::time::LocalTimePoint;
use crate::types::{
    saturating_duration_add, CancellationCheck, Cancelled, ListenEvent, ListenStart,
    TrackDescriptor, TrackId,
};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const REPEAT_WINDOW_DAYS: i64 = 28;
const REPEAT_HALF_LIFE_DAYS: f64 = 14.0;
const REPEAT_MIN_PLAYS: i32 = 3;
const REPEAT_MIN_DAYS: i32 = 2;
const REPEAT_ROWS: usize = 5;
const REPEAT_MIN_TRACK_ROWS: usize = 3;
const REPEAT_LOCK_DAYS: i64 = 7;
const SLIPPING_MIN_CHOSEN: i32 = 5;
const SLIPPING_MIN_DAYS: i32 = 3;
const SLIPPING_QUIET_DAYS: i64 = 60;
const SLIPPING_ACTIVE_DAYS: usize = 10;
const SLIPPING_LOCK_DAYS: i64 = 90;
const SLIPPING_ROWS: usize = 5;
const YEAR_DAYS: i64 = 365;
const YEAR_AGO_SPREAD: i64 = 3;
const YEAR_AGO_MIN_PLAYS: i32 = 2;
const YEAR_AGO_ROWS: usize = 3;
const SEQUENCE_ROWS: usize = 3;
const TAG_COVERAGE: f64 = 0.6;
const PLAYLIST_COVERAGE: f64 = 0.2;
const PER_PLAYLIST: i32 = 2;
const TOP_LIMIT: usize = 10;
const STUCK_BURN_IN_DAYS: i64 = 30;
const STUCK_ALL_TIME_DAYS: i64 = 90;
const STUCK_MIN_PLAYS: i32 = 5;
const STUCK_MIN_DAYS: i32 = 3;
const STUCK_ROWS: usize = 3;
const MIN_SESSIONS: usize = 3;
const MONTH_BARS: i32 = 12;
const DAILY_UNDER_DAYS: i64 = 60;
const YEARLY_FROM_DAYS: i64 = 2 * 365;
const CANCELLATION_CHECK_MASK: usize = 1023;
const QUARTER_HOUR_MS: i64 = 15 * 60 * 1000;
const MAX_HOUR_STEPS: i32 = 7 * 24 * 4;

/// Same-artist share is shown only over at least this many picked steps.
pub const MIN_PICK_STEPS: i32 = 30;
/// `PeriodInsights.MIN_NEW_PLAYS_BASE`.
pub const MIN_NEW_PLAYS_BASE: i32 = 20;

/// The library as the statistics read it: a track's descriptor while it is in the library.
pub trait Catalog {
    fn descriptor(&self, id: &TrackId) -> Option<&TrackDescriptor>;
}

impl Catalog for HashMap<TrackId, TrackDescriptor> {
    fn descriptor(&self, id: &TrackId) -> Option<&TrackDescriptor> {
        self.get(id)
    }
}

impl Catalog for LinkedMap<TrackId, TrackDescriptor> {
    fn descriptor(&self, id: &TrackId) -> Option<&TrackDescriptor> {
        self.get(id)
    }
}

/// One strong link of SMART's personal evidence (`PersonalLink`): song indices of the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersonalLink {
    pub from: i32,
    pub to: i32,
    pub sessions: i32,
    pub smart_placed: bool,
}

/// What [habits] reads of SMART's `PersonalModel`; the model itself belongs to the SMART port.
pub trait PersonalLinks {
    fn is_empty(&self) -> bool;
    /// The song index of [id], or -1 when the model does not know it.
    fn song_of(&self, id: &TrackId) -> i32;
    /// The strong links, strongest first.
    fn strong_links(&self) -> Vec<PersonalLink>;
}

/// One row of "on repeat now": a track or a whole playlist (`RepeatRow`).
#[derive(Clone, Debug, PartialEq)]
pub enum RepeatRow {
    Track {
        track_id: TrackId,
        days: i32,
        plays: i32,
        weight: f32,
    },
    Playlist {
        playlist_id: String,
        days: i32,
        plays: i32,
        weight: f32,
    },
}

/// A playlist the log can attribute plays to (`StatsPlaylist`); `members` none when membership
/// changes with every listen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatsPlaylist {
    pub id: String,
    pub members: Option<HashSet<TrackId>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RepeatArtist {
    pub artist: String,
    pub days: i32,
    pub plays: i32,
    pub weight: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlippingTrack {
    pub track_id: TrackId,
    pub chosen_plays: i32,
    pub last_start_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackPlays {
    pub track_id: TrackId,
    pub plays: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackSequence {
    pub from: TrackId,
    pub to: TrackId,
    pub sessions: i32,
    pub smart_placed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecadePlays {
    pub decade: i32,
    pub plays: i32,
}

/// `HabitInsights`.
#[derive(Clone, Debug, PartialEq)]
pub struct HabitInsights {
    pub on_repeat: Vec<RepeatRow>,
    pub on_repeat_artists: Vec<RepeatArtist>,
    pub on_repeat_locked: bool,
    pub current_streak_days: i32,
    pub longest_streak_days: i32,
    pub play_days_last_week: i32,
    pub slipping_away: Vec<SlippingTrack>,
    pub slipping_away_locked: bool,
    pub year_ago: Vec<TrackPlays>,
    pub same_artist_picks: i32,
    pub pick_steps: i32,
    pub sequences: Vec<TrackSequence>,
    pub library_tracks_played: i32,
    pub library_size: i32,
    pub decades: Vec<DecadePlays>,
    pub log_start_ms: Option<i64>,
}

impl HabitInsights {
    pub fn same_artist_shown(&self) -> bool {
        self.pick_steps >= MIN_PICK_STEPS
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityScale {
    Day,
    Month,
    Year,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActivityBucket {
    pub key: i32,
    pub ago: i32,
    pub plays: i32,
    pub played_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankedName {
    pub name: String,
    pub plays: i32,
    pub played_ms: i64,
    pub subtitle: Option<String>,
    pub track_id: Option<TrackId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    pub sessions: i32,
    pub median_listened_ms: i64,
    pub median_plays: i32,
    pub longest_listened_ms: i64,
    pub longest_start_ms: i64,
}

/// `PeriodInsights`.
#[derive(Clone, Debug, PartialEq)]
pub struct PeriodInsights {
    pub played_tracks: i32,
    pub played_artists: i32,
    pub burned_in: bool,
    pub new_plays: i32,
    pub familiar_plays: i32,
    pub new_tracks: i32,
    pub new_artists: i32,
    pub previous_new_share: Option<f32>,
    pub stuck_artists: Vec<RankedName>,
    pub log_days_inside_period: Option<i32>,
    pub log_start_day: Option<i64>,
    pub listened_ms_by_hour: Vec<i64>,
    pub sessions: Option<SessionSummary>,
    pub top_artists: Vec<RankedName>,
    pub top_albums: Option<Vec<RankedName>>,
    pub top_genres: Option<Vec<RankedName>>,
    pub top_playlists: Option<Vec<RankedName>>,
    pub activity_scale: ActivityScale,
    pub activity: Vec<ActivityBucket>,
}

/// The names a track counts under (artists, genres).
pub type NamesOf<'a> = &'a dyn Fn(&TrackDescriptor) -> Vec<String>;
/// The one name a track counts under, if any (album, genre).
pub type NameOf<'a> = &'a dyn Fn(&TrackDescriptor) -> Option<String>;

/// The optional arguments of `habits` and `period`, with the Kotlin defaults.
pub struct InsightsOptions<'a> {
    /// The calendar mapping (the phone's `localTimePoint`).
    pub time_point_of: &'a dyn Fn(i64) -> LocalTimePoint,
    pub playlists: &'a [StatsPlaylist],
    /// SMART's personal evidence over the same log; none shows no strong links.
    pub personal: Option<&'a dyn PersonalLinks>,
    /// The artists a track is credited to (default [listening_credits]).
    pub artists_of: NamesOf<'a>,
    /// The album a track counts under (default [listening_album_key]).
    pub album_of: NameOf<'a>,
    /// The genre a track counts under where [genres_of] is not given (default the tag).
    pub genre_of: NameOf<'a>,
    /// The genres a track counts under, each of them.
    pub genres_of: Option<NamesOf<'a>>,
}

fn default_genre(track: &TrackDescriptor) -> Option<String> {
    track.genre.clone()
}

impl<'a> InsightsOptions<'a> {
    pub fn new(time_point_of: &'a dyn Fn(i64) -> LocalTimePoint) -> Self {
        InsightsOptions {
            time_point_of,
            playlists: &[],
            personal: None,
            artists_of: &listening_credits,
            album_of: &listening_album_key,
            genre_of: &default_genre,
            genres_of: None,
        }
    }
}

/// The default album key: the album's [`name_key`], a NUL, and the album artist's key.
pub fn listening_album_key(descriptor: &TrackDescriptor) -> Option<String> {
    let album = name_key(descriptor.album.as_deref())?;
    let artist = descriptor
        .album_artist
        .as_deref()
        .or(descriptor.artist.as_deref());
    Some(format!("{}\u{0}{}", album, listening_artist_key(artist)))
}

/// `0.5.pow(d / 14.0)` for d in 0..28, correctly rounded (computed at 100 digits), so the weights
/// do not depend on the platform's `pow`. The values equal glibc's `pow`.
const DECAY_BITS: [u64; 28] = [
    0x3ff0000000000000,
    0x3fee744964be278b,
    0x3fecfbb031a741a5,
    0x3feb954806a97df0,
    0x3fea402feeb9c533,
    0x3fe8fb91d2a17639,
    0x3fe7c6a1f29e2ce6,
    0x3fe6a09e667f3bcd,
    0x3fe588cea3f093be,
    0x3fe47e830aa6b53e,
    0x3fe381147622f886,
    0x3fe28fe3d4cafbb7,
    0x3fe1aa59c4115e7e,
    0x3fe0cfe6317120a2,
    0x3fe0000000000000,
    0x3fde744964be278b,
    0x3fdcfbb031a741a5,
    0x3fdb954806a97df1,
    0x3fda402feeb9c532,
    0x3fd8fb91d2a17639,
    0x3fd7c6a1f29e2ce6,
    0x3fd6a09e667f3bcd,
    0x3fd588cea3f093be,
    0x3fd47e830aa6b53e,
    0x3fd381147622f887,
    0x3fd28fe3d4cafbb7,
    0x3fd1aa59c4115e7d,
    0x3fd0cfe6317120a2,
];

/// `decay(daysAgo)`.
pub fn decay(days_ago: i64) -> f64 {
    match usize::try_from(days_ago) {
        Ok(index) if index < DECAY_BITS.len() => f64::from_bits(DECAY_BITS[index]),
        _ => 0.5f64.powf(days_ago as f64 / REPEAT_HALF_LIFE_DAYS),
    }
}

fn median(values: &mut [i64]) -> i64 {
    values.sort_unstable();
    let middle = values.len() / 2;
    if values.len() % 2 == 1 {
        values[middle]
    } else {
        // None is negative, and two of a damaged log may not add up in an i64.
        let (low, high) = (values[middle - 1], values[middle]);
        low + (high - low) / 2
    }
}

/// Current streak survives an unfinished today. [days] are in log order without adjacent repeats.
fn streaks(days: &[i64], today: i64) -> (i32, i32) {
    let Some(&last) = days.last() else {
        return (0, 0);
    };
    let mut longest = 1;
    let mut run = 1;
    for index in 1..days.len() {
        run = if days[index] == days[index - 1].wrapping_add(1) {
            run + 1
        } else {
            1
        };
        if run > longest {
            longest = run;
        }
    }
    if last != today && last != today.wrapping_sub(1) {
        return (0, longest);
    }
    let mut current = 1;
    let mut index = days.len() - 1;
    while index > 0 && days[index - 1] == days[index].wrapping_sub(1) {
        current += 1;
        index -= 1;
    }
    (current, longest)
}

/// Civil year and month (1..=12) of a day counted from 1970-01-01 (H. Hinnant's algorithm), with
/// Kotlin's truncating division.
pub fn civil_year_month(epoch_day: i64) -> (i32, i32) {
    let z = epoch_day.wrapping_add(719_468);
    let era = (if z >= 0 { z } else { z.wrapping_sub(146_096) }) / 146_097;
    let day_of_era = z.wrapping_sub(era.wrapping_mul(146_097));
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let month = (if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    }) as i32;
    let year = year_of_era
        .wrapping_add(era.wrapping_mul(400))
        .wrapping_add(i64::from(month <= 2)) as i32;
    (year, month)
}

fn is_pick(event: &ListenEvent) -> bool {
    !event.skipped && event.origin.as_ref().and_then(|o| o.start) == Some(ListenStart::UserPick)
}

/// A play the listener chose: a pick, a track queued by hand, or a finished play that SMART did
/// not plan and that is not a repeat-one loop.
fn is_chosen(event: &ListenEvent) -> bool {
    let start = event.origin.as_ref().and_then(|o| o.start);
    let plan = event.origin.as_ref().and_then(|o| o.smart_plan_position);
    !event.skipped
        && (is_pick(event)
            || start == Some(ListenStart::Queued)
            || (event.completed
                && plan.is_none()
                && event.shuffle() != Some("SMART")
                && start != Some(ListenStart::Repeat)))
}

#[derive(Clone, Debug)]
struct Credit {
    key: String,
    name: String,
}

/// Per-track counters in flat vectors, indexed through one map (`TrackTable`).
struct TrackTable<'a> {
    catalog: &'a dyn Catalog,
    artists_of: &'a dyn Fn(&TrackDescriptor) -> Vec<String>,
    index: HashMap<TrackId, usize>,
    ids: Vec<TrackId>,
    credits: Vec<Option<Rc<[Credit]>>>,
    plays: Vec<i32>,
    chosen_plays: Vec<i32>,
    chosen_days: Vec<i32>,
    last_chosen_day: Vec<i64>,
    window_plays: Vec<i32>,
    window_days: Vec<i32>,
    last_window_day: Vec<i64>,
    weight: Vec<f64>,
    year_ago_plays: Vec<i32>,
    last_start_ms: Vec<i64>,
}

impl<'a> TrackTable<'a> {
    fn new(
        catalog: &'a dyn Catalog,
        artists_of: &'a dyn Fn(&TrackDescriptor) -> Vec<String>,
    ) -> Self {
        TrackTable {
            catalog,
            artists_of,
            index: HashMap::new(),
            ids: Vec::new(),
            credits: Vec::new(),
            plays: Vec::new(),
            chosen_plays: Vec::new(),
            chosen_days: Vec::new(),
            last_chosen_day: Vec::new(),
            window_plays: Vec::new(),
            window_days: Vec::new(),
            last_window_day: Vec::new(),
            weight: Vec::new(),
            year_ago_plays: Vec::new(),
            last_start_ms: Vec::new(),
        }
    }

    fn len(&self) -> usize {
        self.ids.len()
    }

    fn index_of(&mut self, id: &TrackId) -> usize {
        if let Some(&index) = self.index.get(id) {
            return index;
        }
        let index = self.ids.len();
        self.index.insert(id.clone(), index);
        self.ids.push(id.clone());
        self.credits.push(None);
        self.plays.push(0);
        self.chosen_plays.push(0);
        self.chosen_days.push(0);
        self.last_chosen_day.push(i64::MIN);
        self.window_plays.push(0);
        self.window_days.push(0);
        self.last_window_day.push(i64::MIN);
        self.weight.push(0.0);
        self.year_ago_plays.push(0);
        self.last_start_ms.push(0);
        index
    }

    /// The track's credited artists, each once; empty when it names none or left the library.
    fn credits(&mut self, track: usize) -> Rc<[Credit]> {
        if let Some(credits) = &self.credits[track] {
            return Rc::clone(credits);
        }
        let names = self
            .catalog
            .descriptor(&self.ids[track])
            .map(|d| (self.artists_of)(d))
            .unwrap_or_default();
        let mut seen = HashSet::new();
        let list: Rc<[Credit]> = names
            .iter()
            .filter_map(|name| {
                let key = listening_artist_key(Some(name));
                (!key.is_empty()).then(|| Credit {
                    key,
                    name: kotlin::trim(name).to_owned(),
                })
            })
            .filter(|credit| seen.insert(credit.key.clone()))
            .collect();
        self.credits[track] = Some(Rc::clone(&list));
        list
    }

    fn available(&self, track: usize) -> bool {
        self.catalog.descriptor(&self.ids[track]).is_some()
    }
}

struct ArtistRepeatTotal {
    name: String,
    plays: i32,
    days: i32,
    last_day: i64,
    weight: f64,
}

impl ArtistRepeatTotal {
    fn new(name: String) -> Self {
        ArtistRepeatTotal {
            name,
            plays: 0,
            days: 0,
            last_day: i64::MIN,
            weight: 0.0,
        }
    }

    fn add_day(&mut self, day: i64, today: i64) {
        self.plays += 1;
        if self.last_day != day {
            self.days += 1;
            self.last_day = day;
            self.weight += decay(today.wrapping_sub(day));
        }
    }
}

struct RepeatCandidate {
    weight: f64,
    plays: i32,
    last_start_ms: i64,
    track: Option<usize>,
    playlist: usize,
}

/// Which playlist a play came from (`PlaylistAttribution`).
struct PlaylistAttribution<'a> {
    playlists: &'a [StatsPlaylist],
    index: HashMap<&'a str, usize>,
}

impl<'a> PlaylistAttribution<'a> {
    fn new(playlists: &'a [StatsPlaylist]) -> Self {
        // `associate`: a repeated id maps to its last position.
        let index = playlists
            .iter()
            .enumerate()
            .map(|(position, p)| (p.id.as_str(), position))
            .collect();
        PlaylistAttribution { playlists, index }
    }

    fn of(&self, event: &ListenEvent) -> Option<usize> {
        let origin = event.origin.as_ref()?;
        if origin.smart_plan_position.is_some() {
            return None;
        }
        let position = *self.index.get(origin.parent_id.as_deref()?)?;
        match &self.playlists[position].members {
            Some(members) if !members.contains(&event.track_id) => None,
            _ => Some(position),
        }
    }

    /// The playlist with most of [total] plays of [track] when it has more than half.
    fn carrier(
        &self,
        track: usize,
        total: i32,
        from: &HashMap<(usize, usize), i32>,
    ) -> Option<usize> {
        if total <= 0 || self.playlists.is_empty() {
            return None;
        }
        let mut best: Option<usize> = None;
        let mut best_count = 0i32;
        let mut tie = false;
        for position in 0..self.playlists.len() {
            let Some(&count) = from.get(&(track, position)) else {
                continue;
            };
            if count > best_count {
                best = Some(position);
                best_count = count;
                tie = false;
            } else if count == best_count {
                tie = true;
            }
        }
        best.filter(|_| !tie && best_count.wrapping_mul(2) > total)
    }
}

fn bump(map: &mut HashMap<(usize, usize), i32>, key: (usize, usize)) {
    *map.entry(key).or_insert(0) += 1;
}

struct ArtistFirst {
    first_ms: i64,
    name: String,
    plays: i32,
    days: i32,
    last_day: i64,
}

struct NameTotal {
    name: String,
    subtitle: Option<String>,
    track_id: Option<TrackId>,
    plays: i32,
    played_ms: i64,
}

impl NameTotal {
    fn new(name: String, subtitle: Option<String>, track_id: Option<TrackId>) -> Self {
        NameTotal {
            name,
            subtitle,
            track_id,
            plays: 0,
            played_ms: 0,
        }
    }

    fn add(&mut self, listened: i64) {
        self.plays = self.plays.wrapping_add(1);
        self.played_ms = saturating_duration_add(self.played_ms, listened);
    }
}

#[derive(Default)]
struct BucketTotal {
    plays: i32,
    played_ms: i64,
}

fn ranked(totals: &LinkedMap<String, NameTotal>) -> Vec<RankedName> {
    let mut values: Vec<&NameTotal> = totals.values().collect();
    values.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.played_ms.cmp(&a.played_ms)));
    values
        .into_iter()
        .take(TOP_LIMIT)
        .map(|t| RankedName {
            name: t.name.clone(),
            plays: t.plays,
            played_ms: t.played_ms,
            subtitle: t.subtitle.clone(),
            track_id: t.track_id.clone(),
        })
        .collect()
}

/// The values of a `java.util.HashMap<String, V>` filled in [map]'s insertion order, in the
/// order Java iterates them.
fn java_hash_map_values<V>(map: &LinkedMap<String, V>) -> Vec<&V> {
    let entries: Vec<(&String, &V)> = map.iter().collect();
    let keys: Vec<&str> = entries.iter().map(|(k, _)| k.as_str()).collect();
    kotlin::java_hash_map_order(&keys)
        .into_iter()
        .map(|i| entries[i].1)
        .collect()
}

/// At most one track per album, two per artist and two carried by one playlist. Rows without a
/// track (a playlist row) are exempt.
fn varied<T>(
    candidates: Vec<T>,
    limit: usize,
    tracks: &mut TrackTable<'_>,
    album_of: &dyn Fn(&TrackDescriptor) -> Option<String>,
    track: impl Fn(&T) -> Option<usize>,
    carrier: impl Fn(&TrackTable<'_>, usize) -> Option<usize>,
) -> Vec<T> {
    let mut albums: HashSet<String> = HashSet::new();
    let mut artists: HashMap<String, i32> = HashMap::new();
    let mut carriers: HashMap<usize, i32> = HashMap::new();
    let mut result = Vec::with_capacity(limit);
    for candidate in candidates {
        if result.len() == limit {
            break;
        }
        let Some(index) = track(&candidate) else {
            result.push(candidate);
            continue;
        };
        let album = tracks
            .catalog
            .descriptor(&tracks.ids[index])
            .and_then(album_of);
        if album.as_ref().is_some_and(|a| albums.contains(a)) {
            continue;
        }
        let credits = tracks.credits(index);
        if credits
            .iter()
            .any(|c| artists.get(&c.key).copied().unwrap_or(0) >= 2)
        {
            continue;
        }
        let playlist = carrier(tracks, index);
        if playlist.is_some_and(|p| carriers.get(&p).copied().unwrap_or(0) >= PER_PLAYLIST) {
            continue;
        }
        if let Some(album) = album {
            albums.insert(album);
        }
        for credit in credits.iter() {
            *artists.entry(credit.key.clone()).or_insert(0) += 1;
        }
        if let Some(playlist) = playlist {
            *carriers.entry(playlist).or_insert(0) += 1;
        }
        result.push(candidate);
    }
    result
}

/// `ListeningInsights.habits` without a cancellation check.
pub fn habits(
    history: &NormalizedHistory,
    catalog: &dyn Catalog,
    library_size: i32,
    now_ms: i64,
    options: &InsightsOptions<'_>,
) -> HabitInsights {
    match habits_with(history, catalog, library_size, now_ms, options, &mut || {
        Ok(())
    }) {
        Ok(insights) => insights,
        Err(Cancelled) => unreachable!("the check never cancels"),
    }
}

/// `ListeningInsights.habits`: the whole log as of now, ignoring the period filter.
pub fn habits_with(
    history: &NormalizedHistory,
    catalog: &dyn Catalog,
    library_size: i32,
    now_ms: i64,
    options: &InsightsOptions<'_>,
    cancellation_check: CancellationCheck<'_>,
) -> Result<HabitInsights, Cancelled> {
    cancellation_check()?;
    let time_point_of = options.time_point_of;
    let playlists = options.playlists;
    let attribution = PlaylistAttribution::new(playlists);
    let mut playlist_window: Vec<ArtistRepeatTotal> = (0..playlists.len())
        .map(|_| ArtistRepeatTotal::new(String::new()))
        .collect();
    let mut window_from: HashMap<(usize, usize), i32> = HashMap::new();
    let mut chosen_from: HashMap<(usize, usize), i32> = HashMap::new();
    let mut year_ago_from: HashMap<(usize, usize), i32> = HashMap::new();
    let events = &history.events;
    let today = time_point_of(now_ms.max(0)).epoch_day;
    let first_repeat_day = today.wrapping_sub(REPEAT_WINDOW_DAYS - 1);
    let year_ago = today.wrapping_sub(YEAR_DAYS);
    let mut tracks = TrackTable::new(catalog, options.artists_of);
    let mut artists: LinkedMap<String, ArtistRepeatTotal> = LinkedMap::new();
    let mut play_days: Vec<i64> = Vec::new();
    let mut recent_event_days: HashSet<i64> = HashSet::new();
    let mut same_artist_picks = 0i32;
    let mut pick_steps = 0i32;
    let mut previous_play: Option<usize> = None;
    let mut previous_session: i32 = -1;

    for (index, event) in events.iter().enumerate() {
        if index & CANCELLATION_CHECK_MASK == 0 {
            cancellation_check()?;
        }
        let day = time_point_of(event.started_at_ms).epoch_day;
        let track = tracks.index_of(&event.track_id);
        tracks.last_start_ms[track] = event.started_at_ms;
        if day > today.wrapping_sub(SLIPPING_QUIET_DAYS) {
            recent_event_days.insert(day);
        }
        let session = history.session_ids[index];
        if session != previous_session {
            previous_play = None;
        }
        previous_session = session;
        if event.skipped {
            continue;
        }

        if play_days.last() != Some(&day) {
            play_days.push(day);
        }
        tracks.plays[track] += 1;
        let playlist = attribution.of(event);
        if is_chosen(event) {
            if let Some(playlist) = playlist {
                bump(&mut chosen_from, (track, playlist));
            }
            tracks.chosen_plays[track] += 1;
            if tracks.last_chosen_day[track] != day {
                tracks.chosen_days[track] += 1;
                tracks.last_chosen_day[track] = day;
            }
        }
        if (first_repeat_day..=today).contains(&day) {
            if let Some(playlist) = playlist {
                bump(&mut window_from, (track, playlist));
                playlist_window[playlist].add_day(day, today);
            }
            tracks.window_plays[track] += 1;
            if tracks.last_window_day[track] != day {
                tracks.window_days[track] += 1;
                tracks.last_window_day[track] = day;
                tracks.weight[track] += decay(today.wrapping_sub(day));
            }
            for credit in tracks.credits(track).iter() {
                let total = artists.get_or_insert_with(credit.key.clone(), || {
                    ArtistRepeatTotal::new(credit.name.clone())
                });
                total.plays += 1;
                if total.last_day != day {
                    total.days += 1;
                    total.last_day = day;
                    total.weight += decay(today.wrapping_sub(day));
                }
            }
        }
        if (year_ago.wrapping_sub(YEAR_AGO_SPREAD)..=year_ago.wrapping_add(YEAR_AGO_SPREAD))
            .contains(&day)
        {
            tracks.year_ago_plays[track] += 1;
            if let Some(playlist) = playlist {
                bump(&mut year_ago_from, (track, playlist));
            }
        }

        if let Some(previous) = previous_play {
            if is_pick(event) {
                let from = tracks.index_of(&events[previous].track_id);
                if from != track {
                    // A shared credit is the same artist: "A feat. B" after "B" stays with B.
                    let from_credits = tracks.credits(from);
                    let to_credits = tracks.credits(track);
                    if !from_credits.is_empty() && !to_credits.is_empty() {
                        pick_steps += 1;
                        if from_credits
                            .iter()
                            .any(|c| to_credits.iter().any(|t| t.key == c.key))
                        {
                            same_artist_picks += 1;
                        }
                    }
                }
            }
        }
        previous_play = Some(index);
    }

    cancellation_check()?;
    let log_start = history.log_start_ms;

    // L1: what the listener is into right now. A playlist on repeat is one row.
    let repeat_playlists: LinkedSet<usize> = (0..playlists.len())
        .filter(|&p| {
            playlist_window[p].plays >= REPEAT_MIN_PLAYS
                && playlist_window[p].days >= REPEAT_MIN_DAYS
        })
        .collect();
    let mut candidates: Vec<RepeatCandidate> = (0..tracks.len())
        .filter(|&t| {
            tracks.window_plays[t] >= REPEAT_MIN_PLAYS && tracks.window_days[t] >= REPEAT_MIN_DAYS
        })
        .filter(|&t| tracks.available(t))
        .filter(
            |&t| match attribution.carrier(t, tracks.window_plays[t], &window_from) {
                Some(carrier) => !repeat_playlists.contains(&carrier),
                None => true,
            },
        )
        .map(|t| RepeatCandidate {
            weight: tracks.weight[t],
            plays: tracks.window_plays[t],
            last_start_ms: tracks.last_start_ms[t],
            track: Some(t),
            playlist: 0,
        })
        .collect();
    candidates.extend(repeat_playlists.iter().map(|&p| RepeatCandidate {
        weight: playlist_window[p].weight,
        plays: playlist_window[p].plays,
        last_start_ms: i64::MAX,
        track: None,
        playlist: p,
    }));
    candidates.sort_by(|a, b| {
        kotlin::java_double_compare(b.weight, a.weight)
            .then(b.plays.cmp(&a.plays))
            .then(b.last_start_ms.cmp(&a.last_start_ms))
    });
    let album_of = options.album_of;
    let repeat_rows: Vec<RepeatRow> = varied(
        candidates,
        REPEAT_ROWS,
        &mut tracks,
        album_of,
        |c| c.track,
        |_, _| None,
    )
    .into_iter()
    .map(|c| match c.track {
        Some(t) => RepeatRow::Track {
            track_id: tracks.ids[t].clone(),
            days: tracks.window_days[t],
            plays: tracks.window_plays[t],
            weight: tracks.weight[t] as f32,
        },
        None => {
            let total = &playlist_window[c.playlist];
            RepeatRow::Playlist {
                playlist_id: playlists[c.playlist].id.clone(),
                days: total.days,
                plays: total.plays,
                weight: total.weight as f32,
            }
        }
    })
    .collect();
    // Few single tracks repeat for a shuffle listener: their artists do.
    let on_repeat_artists: Vec<RepeatArtist> = if repeat_rows.len() >= REPEAT_MIN_TRACK_ROWS
        || repeat_rows
            .iter()
            .any(|r| matches!(r, RepeatRow::Playlist { .. }))
    {
        Vec::new()
    } else {
        let mut qualifying: Vec<&ArtistRepeatTotal> = java_hash_map_values(&artists)
            .into_iter()
            .filter(|a| a.plays >= REPEAT_MIN_PLAYS && a.days >= REPEAT_MIN_DAYS)
            .collect();
        qualifying.sort_by(|a, b| {
            kotlin::java_double_compare(b.weight, a.weight).then(b.plays.cmp(&a.plays))
        });
        qualifying
            .into_iter()
            .take(REPEAT_ROWS)
            .map(|a| RepeatArtist {
                artist: a.name.clone(),
                days: a.days,
                plays: a.plays,
                weight: a.weight as f32,
            })
            .collect()
    };
    let shown_repeat_rows = if on_repeat_artists.is_empty() {
        repeat_rows
    } else {
        Vec::new()
    };
    let repeat_empty = shown_repeat_rows.is_empty() && on_repeat_artists.is_empty();
    let on_repeat_locked = repeat_empty
        && log_start.is_none_or(|start| start > now_ms.wrapping_sub(REPEAT_LOCK_DAYS * DAY_MS));

    // T1: favourites the listener chose, not started for two months, while the log kept recording.
    let slipping_locked =
        log_start.is_none_or(|start| start > now_ms.wrapping_sub(SLIPPING_LOCK_DAYS * DAY_MS));
    let recording_kept_up = recent_event_days.len() >= SLIPPING_ACTIVE_DAYS;
    let slipping_away = if slipping_locked || !recording_kept_up {
        Vec::new()
    } else {
        let quiet_since = now_ms.wrapping_sub(SLIPPING_QUIET_DAYS * DAY_MS);
        let mut candidates: Vec<usize> = (0..tracks.len())
            .filter(|&t| {
                tracks.chosen_plays[t] >= SLIPPING_MIN_CHOSEN
                    && tracks.chosen_days[t] >= SLIPPING_MIN_DAYS
                    && tracks.last_start_ms[t] < quiet_since
            })
            .filter(|&t| tracks.available(t))
            .collect();
        candidates.sort_by(|&a, &b| {
            tracks.chosen_plays[b]
                .cmp(&tracks.chosen_plays[a])
                .then(tracks.last_start_ms[b].cmp(&tracks.last_start_ms[a]))
        });
        varied(
            candidates,
            SLIPPING_ROWS,
            &mut tracks,
            album_of,
            |t| Some(*t),
            |tracks, t| attribution.carrier(t, tracks.chosen_plays[t], &chosen_from),
        )
        .into_iter()
        .map(|t| SlippingTrack {
            track_id: tracks.ids[t].clone(),
            chosen_plays: tracks.chosen_plays[t],
            last_start_ms: tracks.last_start_ms[t],
        })
        .collect()
    };

    // T2: a year ago this week, once the log fully covers that week.
    let year_ago_covered = log_start.is_some_and(|start| {
        time_point_of(start).epoch_day <= year_ago.wrapping_sub(YEAR_AGO_SPREAD)
    });
    let year_ago_rows = if !year_ago_covered {
        Vec::new()
    } else {
        let mut candidates: Vec<usize> = (0..tracks.len())
            .filter(|&t| tracks.year_ago_plays[t] >= YEAR_AGO_MIN_PLAYS)
            .filter(|&t| tracks.available(t))
            .collect();
        candidates.sort_by(|&a, &b| tracks.year_ago_plays[b].cmp(&tracks.year_ago_plays[a]));
        varied(
            candidates,
            YEAR_AGO_ROWS,
            &mut tracks,
            album_of,
            |t| Some(*t),
            |tracks, t| attribution.carrier(t, tracks.year_ago_plays[t], &year_ago_from),
        )
        .into_iter()
        .map(|t| TrackPlays {
            track_id: tracks.ids[t].clone(),
            plays: tracks.year_ago_plays[t],
        })
        .collect()
    };

    // T3: what the listener keeps hearing right after a track, as SMART's personal layer counts it.
    let sequences = match options.personal {
        Some(personal) if !personal.is_empty() => {
            let mut shown_track: HashMap<i32, usize> = HashMap::new();
            for track in 0..tracks.len() {
                if !tracks.available(track) {
                    continue;
                }
                let song = personal.song_of(&tracks.ids[track]);
                if song < 0 {
                    continue;
                }
                let replace = match shown_track.get(&song) {
                    None => true,
                    Some(&held) => tracks.plays[track] > tracks.plays[held],
                };
                if replace {
                    shown_track.insert(song, track);
                }
            }
            personal
                .strong_links()
                .into_iter()
                .filter_map(|link| {
                    let from = *shown_track.get(&link.from)?;
                    let to = *shown_track.get(&link.to)?;
                    Some(TrackSequence {
                        from: tracks.ids[from].clone(),
                        to: tracks.ids[to].clone(),
                        sessions: link.sessions,
                        smart_placed: link.smart_placed,
                    })
                })
                .take(SEQUENCE_ROWS)
                .collect()
        }
        _ => Vec::new(),
    };

    // T4: how much of the library has been played, and from which decades.
    let mut library_played = 0i32;
    let mut available_plays = 0i32;
    let mut year_plays = 0i32;
    let mut decade_plays: HashMap<i32, i32> = HashMap::new();
    for track in 0..tracks.len() {
        if tracks.plays[track] == 0 {
            continue;
        }
        let Some(descriptor) = catalog.descriptor(&tracks.ids[track]) else {
            continue;
        };
        library_played += 1;
        available_plays = available_plays.wrapping_add(tracks.plays[track]);
        let Some(year) = descriptor
            .original_year
            .or(descriptor.year)
            .filter(|y| (1..=9999).contains(y))
        else {
            continue;
        };
        year_plays = year_plays.wrapping_add(tracks.plays[track]);
        *decade_plays.entry(year / 10 * 10).or_insert(0) += tracks.plays[track];
    }
    let decades = if available_plays > 0
        && f64::from(year_plays) >= TAG_COVERAGE * f64::from(available_plays)
    {
        let mut list: Vec<DecadePlays> = decade_plays
            .into_iter()
            .map(|(decade, plays)| DecadePlays { decade, plays })
            .collect();
        list.sort_by_key(|d| d.decade);
        list
    } else {
        Vec::new()
    };

    let (current, longest) = streaks(&play_days, today);
    Ok(HabitInsights {
        on_repeat: shown_repeat_rows,
        on_repeat_artists,
        on_repeat_locked,
        current_streak_days: current,
        longest_streak_days: longest,
        play_days_last_week: play_days
            .iter()
            .filter(|d| (today.wrapping_sub(6)..=today).contains(d))
            .count() as i32,
        slipping_away,
        slipping_away_locked: slipping_locked,
        year_ago: year_ago_rows,
        same_artist_picks,
        pick_steps,
        sequences,
        library_tracks_played: library_played,
        library_size,
        decades,
        log_start_ms: log_start,
    })
}

/// Adds a listen of [listened_ms] from [start_ms], which is in [start_hour], to the [hours] it went
/// on through: a recording of six hours begun at 23:00 was listened to at night. In steps to the
/// next quarter of an hour, where the hours of every time zone turn.
fn add_by_hour(
    hours: &mut [i64; 24],
    start_ms: i64,
    listened_ms: i64,
    start_hour: i32,
    time_point_of: &dyn Fn(i64) -> LocalTimePoint,
) {
    let mut at = start_ms;
    let mut left = listened_ms.max(0);
    let mut hour = start_hour;
    let mut steps = 0;
    while left > 0 {
        steps += 1;
        // Past a week a length is a mistake in the log, and is not walked through.
        let part = if steps > MAX_HOUR_STEPS {
            left
        } else {
            left.min(QUARTER_HOUR_MS - at.rem_euclid(QUARTER_HOUR_MS))
        };
        if (0..=23).contains(&hour) {
            let total = &mut hours[hour as usize];
            *total = saturating_duration_add(*total, part);
        }
        left -= part;
        if left > 0 {
            at = at.wrapping_add(part);
            hour = time_point_of(at).hour_of_day;
        }
    }
}

/// `ListeningInsights.period` without a cancellation check.
pub fn period(
    history: &NormalizedHistory,
    catalog: &dyn Catalog,
    since_ms: Option<i64>,
    now_ms: i64,
    options: &InsightsOptions<'_>,
) -> PeriodInsights {
    match period_with(history, catalog, since_ms, now_ms, options, &mut || Ok(())) {
        Ok(insights) => insights,
        Err(Cancelled) => unreachable!("the check never cancels"),
    }
}

/// `ListeningInsights.period`: [since_ms] is the inclusive lower bound on the start, none for the
/// whole log.
pub fn period_with(
    history: &NormalizedHistory,
    catalog: &dyn Catalog,
    since_ms: Option<i64>,
    now_ms: i64,
    options: &InsightsOptions<'_>,
    cancellation_check: CancellationCheck<'_>,
) -> Result<PeriodInsights, Cancelled> {
    cancellation_check()?;
    let time_point_of = options.time_point_of;
    let playlists = options.playlists;
    let attribution = PlaylistAttribution::new(playlists);
    let mut playlist_totals: LinkedMap<String, NameTotal> = LinkedMap::new();
    let mut playlist_plays = 0i32;
    let events = &history.events;
    let since = since_ms.map(|s| s.max(0));
    let previous_start = since
        .filter(|s| *s <= now_ms)
        .map(|s| s.wrapping_sub(now_ms.wrapping_sub(s)).max(0));
    let log_start = history.log_start_ms;
    let burned_in = since.is_none()
        || matches!((log_start, previous_start), (Some(start), Some(previous)) if start <= previous);
    let mut tracks = TrackTable::new(catalog, options.artists_of);
    let mut first_artist_play: LinkedMap<String, ArtistFirst> = LinkedMap::new();
    let mut played_tracks: HashSet<usize> = HashSet::new();
    let mut played_artists: HashSet<String> = HashSet::new();
    let mut new_tracks: HashSet<usize> = HashSet::new();
    let mut hours = [0i64; 24];
    let mut artist_totals: LinkedMap<String, NameTotal> = LinkedMap::new();
    let mut album_totals: LinkedMap<String, NameTotal> = LinkedMap::new();
    let mut genre_totals: LinkedMap<String, NameTotal> = LinkedMap::new();
    let mut available_plays = 0i32;
    let mut album_tagged = 0i32;
    let mut genre_tagged = 0i32;
    let mut plays = 0i32;
    let mut new_plays = 0i32;
    let mut previous_plays = 0i32;
    let mut previous_new_plays = 0i32;
    // Session ids rise from 0.
    let session_count = history
        .session_ids
        .last()
        .map(|s| (*s as usize) + 1)
        .unwrap_or(0);
    let mut session_listened = vec![0i64; session_count];
    let mut session_plays = vec![0i32; session_count];
    let mut session_starts = vec![i64::MAX; session_count];
    let today = time_point_of(now_ms.max(0)).epoch_day;
    let mut buckets: HashMap<i32, BucketTotal> = HashMap::new();
    let log_start_day = log_start.map(|start| time_point_of(start).epoch_day);
    let log_span_days = log_start_day
        .map(|d| today.wrapping_sub(d).wrapping_add(1))
        .unwrap_or(0);
    let scale = if since.is_some() || log_span_days < DAILY_UNDER_DAYS {
        ActivityScale::Day
    } else if log_span_days >= YEARLY_FROM_DAYS {
        ActivityScale::Year
    } else {
        ActivityScale::Month
    };

    for (index, event) in events.iter().enumerate() {
        if index & CANCELLATION_CHECK_MASK == 0 {
            cancellation_check()?;
        }
        let track = tracks.index_of(&event.track_id);
        let in_period = since.is_none_or(|s| event.started_at_ms >= s);
        let point = time_point_of(event.started_at_ms);
        let session = history.session_ids[index] as usize;
        if session_starts[session] == i64::MAX {
            session_starts[session] = event.started_at_ms;
        }
        let listened = event.effective_listened_ms().max(0);
        session_listened[session] = saturating_duration_add(session_listened[session], listened);
        if in_period {
            match history.halves.get(&index) {
                None => add_by_hour(
                    &mut hours,
                    event.started_at_ms,
                    listened,
                    point.hour_of_day,
                    time_point_of,
                ),
                Some(halves) => {
                    for &(start, heard) in halves {
                        let hour = time_point_of(start).hour_of_day;
                        add_by_hour(&mut hours, start, heard, hour, time_point_of);
                    }
                }
            }
        }
        // Bars measure listening time, skipped starts included, like the daily chart.
        if in_period && scale != ActivityScale::Day {
            let (year, month) = civil_year_month(point.epoch_day);
            let key = if scale == ActivityScale::Year {
                year
            } else {
                year.wrapping_mul(12).wrapping_add(month).wrapping_sub(1)
            };
            let bucket = buckets.entry(key).or_default();
            bucket.plays += i32::from(!event.skipped);
            bucket.played_ms = saturating_duration_add(bucket.played_ms, listened);
        }
        if event.skipped {
            continue;
        }
        session_plays[session] += 1;

        let first_play = tracks.plays[track] == 0;
        tracks.plays[track] += 1;
        let credits = tracks.credits(track);
        for credit in credits.iter() {
            let first = first_artist_play.get_or_insert_with(credit.key.clone(), || ArtistFirst {
                first_ms: event.started_at_ms,
                name: credit.name.clone(),
                plays: 0,
                days: 0,
                last_day: i64::MIN,
            });
            first.plays += 1;
            if first.last_day != point.epoch_day {
                first.days += 1;
                first.last_day = point.epoch_day;
            }
        }
        if let (Some(previous), Some(since)) = (previous_start, since) {
            if (previous..since).contains(&event.started_at_ms) {
                previous_plays += 1;
                if first_play {
                    previous_new_plays += 1;
                }
            }
        }
        if !in_period {
            continue;
        }

        plays += 1;
        if let Some(playlist) = attribution.of(event) {
            playlist_plays += 1;
            let id = &playlists[playlist].id;
            playlist_totals
                .get_or_insert_with(id.clone(), || NameTotal::new(id.clone(), None, None))
                .add(listened);
        }
        if first_play {
            new_plays += 1;
            new_tracks.insert(track);
        }
        played_tracks.insert(track);
        for credit in credits.iter() {
            played_artists.insert(credit.key.clone());
        }
        let Some(descriptor) = catalog.descriptor(&event.track_id) else {
            continue;
        };
        available_plays += 1;
        for credit in credits.iter() {
            artist_totals
                .get_or_insert_with(credit.key.clone(), || {
                    NameTotal::new(credit.name.clone(), None, Some(event.track_id.clone()))
                })
                .add(listened);
        }
        if let Some(album) = descriptor
            .album
            .as_deref()
            .map(kotlin::trim)
            .filter(|a| !a.is_empty())
        {
            album_tagged += 1;
            let album_artist = descriptor
                .album_artist
                .as_deref()
                .or(descriptor.artist.as_deref())
                .map(kotlin::trim)
                .filter(|a| !a.is_empty())
                .map(str::to_owned);
            let key = (options.album_of)(descriptor).unwrap_or_else(|| album.to_owned());
            album_totals
                .get_or_insert_with(key, || {
                    NameTotal::new(album.to_owned(), album_artist, Some(event.track_id.clone()))
                })
                .add(listened);
        }
        let raw_genres: Vec<String> = match options.genres_of {
            Some(genres_of) => genres_of(descriptor),
            None => (options.genre_of)(descriptor).into_iter().collect(),
        };
        let mut seen = HashSet::new();
        let genres: Vec<String> = raw_genres
            .iter()
            .map(|g| kotlin::trim(g))
            .filter(|g| !g.is_empty())
            .filter(|g| seen.insert(name_key(Some(g))))
            .map(str::to_owned)
            .collect();
        // Once a play, however many genres it counts for.
        if !genres.is_empty() {
            genre_tagged += 1;
        }
        for genre in genres {
            genre_totals
                .get_or_insert_with(name_key(Some(&genre)).unwrap_or_default(), || {
                    NameTotal::new(genre.clone(), None, None)
                })
                .add(listened);
        }
    }

    cancellation_check()?;
    let new_artists = first_artist_play
        .values()
        .filter(|a| since.is_none_or(|s| a.first_ms >= s))
        .count() as i32;
    let stuck_from = since.unwrap_or_else(|| now_ms.wrapping_sub(STUCK_ALL_TIME_DAYS * DAY_MS));
    let stuck_artists = match log_start {
        None => Vec::new(),
        Some(start) => {
            let burn_in_end = start.wrapping_add(STUCK_BURN_IN_DAYS * DAY_MS);
            let mut stuck: Vec<&ArtistFirst> = java_hash_map_values(&first_artist_play)
                .into_iter()
                .filter(|a| {
                    a.first_ms >= stuck_from
                        && a.first_ms >= burn_in_end
                        && a.plays >= STUCK_MIN_PLAYS
                        && a.days >= STUCK_MIN_DAYS
                })
                .collect();
            stuck.sort_by_key(|a| std::cmp::Reverse(a.plays));
            stuck
                .into_iter()
                .take(STUCK_ROWS)
                .map(|a| RankedName {
                    name: a.name.clone(),
                    plays: a.plays,
                    played_ms: 0,
                    subtitle: None,
                    track_id: None,
                })
                .collect()
        }
    };

    let session_indices: Vec<usize> = (0..session_count)
        .filter(|&s| session_plays[s] > 0 && since.is_none_or(|since| session_starts[s] >= since))
        .collect();
    let sessions = if session_indices.len() < MIN_SESSIONS {
        None
    } else {
        // maxBy: the first of the longest.
        let mut longest = session_indices[0];
        for &s in &session_indices[1..] {
            if session_listened[s] > session_listened[longest] {
                longest = s;
            }
        }
        let mut listened: Vec<i64> = session_indices
            .iter()
            .map(|&s| session_listened[s])
            .collect();
        let mut counts: Vec<i64> = session_indices
            .iter()
            .map(|&s| i64::from(session_plays[s]))
            .collect();
        Some(SessionSummary {
            sessions: session_indices.len() as i32,
            median_listened_ms: median(&mut listened),
            median_plays: median(&mut counts) as i32,
            longest_listened_ms: session_listened[longest],
            longest_start_ms: session_starts[longest],
        })
    };

    let bar = |key: i32, ago: i32| {
        let total = buckets.get(&key);
        ActivityBucket {
            key,
            ago,
            plays: total.map(|t| t.plays).unwrap_or(0),
            played_ms: total.map(|t| t.played_ms).unwrap_or(0),
        }
    };
    let activity: Vec<ActivityBucket> = match scale {
        ActivityScale::Day => Vec::new(),
        ActivityScale::Month => {
            let (year, month) = civil_year_month(today);
            let current_month = year * 12 + month - 1;
            let (start_year, start_month) = civil_year_month(log_start_day.unwrap_or(today));
            let first_month =
                (current_month - (MONTH_BARS - 1)).max(start_year * 12 + start_month - 1);
            (first_month..=current_month)
                .map(|key| bar(key, current_month - key))
                .collect()
        }
        ActivityScale::Year => {
            let current_year = civil_year_month(today).0;
            let first_year = civil_year_month(log_start_day.unwrap_or(today)).0;
            (first_year..=current_year)
                .map(|key| bar(key, current_year - key))
                .collect()
        }
    };

    let tagged_enough = |tagged: i32| {
        available_plays > 0 && f64::from(tagged) >= TAG_COVERAGE * f64::from(available_plays)
    };
    Ok(PeriodInsights {
        played_tracks: played_tracks.len() as i32,
        played_artists: played_artists.len() as i32,
        burned_in,
        new_plays,
        familiar_plays: plays - new_plays,
        new_tracks: new_tracks.len() as i32,
        new_artists,
        previous_new_share: (since.is_some() && burned_in && previous_plays > 0)
            .then(|| previous_new_plays as f32 / previous_plays as f32),
        stuck_artists,
        log_days_inside_period: match (since, log_start, log_start_day) {
            (Some(since), Some(start), Some(start_day)) if start > since => {
                Some(today.wrapping_sub(start_day).wrapping_add(1) as i32)
            }
            _ => None,
        },
        log_start_day,
        listened_ms_by_hour: hours.to_vec(),
        sessions,
        top_artists: ranked(&artist_totals),
        top_albums: tagged_enough(album_tagged).then(|| ranked(&album_totals)),
        top_genres: tagged_enough(genre_tagged).then(|| ranked(&genre_totals)),
        top_playlists: (plays > 0
            && f64::from(playlist_plays) >= PLAYLIST_COVERAGE * f64::from(plays))
        .then(|| ranked(&playlist_totals)),
        activity_scale: scale,
        activity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_decay_table_is_the_formula() {
        for (days, bits) in DECAY_BITS.iter().enumerate() {
            let formula = 0.5f64.powf(days as f64 / REPEAT_HALF_LIFE_DAYS);
            let table = f64::from_bits(*bits);
            // A platform pow may differ in the last bit; the table is the correctly rounded value.
            assert!(
                (formula - table).abs() <= f64::EPSILON * table,
                "day {days}: {formula} vs {table}"
            );
        }
        assert_eq!(decay(14), 0.5);
        assert_eq!(decay(28), 0.25);
    }

    #[test]
    fn the_median_of_absurd_times_is_one_of_them() {
        assert_eq!(median(&mut [i64::MAX, i64::MAX]), i64::MAX);
        assert_eq!(median(&mut [4, 1]), 2);
        assert_eq!(median(&mut [7, 3, 5]), 5);
    }

    #[test]
    fn civil_months_follow_the_calendar() {
        assert_eq!(civil_year_month(0), (1970, 1));
        assert_eq!(civil_year_month(-1), (1969, 12));
        assert_eq!(civil_year_month(59), (1970, 3));
        assert_eq!(civil_year_month(11_016), (2000, 2));
        assert_eq!(civil_year_month(20_513), (2026, 3));
    }
}
