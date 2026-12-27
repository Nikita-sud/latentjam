// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The For You page from the listening history and the library (port of `ForYouSections.kt`,
//! composeApp): one hero, then rows, built in one pass so sections never repeat a track. Pure
//! over plain data; the clock and the time zone come in as functions.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_history::types::{ListenEvent, TrackStats};
use lj_smart::cluster::{
    LibraryWorld, LibraryWorldContent, LibraryWorldNameSource, LibraryWorldSemanticTitle,
};
use lj_smart::kt::fdlibm;
use lj_smart::TrackDescriptor;

use crate::feedback_ranker;
use crate::rhythm::{self, ForYouDaypart};
use crate::{cmp_id, plays_of, Stats};

/// Which row this is (`ForYouSectionKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ForYouSectionKind {
    /// Tracks left unfinished.
    Continue,
    /// What this listener plays at this time of day, plus a few unheard tracks.
    Daypart,
    /// Proven favourites gone quiet.
    WorthRevisiting,
    /// One artist dominating the week, and that artist's unheard tracks.
    OnARoll,
    /// The library's regions as mixes.
    Worlds,
    /// Owned but never heard.
    NeverPlayed,
}

impl ForYouSectionKind {
    /// The Kotlin constant's name.
    pub fn name(self) -> &'static str {
        match self {
            ForYouSectionKind::Continue => "CONTINUE",
            ForYouSectionKind::Daypart => "DAYPART",
            ForYouSectionKind::WorthRevisiting => "WORTH_REVISITING",
            ForYouSectionKind::OnARoll => "ON_A_ROLL",
            ForYouSectionKind::Worlds => "WORLDS",
            ForYouSectionKind::NeverPlayed => "NEVER_PLAYED",
        }
    }

    /// The section's word in the impression journal (`impressionSection`, ForYouTab.kt:326).
    pub fn impression_section(self) -> &'static str {
        match self {
            ForYouSectionKind::Daypart => "daypart",
            ForYouSectionKind::NeverPlayed => "never-played",
            ForYouSectionKind::Continue => "continue",
            ForYouSectionKind::WorthRevisiting => "worth-revisiting",
            ForYouSectionKind::OnARoll => "on-a-roll",
            ForYouSectionKind::Worlds => "worlds",
        }
    }
}

/// The section word the hero's impressions are recorded under (`HERO_SECTION`, ForYouTab.kt).
pub const HERO_SECTION: &str = "hero";

/// Why a card is on the page, as data (`ForYouCaption`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForYouCaption {
    /// How often it was played back in rotation.
    PlayedBefore(i32),
    /// How many tracks the collection on the card stands for.
    TrackCount(usize),
    /// The loved track that vouches for the daypart row's far pick.
    LeftTurnFrom(String),
}

/// A group offered as one thing (`ForYouCollection`).
#[derive(Clone, Debug, PartialEq)]
pub struct ForYouCollection {
    pub title: String,
    pub tracks: Vec<TrackDescriptor>,
    /// The user playlist this offer stands for.
    pub playlist_id: Option<String>,
    /// `collection:<playlist id>`, `collection:<album>|<album artist>` (or the
    /// Albums page's key where that names no one album) or `mix:<track id>`.
    pub key: String,
}

/// One card of a row (`ForYouCard`).
#[derive(Clone, Debug, PartialEq)]
pub struct ForYouCard {
    /// The cover's track; the title too when this is not a collection.
    pub track: TrackDescriptor,
    pub caption: Option<ForYouCaption>,
    pub collection: Option<ForYouCollection>,
    /// Where an unfinished recording was left (the Continue row).
    pub resume_at_ms: Option<i64>,
}

impl ForYouCard {
    fn of(track: &TrackDescriptor) -> ForYouCard {
        ForYouCard {
            track: track.clone(),
            caption: None,
            collection: None,
            resume_at_ms: None,
        }
    }

    /// What the card's impressions are recorded under (`impressionKey`).
    pub fn impression_key(&self) -> &str {
        match &self.collection {
            Some(c) if !c.key.is_empty() => &c.key,
            _ => &self.track.id,
        }
    }
}

/// One row (`ForYouSection`).
#[derive(Clone, Debug, PartialEq)]
pub struct ForYouSection {
    pub kind: ForYouSectionKind,
    pub cards: Vec<ForYouCard>,
    /// The phase a Daypart row speaks for.
    pub daypart: Option<ForYouDaypart>,
    /// The artist an On-a-roll row is about.
    pub subject: Option<String>,
}

/// Why the hero is the hero (`ForYouKicker`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForYouKicker {
    Resume,
    PlayedTimes(i32),
    NeverPlayed,
}

/// The single card at the top (`ForYouHero`).
#[derive(Clone, Debug, PartialEq)]
pub struct ForYouHero {
    pub track: TrackDescriptor,
    pub kicker: ForYouKicker,
    pub resume_at_ms: Option<i64>,
}

/// The page (`ForYouPage`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ForYouPage {
    pub hero: Option<ForYouHero>,
    pub sections: Vec<ForYouSection>,
}

impl ForYouPage {
    pub fn is_empty(&self) -> bool {
        self.hero.is_none() && self.sections.is_empty()
    }
}

/// A user playlist as the page reads it (the Kotlin `Playlist`'s id, name and members).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForYouPlaylist {
    pub id: String,
    pub name: String,
    pub track_ids: Vec<String>,
}

/// What the page showed on prior days (`ForYouShownHistory`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForYouShownHistory {
    /// Hero and "worth revisiting" share one record: card key → last prior shown day.
    pub revisit: HashMap<String, i64>,
    pub daypart: HashMap<String, i64>,
    pub retired: HashSet<String>,
}

impl ForYouShownHistory {
    /// `ForYouShownHistory.from`: `by_section` is section → card key → prior shown days.
    pub fn from(
        by_section: &HashMap<String, HashMap<String, Vec<i64>>>,
        stats: &Stats,
        today: i64,
    ) -> ForYouShownHistory {
        let last_shown = |sections: &[&str]| -> HashMap<String, i64> {
            let mut out: HashMap<String, i64> = HashMap::new();
            for section in sections {
                if let Some(by_key) = by_section.get(*section) {
                    for (key, days) in by_key {
                        let Some(&last) = days.iter().max() else {
                            continue;
                        };
                        if out.get(key).is_none_or(|&p| last > p) {
                            out.insert(key.clone(), last);
                        }
                    }
                }
            }
            out
        };
        let retired = by_section
            .get("never-played")
            .map(|by_key| {
                by_key
                    .iter()
                    .filter(|(key, days)| {
                        plays_of(stats, key) == 0
                            && rhythm::retired_until(days).unwrap_or(i64::MIN) > today
                    })
                    .map(|(key, _)| key.clone())
                    .collect()
            })
            .unwrap_or_default();
        ForYouShownHistory {
            revisit: last_shown(&["hero", "worth-revisiting"]),
            daypart: last_shown(&["daypart"]),
            retired,
        }
    }
}

/// `MIN_PLAYS_TO_COUNT`.
pub const MIN_PLAYS_TO_COUNT: i32 = 3;
/// `MIN_REVISIT_TRACKS`.
pub const MIN_REVISIT_TRACKS: usize = 3;
/// `QUIET_MS`: the mature "forgotten" window.
pub const QUIET_MS: i64 = 90 * 24 * 60 * 60 * 1000;
/// `MIN_QUIET_MS`.
pub const MIN_QUIET_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// `WORLDS_KEEP_RANKED`.
pub const WORLDS_KEEP_RANKED: usize = 3;
/// `NEVER_PLAYED_WINDOW`.
pub const NEVER_PLAYED_WINDOW: usize = 24;
/// `WORLDS_AFFINITY_SLOTS`.
pub const WORLDS_AFFINITY_SLOTS: usize = 3;
/// `WORLDS_AFFINITY_EVIDENCE`.
pub const WORLDS_AFFINITY_EVIDENCE: usize = 3;
/// `MIX_ANCHOR_SLOTS`.
pub const MIX_ANCHOR_SLOTS: usize = 6;
/// `ROW_LIMIT`.
pub const ROW_LIMIT: usize = 8;
/// `MAX_PER_ARTIST`.
pub const MAX_PER_ARTIST: usize = 2;
/// `MIX_TRACK_LIMIT`.
pub const MIX_TRACK_LIMIT: usize = 30;
/// `MIX_MAX_PER_ARTIST`.
pub const MIX_MAX_PER_ARTIST: usize = 3;
/// `COLLAPSE_MIN`.
pub const COLLAPSE_MIN: usize = 3;
/// `COLLAPSE_MAX_PLAYLIST_TRACKS`.
pub const COLLAPSE_MAX_PLAYLIST_TRACKS: usize = 200;
/// `COLLAPSE_MAX_PLAYLIST_SHARE`.
pub const COLLAPSE_MAX_PLAYLIST_SHARE: f64 = 0.5;
/// `COLLAPSE_SHARE_MIN_TRACKS`.
pub const COLLAPSE_SHARE_MIN_TRACKS: usize = 20;
/// `MIN_RESUME_MS`.
pub const MIN_RESUME_MS: i64 = 45_000;
/// `MIN_RESUMABLE_DURATION_MS`.
pub const MIN_RESUMABLE_DURATION_MS: i64 = 8 * 60 * 1000;
/// `RESUME_WINDOW_MS`.
pub const RESUME_WINDOW_MS: i64 = 14 * 24 * 60 * 60 * 1000;
/// `HERO_ROTATION_POOL`.
pub const HERO_ROTATION_POOL: usize = 5;
/// `RECENTLY_PLAYED_MS`.
pub const RECENTLY_PLAYED_MS: i64 = 24 * 60 * 60 * 1000;
/// `RECENT_ADDITION_MS`.
pub const RECENT_ADDITION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// `adaptiveQuietMs`: half the log's observed age within [MIN_QUIET_MS, QUIET_MS].
pub fn adaptive_quiet_ms(stats: &Stats, now_ms: i64) -> i64 {
    match stats
        .values()
        .map(|s| s.last_played_at_ms)
        .filter(|&t| t > 0)
        .min()
    {
        None => QUIET_MS,
        Some(oldest) => ((now_ms - oldest) / 2).clamp(MIN_QUIET_MS, QUIET_MS),
    }
}

/// What [`build`] reads besides the library, the stats and the events (`build`'s named
/// parameters, with the Kotlin defaults from [`BuildOptions::new`]).
pub struct BuildOptions<'a> {
    pub excluded: HashSet<String>,
    pub playlists: Vec<ForYouPlaylist>,
    /// The album the Albums page files each track of the library under, by that album's key
    /// (`lj_library::catalog::album_keys`): the albums offered again are those. `None` tells them
    /// apart by title and artist as written.
    pub album_keys: Option<HashMap<String, String>>,
    pub worlds: &'a [LibraryWorld],
    pub discovery_mix_label: String,
    pub include_novelty_mixes: bool,
    pub semantic_mix_labels: HashMap<LibraryWorldSemanticTitle, String>,
    /// Local wall-clock hour of an instant.
    pub local_hour_of: &'a dyn Fn(i64) -> i32,
    /// Local calendar day of an instant (the impression journal's epoch day).
    pub local_day_of: &'a dyn Fn(i64) -> i64,
    pub cooled_discoveries: HashSet<String>,
    pub revisit_shown_days: HashMap<String, i64>,
    pub daypart_shown_days: HashMap<String, i64>,
    pub retired_discoveries: HashSet<String>,
    /// When listening began; `None` approximates it with the oldest last play.
    pub log_start_ms: Option<i64>,
}

impl<'a> BuildOptions<'a> {
    /// The defaults: no exclusions, playlists or worlds, "Discovery mix", the given clock.
    pub fn new(
        local_hour_of: &'a dyn Fn(i64) -> i32,
        local_day_of: &'a dyn Fn(i64) -> i64,
    ) -> Self {
        BuildOptions {
            excluded: HashSet::new(),
            playlists: Vec::new(),
            album_keys: None,
            worlds: &[],
            discovery_mix_label: "Discovery mix".into(),
            include_novelty_mixes: false,
            semantic_mix_labels: HashMap::new(),
            local_hour_of,
            local_day_of,
            cooled_discoveries: HashSet::new(),
            revisit_shown_days: HashMap::new(),
            daypart_shown_days: HashMap::new(),
            retired_discoveries: HashSet::new(),
            log_start_ms: None,
        }
    }
}

type Ignored<'f> = &'f dyn Fn(&str, i64) -> Option<i64>;

struct Ctx<'a> {
    library: &'a [TrackDescriptor],
    by_id: HashMap<&'a str, &'a TrackDescriptor>,
    stats: &'a Stats,
    events: &'a [Arc<ListenEvent>],
    now_ms: i64,
    o: &'a BuildOptions<'a>,
    excluded: HashSet<&'a str>,
    cooled: HashSet<&'a str>,
    used: HashSet<&'a str>,
    quiet_ms: i64,
    day_index: i64,
}

/// `ForYouBuilder.build`.
pub fn build<'a>(
    library: &'a [TrackDescriptor],
    stats: &'a Stats,
    recent_events: &'a [Arc<ListenEvent>],
    now_ms: i64,
    o: &'a BuildOptions<'a>,
) -> ForYouPage {
    let mut by_id: HashMap<&'a str, &'a TrackDescriptor> = HashMap::with_capacity(library.len());
    for t in library {
        by_id.insert(t.id.as_str(), t);
    }
    let excluded: HashSet<&'a str> = o.excluded.iter().map(String::as_str).collect();
    let today = (o.local_day_of)(now_ms);
    let mut c = Ctx {
        library,
        by_id,
        stats,
        events: recent_events,
        now_ms,
        o,
        used: excluded.clone(),
        excluded,
        cooled: o.cooled_discoveries.iter().map(String::as_str).collect(),
        quiet_ms: adaptive_quiet_ms(stats, now_ms),
        // `localDayOf(nowMs).toInt()`.
        day_index: i64::from(today as i32),
    };
    let local_day_of = o.local_day_of;
    let revisit_ignored = |key: &str, last_played: i64| -> Option<i64> {
        o.revisit_shown_days.get(key).copied().filter(|&shown| {
            shown >= today - rhythm::DEMOTION_DAYS
                && shown < today
                && shown >= local_day_of(last_played)
        })
    };
    let hero = c.hero(&revisit_ignored);
    if let Some(h) = &hero {
        // The page's own copy of the id outlives this borrow: take the library's.
        if let Some((&k, _)) = c.by_id.get_key_value(h.track.id.as_str()) {
            c.used.insert(k);
        }
    }
    let mut sections = Vec::new();
    sections.extend(c.continue_listening());
    let daypart_ignored = |key: &str, last_played: i64| -> Option<i64> {
        o.daypart_shown_days.get(key).copied().filter(|&shown| {
            shown >= today - rhythm::DEMOTION_DAYS
                && shown < today
                && local_day_of(last_played) < shown
        })
    };
    sections.extend(c.daypart_section(&daypart_ignored));
    sections.extend(c.worth_revisiting(&revisit_ignored));
    sections.extend(c.on_a_roll());
    sections.extend(c.worlds());
    sections.extend(c.never_played());
    ForYouPage { hero, sections }
}

/// `resumePositionMs`: where to go on with a recording. A listener who went back goes on from
/// there, not from the furthest point it had reached. A place before [MIN_RESUME_MS] is a restart
/// (Previous pressed twice restarts the recording on the way to the row before), which must not
/// cost the place that was reached.
fn resume_position_ms(event: &ListenEvent) -> i64 {
    event
        .left_at_ms
        .filter(|at| *at >= MIN_RESUME_MS)
        .unwrap_or(event.played_ms)
}

impl<'a> Ctx<'a> {
    fn stat(&self, id: &str) -> Option<&'a TrackStats> {
        self.stats.get(id)
    }

    /// The stats entries in the hero's and the revisit row's order.
    fn revisit_ranked(&self, keep: impl Fn(&str) -> bool) -> Vec<(&'a str, &'a TrackStats)> {
        let mut ranked: Vec<(&'a str, &'a TrackStats)> = self
            .stats
            .iter()
            .filter(|(id, s)| {
                keep(id)
                    && s.listens >= MIN_PLAYS_TO_COUNT
                    && s.last_played_at_ms > 0
                    && self.now_ms - s.last_played_at_ms >= self.quiet_ms
                    && s.completions >= s.skips
            })
            .map(|(id, s)| (&**id, s))
            .collect();
        let scored: HashMap<&str, f64> = ranked
            .iter()
            .map(|(id, s)| (*id, revisit_affinity_score(s)))
            .collect();
        ranked.sort_by(|a, b| {
            scored[b.0]
                .total_cmp(&scored[a.0])
                .then_with(|| b.1.completions.cmp(&a.1.completions))
                .then_with(|| cmp_id(a.0, b.0))
        });
        ranked
    }

    fn hero(&self, ignored: Ignored<'_>) -> Option<ForYouHero> {
        if let Some((track, at)) = self.interrupted() {
            return Some(ForYouHero {
                track: track.clone(),
                kicker: ForYouKicker::Resume,
                resume_at_ms: Some(at),
            });
        }
        let ranked =
            self.revisit_ranked(|id| !self.excluded.contains(id) && self.by_id.contains_key(id));
        let order = rhythm::demote_ignored((0..ranked.len()).collect(), |i: usize| {
            ignored(ranked[i].0, ranked[i].1.last_played_at_ms)
        });
        if let Some(&i) = order.first() {
            let (id, stat) = ranked[i];
            return Some(ForYouHero {
                track: self.by_id[id].clone(),
                kicker: ForYouKicker::PlayedTimes(stat.listens),
                resume_at_ms: None,
            });
        }
        // `byId.values`: one per id, in the library's order of first appearance.
        let mut seen = HashSet::new();
        let mut unheard: Vec<&'a TrackDescriptor> = self
            .library
            .iter()
            .filter(|t| seen.insert(t.id.as_str()))
            .map(|t| self.by_id[t.id.as_str()])
            .filter(|t| plays_of(self.stats, &t.id) == 0)
            .filter(|t| {
                !self.excluded.contains(t.id.as_str()) && !self.cooled.contains(t.id.as_str())
            })
            .collect();
        unheard.sort_by(|a, b| {
            b.added_at_ms
                .unwrap_or(i64::MIN)
                .cmp(&a.added_at_ms.unwrap_or(i64::MIN))
        });
        unheard.truncate(HERO_ROTATION_POOL);
        if unheard.is_empty() {
            return None;
        }
        let pick = unheard[self.day_index.rem_euclid(unheard.len() as i64) as usize];
        Some(ForYouHero {
            track: pick.clone(),
            kicker: ForYouKicker::NeverPlayed,
            resume_at_ms: None,
        })
    }

    /// `resumable`: tracks whose newest event left them unfinished past [MIN_RESUME_MS], within
    /// [RESUME_WINDOW_MS], newest first. Where each goes on from is [resume_position_ms].
    fn resumable(&self) -> Vec<&'a ListenEvent> {
        let mut seen = HashSet::new();
        self.events
            .iter()
            .filter(|e| seen.insert(e.track_id.as_str()))
            .filter(|e| {
                let duration = e.track_duration_ms.unwrap_or(0);
                !e.completed
                    && resume_position_ms(e) >= MIN_RESUME_MS
                    && duration >= MIN_RESUMABLE_DURATION_MS
                    && duration > resume_position_ms(e)
                    && self.now_ms - e.started_at_ms <= RESUME_WINDOW_MS
            })
            .map(|e| &**e)
            .collect()
    }

    fn interrupted(&self) -> Option<(&'a TrackDescriptor, i64)> {
        self.resumable()
            .into_iter()
            .find(|e| {
                !self.excluded.contains(e.track_id.as_str())
                    && self.by_id.contains_key(e.track_id.as_str())
            })
            .map(|e| (self.by_id[e.track_id.as_str()], resume_position_ms(e)))
    }

    fn mark(&mut self, id: &str) {
        if let Some((&k, _)) = self.by_id.get_key_value(id) {
            self.used.insert(k);
        } else if let Some(k) = self.world_id(id) {
            self.used.insert(k);
        }
    }

    /// A world member's id that the library does not hold (a world may name such a track).
    fn world_id(&self, id: &str) -> Option<&'a str> {
        self.o
            .worlds
            .iter()
            .flat_map(|w| w.tracks.iter())
            .find(|t| t.id == id)
            .map(|t| t.id.as_str())
    }

    fn continue_listening(&mut self) -> Option<ForYouSection> {
        let left: Vec<&'a ListenEvent> = self
            .resumable()
            .into_iter()
            .filter(|e| !self.used.contains(e.track_id.as_str()))
            .collect();
        let tracks: Vec<&'a TrackDescriptor> = left
            .iter()
            .filter_map(|e| self.by_id.get(e.track_id.as_str()).copied())
            .collect();
        let picked = cap_per_artist(&tracks, ROW_LIMIT);
        if picked.is_empty() {
            return None;
        }
        let mut left_at: HashMap<&str, i64> = HashMap::new();
        for e in &left {
            left_at
                .entry(e.track_id.as_str())
                .or_insert(resume_position_ms(e));
        }
        let cards = picked
            .iter()
            .map(|t| ForYouCard {
                resume_at_ms: left_at.get(t.id.as_str()).copied(),
                ..ForYouCard::of(t)
            })
            .collect();
        for t in &picked {
            self.mark(&t.id);
        }
        Some(ForYouSection {
            kind: ForYouSectionKind::Continue,
            cards,
            daypart: None,
            subject: None,
        })
    }

    fn daypart_section(&mut self, daypart_ignored: Ignored<'_>) -> Option<ForYouSection> {
        let hour_of = self.o.local_hour_of;
        let daypart = rhythm::daypart_of(hour_of(self.now_ms));
        if rhythm::daypart_event_count(self.events, daypart, hour_of) < rhythm::DAYPART_MIN_EVENTS {
            return None;
        }
        let affinity = rhythm::daypart_affinity(self.events, daypart, hour_of);
        let far = rhythm::wildcard(
            self.o.worlds,
            self.stats,
            self.now_ms,
            &self.used,
            self.day_index,
            &self.cooled,
        );
        let recently: HashSet<&'a str> = self
            .stats
            .iter()
            .filter(|(_, s)| self.now_ms - s.last_played_at_ms < RECENTLY_PLAYED_MS)
            .map(|(id, _)| &**id)
            .collect();
        let mut ignored: HashMap<&str, i64> = HashMap::new();
        for id in affinity.keys() {
            let last = self.stat(id).map_or(0, |s| s.last_played_at_ms);
            if let Some(day) = daypart_ignored(id, last) {
                ignored.insert(id, day);
            }
        }
        let row = rhythm::daypart_row(
            &affinity,
            &self.by_id,
            self.o.worlds,
            self.stats,
            &self.used,
            self.day_index,
            &self.cooled,
            &recently,
            &ignored,
            far.map(|w| w.pick),
        );
        if row.len() < COLLAPSE_MIN {
            return None;
        }
        let cards: Vec<ForYouCard> = row
            .iter()
            .map(|t| {
                let plays = affinity.get(t.id.as_str()).map_or(0, |a| a.plays);
                let vouch = far.filter(|w| w.pick.id == t.id).map(|w| w.anchor);
                let caption = if plays > 0 {
                    Some(ForYouCaption::PlayedBefore(plays))
                } else if let Some(v) = vouch {
                    v.title
                        .clone()
                        .or_else(|| v.artist.clone())
                        .map(ForYouCaption::LeftTurnFrom)
                } else {
                    None
                };
                ForYouCard {
                    caption,
                    ..ForYouCard::of(t)
                }
            })
            .collect();
        for t in &row {
            self.used.insert(t.id.as_str());
        }
        Some(ForYouSection {
            kind: ForYouSectionKind::Daypart,
            cards,
            daypart: Some(daypart),
            subject: None,
        })
    }

    fn worth_revisiting(&mut self, ignored: Ignored<'_>) -> Option<ForYouSection> {
        let candidates: Vec<(&'a TrackDescriptor, &'a TrackStats)> = self
            .revisit_ranked(|id| !self.used.contains(id))
            .into_iter()
            .filter_map(|(id, s)| self.by_id.get(id).map(|t| (*t, s)))
            .collect();
        let dormant: Vec<&'a TrackDescriptor> = candidates.iter().map(|(t, _)| *t).collect();
        if dormant.len() < MIN_REVISIT_TRACKS {
            return None;
        }
        let stat_of: HashMap<&str, &TrackStats> = candidates
            .iter()
            .map(|(t, s)| (t.id.as_str(), *s))
            .collect();
        let mut claimed: HashSet<&str> = HashSet::new();
        let groups = collapse_to_collections(
            &dormant,
            &self.o.playlists,
            self.o.album_keys.as_ref(),
            self.library,
            &mut claimed,
            self.by_id.len(),
        );
        let singles_in: Vec<&'a TrackDescriptor> = dormant
            .iter()
            .copied()
            .filter(|t| !claimed.contains(t.id.as_str()))
            .collect();
        let singles: Vec<ForYouCard> = cap_per_artist(&singles_in, usize::MAX)
            .into_iter()
            .map(|t| ForYouCard {
                caption: Some(ForYouCaption::PlayedBefore(
                    stat_of.get(t.id.as_str()).map_or(0, |s| s.listens),
                )),
                ..ForYouCard::of(t)
            })
            .collect();
        let rank: HashMap<&str, usize> = dormant
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id.as_str(), i))
            .collect();
        let rank_of = |card: &ForYouCard| -> usize {
            match &card.collection {
                Some(c) => c
                    .tracks
                    .iter()
                    .map(|t| rank.get(t.id.as_str()).copied().unwrap_or(usize::MAX))
                    .min()
                    .unwrap_or(usize::MAX),
                None => rank
                    .get(card.track.id.as_str())
                    .copied()
                    .unwrap_or(usize::MAX),
            }
        };
        let last_play_of = |card: &ForYouCard| -> i64 {
            match &card.collection {
                Some(c) => c
                    .tracks
                    .iter()
                    .map(|t| {
                        stat_of
                            .get(t.id.as_str())
                            .map_or(0, |s| s.last_played_at_ms)
                    })
                    .max()
                    .unwrap_or(0),
                None => stat_of
                    .get(card.track.id.as_str())
                    .map_or(0, |s| s.last_played_at_ms),
            }
        };
        let mut ordered: Vec<ForYouCard> = groups.into_iter().chain(singles).collect();
        ordered.sort_by_key(|c| rank_of(c));
        let order = rhythm::demote_ignored((0..ordered.len()).collect(), |i: usize| {
            ignored(ordered[i].impression_key(), last_play_of(&ordered[i]))
        });
        let mut slots: Vec<Option<ForYouCard>> = ordered.into_iter().map(Some).collect();
        let cards: Vec<ForYouCard> = order
            .into_iter()
            .take(ROW_LIMIT)
            .filter_map(|i| slots[i].take())
            .collect();
        if cards.is_empty() {
            return None;
        }
        for card in &cards {
            self.mark(&card.track.id);
            if let Some(c) = &card.collection {
                for t in &c.tracks {
                    self.mark(&t.id);
                }
            }
        }
        Some(ForYouSection {
            kind: ForYouSectionKind::WorthRevisiting,
            cards,
            daypart: None,
            subject: None,
        })
    }

    fn on_a_roll(&mut self) -> Option<ForYouSection> {
        let by_id = &self.by_id;
        let log_start = self.o.log_start_ms.or_else(|| {
            self.stats
                .values()
                .map(|s| s.last_played_at_ms)
                .filter(|&t| t > 0)
                .min()
        });
        let binge = rhythm::current_binge(
            self.events,
            self.now_ms,
            &|id| by_id.get(id).and_then(|t| t.artist.clone()),
            &|a| primary_artist_key_of(Some(a)),
            log_start,
        )?;
        let mut cuts = rhythm::binge_deep_cuts(
            &binge,
            self.library,
            self.events,
            self.stats,
            self.o.worlds,
            self.now_ms,
            &self.used,
            &self.cooled,
            &|a| primary_artist_key_of(Some(a)),
        );
        cuts.truncate(ROW_LIMIT);
        if cuts.len() < COLLAPSE_MIN {
            return None;
        }
        for t in &cuts {
            self.used.insert(t.id.as_str());
        }
        Some(ForYouSection {
            kind: ForYouSectionKind::OnARoll,
            cards: cuts.into_iter().map(ForYouCard::of).collect(),
            daypart: None,
            subject: Some(binge.artist_name),
        })
    }

    fn worlds(&mut self) -> Option<ForYouSection> {
        let o = self.o;
        if o.worlds.is_empty() {
            return None;
        }
        let visible: Vec<&'a LibraryWorld> = o
            .worlds
            .iter()
            .filter(|w| {
                o.include_novelty_mixes
                    || !matches!(
                        w.content,
                        LibraryWorldContent::Novelty | LibraryWorldContent::SoundEffects
                    )
            })
            .collect();
        if visible.is_empty() {
            return None;
        }
        let ranked = feedback_ranker::rank_worlds(
            &visible,
            self.stats,
            self.now_ms,
            self.quiet_ms,
            &self.excluded,
        );
        let mut affinity: Vec<(usize, f64)> = visible
            .iter()
            .enumerate()
            .map(|(i, w)| (i, world_affinity(w, self.stats)))
            .filter(|(_, a)| *a > 0.0)
            .collect();
        affinity.sort_by(|a, b| b.1.total_cmp(&a.1));
        let affinity: Vec<usize> = affinity
            .into_iter()
            .take(WORLDS_AFFINITY_SLOTS)
            .map(|(i, _)| i)
            .collect();
        let head: Vec<usize> = ranked
            .iter()
            .copied()
            .filter(|i| !affinity.contains(i))
            .take(WORLDS_KEEP_RANKED)
            .collect();
        let tail: Vec<usize> = ranked
            .iter()
            .copied()
            .filter(|i| !affinity.contains(i) && !head.contains(i))
            .collect();
        let mut sorted: Vec<usize> = affinity;
        sorted.extend(head);
        let n = tail.len() as i64;
        sorted.extend((0..n).map(|i| tail[(i + self.day_index).rem_euclid(n.max(1)) as usize]));

        let mut generic: Vec<usize> = (0..visible.len())
            .filter(|&i| visible[i].name_source == LibraryWorldNameSource::Generic)
            .collect();
        generic.sort_by(|&a, &b| {
            cmp_id(
                &visible[a].representative().id,
                &visible[b].representative().id,
            )
        });
        let generic_number: HashMap<usize, usize> = generic
            .iter()
            .enumerate()
            .map(|(n, &i)| (i, n + 1))
            .collect();

        let mut cards: Vec<ForYouCard> = Vec::new();
        for &wi in &sorted {
            let world = visible[wi];
            let eligible: Vec<&'a TrackDescriptor> = world
                .tracks
                .iter()
                .filter(|t| !self.excluded.contains(t.id.as_str()))
                .collect();
            if eligible.is_empty() {
                continue;
            }
            let ordered =
                feedback_ranker::rank_tracks(&eligible, self.stats, self.now_ms, self.quiet_ms);
            let mut anchors: Vec<&'a TrackDescriptor> = eligible
                .iter()
                .copied()
                .filter(|t| plays_of(self.stats, &t.id) > 0)
                .collect();
            anchors.sort_by(|a, b| {
                feedback_ranker::satisfaction(self.stat(&b.id))
                    .total_cmp(&feedback_ranker::satisfaction(self.stat(&a.id)))
            });
            anchors.truncate(MIX_ANCHOR_SLOTS);
            let anchor_ids: HashSet<&str> = anchors.iter().map(|t| t.id.as_str()).collect();
            let Some(cover) = ordered
                .iter()
                .copied()
                .find(|t| !self.used.contains(t.id.as_str()) && world.supports_name(t))
                .or_else(|| {
                    ordered
                        .iter()
                        .copied()
                        .find(|t| !self.used.contains(t.id.as_str()))
                })
            else {
                continue;
            };
            let mut ranked_tracks: Vec<&'a TrackDescriptor> = vec![cover];
            ranked_tracks.extend(
                anchors
                    .iter()
                    .copied()
                    .chain(
                        ordered
                            .iter()
                            .copied()
                            .filter(|t| !anchor_ids.contains(t.id.as_str())),
                    )
                    .filter(|t| t.id != cover.id),
            );
            let balanced: Vec<&'a TrackDescriptor> =
                if world.name_source == LibraryWorldNameSource::Artist {
                    ranked_tracks.into_iter().take(MIX_TRACK_LIMIT).collect()
                } else {
                    balance_mix_artists(ranked_tracks)
                };
            let mix: Vec<&'a TrackDescriptor> = if balanced.is_empty() {
                balanced
            } else {
                let mut m = vec![balanced[0]];
                m.extend(rhythm::familiarity_sandwich(
                    &balanced[1..],
                    self.stats,
                    None,
                ));
                m
            };
            let title = match world.semantic_title {
                Some(t) => o
                    .semantic_mix_labels
                    .get(&t)
                    .cloned()
                    .unwrap_or_else(|| world.name.clone()),
                None if world.name_source == LibraryWorldNameSource::Generic => {
                    if generic_number.len() == 1 {
                        o.discovery_mix_label.clone()
                    } else {
                        format!("{} {}", o.discovery_mix_label, generic_number[&wi])
                    }
                }
                None => world.name.clone(),
            };
            cards.push(ForYouCard {
                track: cover.clone(),
                caption: Some(ForYouCaption::TrackCount(mix.len())),
                collection: Some(ForYouCollection {
                    key: format!("mix:{}", world.representative().id),
                    title,
                    tracks: mix.into_iter().cloned().collect(),
                    playlist_id: None,
                }),
                resume_at_ms: None,
            });
        }
        cards.truncate(ROW_LIMIT);
        if cards.is_empty() {
            return None;
        }
        for card in &cards {
            let id = card.track.id.clone();
            self.mark(&id);
        }
        Some(ForYouSection {
            kind: ForYouSectionKind::Worlds,
            cards,
            daypart: None,
            subject: None,
        })
    }

    fn never_played(&mut self) -> Option<ForYouSection> {
        let o = self.o;
        let retired: HashSet<&str> = o.retired_discoveries.iter().map(String::as_str).collect();
        let unheard: Vec<&'a TrackDescriptor> = self
            .library
            .iter()
            .filter(|t| {
                !self.used.contains(t.id.as_str())
                    && !retired.contains(t.id.as_str())
                    && plays_of(self.stats, &t.id) == 0
            })
            .collect();
        let mut track_affinity: HashMap<&str, f64> = HashMap::new();
        for world in o.worlds {
            if !matches!(
                world.content,
                LibraryWorldContent::Music | LibraryWorldContent::Unknown
            ) {
                continue;
            }
            let score = world_affinity(world, self.stats);
            if score <= 0.0 {
                continue;
            }
            for t in &world.tracks {
                let prior = track_affinity.get(t.id.as_str()).copied().unwrap_or(0.0);
                if score > prior {
                    track_affinity.insert(t.id.as_str(), score);
                }
            }
        }
        let recent_since = self.now_ms - RECENT_ADDITION_MS;
        let trusted = add_dates_trusted(self.library, self.now_ms, o.local_day_of);
        let cooled = &self.cooled;
        let mut recent: Vec<&'a TrackDescriptor> = if trusted {
            unheard
                .iter()
                .copied()
                .filter(|t| t.added_at_ms.unwrap_or(i64::MIN) >= recent_since)
                .collect()
        } else {
            Vec::new()
        };
        recent.sort_by(|a, b| {
            cooled
                .contains(a.id.as_str())
                .cmp(&cooled.contains(b.id.as_str()))
                .then_with(|| b.added_at_ms.unwrap_or(0).cmp(&a.added_at_ms.unwrap_or(0)))
        });
        let recent_ids: HashSet<&str> = recent.iter().map(|t| t.id.as_str()).collect();
        let mut rest: Vec<&'a TrackDescriptor> = unheard
            .iter()
            .copied()
            .filter(|t| !recent_ids.contains(t.id.as_str()))
            .collect();
        rest.sort_by(|a, b| {
            let aff =
                |t: &TrackDescriptor| track_affinity.get(t.id.as_str()).copied().unwrap_or(0.0);
            cooled
                .contains(a.id.as_str())
                .cmp(&cooled.contains(b.id.as_str()))
                .then_with(|| aff(b).total_cmp(&aff(a)))
                .then_with(|| b.added_at_ms.unwrap_or(0).cmp(&a.added_at_ms.unwrap_or(0)))
        });
        let fresh = cap_per_artist(&rest, NEVER_PLAYED_WINDOW);
        let mut all = recent;
        all.extend(rhythm::fresh_rotation_order(&fresh, cooled, self.day_index));
        let picked = cap_per_artist(&all, ROW_LIMIT);
        if picked.is_empty() {
            return None;
        }
        for t in &picked {
            self.used.insert(t.id.as_str());
        }
        Some(ForYouSection {
            kind: ForYouSectionKind::NeverPlayed,
            cards: picked.into_iter().map(ForYouCard::of).collect(),
            daypart: None,
            subject: None,
        })
    }
}

/// `collapseToCollections`: a playlist, then an album, offered whole in place of its dormant
/// members once [COLLAPSE_MIN] of them went quiet together.
fn collapse_to_collections<'a>(
    dormant: &[&'a TrackDescriptor],
    playlists: &[ForYouPlaylist],
    album_keys: Option<&HashMap<String, String>>,
    library: &[TrackDescriptor],
    claimed: &mut HashSet<&'a str>,
    library_size: usize,
) -> Vec<ForYouCard> {
    let mut out = Vec::new();
    let mut dormant_by_id: HashMap<&str, &'a TrackDescriptor> = HashMap::new();
    for t in dormant {
        dormant_by_id.insert(t.id.as_str(), t);
    }
    for playlist in playlists {
        let size = playlist.track_ids.len();
        if size > COLLAPSE_MAX_PLAYLIST_TRACKS
            || (size >= COLLAPSE_SHARE_MIN_TRACKS
                && size as f64 > library_size as f64 * COLLAPSE_MAX_PLAYLIST_SHARE)
        {
            continue;
        }
        let members: Vec<&'a TrackDescriptor> = playlist
            .track_ids
            .iter()
            .filter_map(|id| dormant_by_id.get(id.as_str()).copied())
            .filter(|t| !claimed.contains(t.id.as_str()))
            .collect();
        if members.len() < COLLAPSE_MIN {
            continue;
        }
        for t in &members {
            claimed.insert(t.id.as_str());
        }
        out.push(ForYouCard {
            track: members[0].clone(),
            caption: Some(ForYouCaption::TrackCount(members.len())),
            collection: Some(ForYouCollection {
                title: playlist.name.clone(),
                tracks: members.into_iter().cloned().collect(),
                playlist_id: Some(playlist.id.clone()),
                key: format!("collection:{}", playlist.id),
            }),
            resume_at_ms: None,
        });
    }
    // The albums of the Albums page: two artists' "Greatest Hits" are two, two spellings of one
    // title are one. `groupBy` keeps the order keys first appear in.
    let mut groups: Vec<(String, Vec<&'a TrackDescriptor>)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for t in dormant {
        if claimed.contains(t.id.as_str()) {
            continue;
        }
        let album = match album_keys {
            Some(keys) => keys.get(&t.id).cloned(),
            None => written_album(t),
        };
        let Some(album) = album else {
            continue;
        };
        match index.get(&album) {
            Some(&i) => groups[i].1.push(t),
            None => {
                index.insert(album.clone(), groups.len());
                groups.push((album, vec![t]));
            }
        }
    }
    groups.retain(|(_, members)| members.len() >= COLLAPSE_MIN);
    let written = match album_keys {
        Some(keys) if !groups.is_empty() => albums_written_one_way(library, keys),
        _ => HashMap::new(),
    };
    for (album, members) in groups {
        for t in &members {
            claimed.insert(t.id.as_str());
        }
        let name = written.get(album.as_str()).unwrap_or(&album);
        out.push(ForYouCard {
            track: members[0].clone(),
            caption: Some(ForYouCaption::TrackCount(members.len())),
            collection: Some(ForYouCollection {
                key: format!("collection:{name}"),
                title: members[0].album.clone().unwrap_or_default(),
                tracks: members.into_iter().cloned().collect(),
                playlist_id: None,
            }),
            resume_at_ms: None,
        });
    }
    out
}

/// A track's album as its tags write it: `<album>|<album artist>`; `None` without a title.
fn written_album(t: &TrackDescriptor) -> Option<String> {
    let album = (t.album.as_deref()).filter(|a| !lj_library::kt::is_blank(a))?;
    let artist = match t.album_artist.as_deref() {
        Some(a) => lj_library::kt::lowercase(lj_library::kt::trim(a)),
        None => primary_artist_key(t),
    };
    Some(format!("{album}|{artist}"))
}

/// The albums of `keys` that the whole `library` writes one way ([`written_album`]), and no other
/// album the same way, with that name. Their cards are recorded under it, as they always were;
/// under the album's key the days they were already shown on would be forgotten.
fn albums_written_one_way<'k>(
    library: &[TrackDescriptor],
    keys: &'k HashMap<String, String>,
) -> HashMap<&'k str, String> {
    // `None`: several.
    let mut name_of: HashMap<&'k str, Option<String>> = HashMap::new();
    let mut album_of: HashMap<String, Option<&'k str>> = HashMap::new();
    for t in library {
        let (Some(album), Some(name)) = (keys.get(&t.id), written_album(t)) else {
            continue;
        };
        let album = album.as_str();
        let of = album_of.entry(name.clone()).or_insert(Some(album));
        if *of != Some(album) {
            *of = None;
        }
        let known = name_of.entry(album).or_insert_with(|| Some(name.clone()));
        if known.as_ref() != Some(&name) {
            *known = None;
        }
    }
    name_of
        .into_iter()
        .filter_map(|(album, name)| {
            let name = name?;
            (album_of.get(&name) == Some(&Some(album))).then_some((album, name))
        })
        .collect()
}

/// `worldAffinity`: evidence-weighted satisfaction over the strongest few plays of a region.
fn world_affinity(world: &LibraryWorld, stats: &Stats) -> f64 {
    let mut scores: Vec<f64> = world
        .tracks
        .iter()
        .filter_map(|t| {
            let s = stats.get(t.id.as_str())?;
            if s.plays <= 0 {
                return None;
            }
            Some(feedback_ranker::satisfaction(Some(s)) * fdlibm::log(1.0 + f64::from(s.plays)))
        })
        .collect();
    scores.sort_by(|a, b| b.total_cmp(a));
    let mut sum = 0.0;
    for v in scores.iter().take(WORLDS_AFFINITY_EVIDENCE) {
        sum += v;
    }
    sum
}

/// `revisitAffinityScore`.
fn revisit_affinity_score(stat: &TrackStats) -> f64 {
    let completions = f64::from(stat.completions.max(0));
    let skips = f64::from(stat.skips.max(0));
    let reliability = (2.0 + completions) / (4.0 + completions + skips);
    reliability * fdlibm::log(1.0 + completions)
}

/// `addDatesTrusted`: whether add dates say when music was added rather than when the files
/// arrived in one mass copy inside the recent window.
pub fn add_dates_trusted(
    library: &[TrackDescriptor],
    now_ms: i64,
    local_day_of: &dyn Fn(i64) -> i64,
) -> bool {
    let mut days: Vec<(i64, usize)> = Vec::new();
    let mut index: HashMap<i64, usize> = HashMap::new();
    let mut dated = 0usize;
    for t in library {
        let Some(at) = t.added_at_ms else {
            continue;
        };
        dated += 1;
        let day = local_day_of(at);
        match index.get(&day) {
            Some(&i) => days[i].1 += 1,
            None => {
                index.insert(day, days.len());
                days.push((day, 1));
            }
        }
    }
    if dated == 0 {
        return true;
    }
    // `maxBy`: the first of the largest, in first-seen order.
    let mut best = days[0];
    for &d in &days[1..] {
        if d.1 > best.1 {
            best = d;
        }
    }
    if best.1 * 2 <= library.len() {
        return true;
    }
    best.0 < local_day_of(now_ms - RECENT_ADDITION_MS)
}

/// `capPerArtist`: up to `limit`, no artist more than [MAX_PER_ARTIST] times, order kept.
pub fn cap_per_artist<'a>(
    tracks: &[&'a TrackDescriptor],
    limit: usize,
) -> Vec<&'a TrackDescriptor> {
    let mut per_artist: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::with_capacity(limit.min(tracks.len()));
    for t in tracks {
        if out.len() >= limit {
            break;
        }
        let count = per_artist.entry(primary_artist_key(t)).or_insert(0);
        if *count >= MAX_PER_ARTIST {
            continue;
        }
        *count += 1;
        out.push(*t);
    }
    out
}

/// `balanceMixArtists`: the order kept, no artist past [MIX_MAX_PER_ARTIST], no artist twice in
/// a row while another is left.
fn balance_mix_artists(tracks: Vec<&TrackDescriptor>) -> Vec<&TrackDescriptor> {
    let mut remaining: Vec<(&TrackDescriptor, String)> = tracks
        .into_iter()
        .map(|t| (t, primary_artist_key(t)))
        .collect();
    let mut per_artist: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::with_capacity(MIX_TRACK_LIMIT.min(remaining.len()));
    let mut previous: Option<String> = None;
    while out.len() < MIX_TRACK_LIMIT && !remaining.is_empty() {
        let under = |a: &String| per_artist.get(a).copied().unwrap_or(0) < MIX_MAX_PER_ARTIST;
        let selected = remaining
            .iter()
            .position(|(_, a)| under(a) && (out.is_empty() || previous.as_ref() != Some(a)))
            .or_else(|| remaining.iter().position(|(_, a)| under(a)));
        let Some(i) = selected else {
            break;
        };
        let (t, artist) = remaining.remove(i);
        *per_artist.entry(artist.clone()).or_insert(0) += 1;
        previous = Some(artist);
        out.push(t);
    }
    out
}

/// `primaryArtistKey(track)`: the first credited artist when the tags name one, else the display
/// credit cut at a collaboration marker.
pub fn primary_artist_key(track: &TrackDescriptor) -> String {
    if let Some(first) = track.artists.first() {
        let trimmed = lj_library::kt::trim(first);
        if !trimmed.is_empty() {
            return lj_library::kt::lowercase(trimmed);
        }
    }
    primary_artist_key_of(track.artist.as_deref())
}

/// `primaryArtistKey(artist)`.
pub fn primary_artist_key_of(artist: Option<&str>) -> String {
    let normalized = lj_library::kt::lowercase(lj_library::kt::trim(artist.unwrap_or("")));
    if normalized.is_empty() {
        return "<unknown>".into();
    }
    const MARKERS: [&str; 6] = [" feat.", " feat ", " featuring ", " ft.", " ft ", " with "];
    match MARKERS.iter().filter_map(|m| normalized.find(m)).min() {
        None => normalized,
        Some(cut) => lj_library::kt::trim(&normalized[..cut]).to_string(),
    }
}
