// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The app side of the personal layer, the pure parts: `PersonalModelCache` (port of
//! `composeApp/.../PersonalHistory.kt`), and from `EngineNextTrackChooser.kt` `smartHistoryFor`,
//! the construction of `PersonalInputs` and the library it is built over; from `AppPageModels.kt`
//! `smartPersonalPlaylists` / `smartCompanionMemberships` (which playlists feed the personal term
//! and which are "keep together" groups).
//!
//! The chooser's plan caching and orchestration stay with the later integration; so does
//! `PersonalSignals` (the in-memory pick-surface and personal-changed annotations of new listens).

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use lj_history::history::{HistoryStore, ListeningHistory};
use lj_history::kotlin::{cmp_utf16, java_string_hash};
use lj_history::normalization::join_resumed;
use lj_history::personal::personal_listen;
use lj_history::time::LocalOffset;
use lj_history::types::{ListenEvent, TrackId};

use super::evidence::personal_track;
use super::model::{PersonalModel, PersonalTrack};
use super::term::{PersonalChangedSink, PersonalInputs, RecencyMode};
use super::types::{SmartHistoryEvent, SmartPlaylist, TrackDescriptor};

/// `SMART_HISTORY_LIMIT`: how many recent listens [smart_history_for] projects.
pub const SMART_HISTORY_LIMIT: usize = 10_000;

/// The pure core of `smartHistoryFor`: [recent] is `history.recentListens(limit)` (newest first,
/// resumed halves joined); the result is oldest first with [current] appended as the latest
/// positive intent at `max(clock, newest start + 1)`.
pub fn smart_history_from_recent(
    recent: &[Arc<ListenEvent>],
    current: &TrackId,
    clock_ms: i64,
) -> Vec<SmartHistoryEvent> {
    let mut observed: Vec<SmartHistoryEvent> = recent
        .iter()
        .rev()
        .map(|event| SmartHistoryEvent {
            track_id: event.track_id.clone(),
            started_at_ms: event.started_at_ms,
            played_fraction: played_fraction(event),
            completed: event.completed,
            skipped: event.skipped,
        })
        .collect();
    let newest = observed.last().map_or(i64::MIN, |e| e.started_at_ms);
    let now = clock_ms.max(newest.wrapping_add(1));
    observed.push(SmartHistoryEvent {
        track_id: current.clone(),
        started_at_ms: now,
        played_fraction: 1.0,
        completed: true,
        skipped: false,
    });
    observed
}

/// The fraction `smartHistoryFor` reports for a listen: played over duration clamped to [0, 1]
/// when the duration is known, else 1 completed, 0 skipped, 0.5 otherwise.
pub fn played_fraction(event: &ListenEvent) -> f32 {
    match event.track_duration_ms {
        Some(duration) if duration > 0 => {
            let f = (event.played_ms as f64 / duration as f64) as f32;
            super::kt::coerce_in_f32(f, 0.0, 1.0)
        }
        _ => {
            if event.completed {
                1.0
            } else if event.skipped {
                0.0
            } else {
                0.5
            }
        }
    }
}

/// `smartHistoryFor`: the private history log projected into SMART's events, the current track
/// appended at `max(clock, newest start + 1)`.
pub fn smart_history_for<S: HistoryStore>(
    history: &ListeningHistory<S>,
    current: &TrackId,
    clock_ms: i64,
) -> lj_history::Result<Vec<SmartHistoryEvent>> {
    let recent = history.recent_listens(SMART_HISTORY_LIMIT)?;
    Ok(smart_history_from_recent(&recent, current, clock_ms))
}

/// The library the chooser builds the personal model over: SMART's library, or when that is
/// empty the candidates plus the current track (`library().ifEmpty { candidates + current }`).
pub fn personal_library(
    library: &[TrackDescriptor],
    candidates: &[TrackDescriptor],
    current: &TrackDescriptor,
) -> Vec<TrackDescriptor> {
    if !library.is_empty() {
        return library.to_vec();
    }
    let mut out = candidates.to_vec();
    out.push(current.clone());
    out
}

/// The chooser's `PersonalInputs`: none with "Learn from my habits" off or without a model (the
/// shipped chain, CORE); else the model with the hearts (the favourites' ids in their order, when
/// favourites are used), the unmarked playlists, the novelty recency and the artist term setting.
pub fn chooser_personal_inputs(
    learn_from_habits: bool,
    model: Option<Arc<PersonalModel>>,
    use_favourites: bool,
    favourites: &[TrackId],
    personal_playlists: &[Vec<TrackId>],
    artist_term: bool,
    on_personal_changed: Option<PersonalChangedSink>,
) -> Option<PersonalInputs> {
    if !learn_from_habits {
        return None;
    }
    let model = model?;
    let hearts = if use_favourites {
        let mut seen = HashSet::new();
        favourites
            .iter()
            .filter(|id| seen.insert(*id))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let playlists = personal_playlists
        .iter()
        .map(|p| {
            let mut seen = HashSet::new();
            p.iter().filter(|id| seen.insert(*id)).cloned().collect()
        })
        .collect();
    Some(PersonalInputs {
        model,
        hearts,
        playlists,
        recency: RecencyMode::Novelty,
        on_personal_changed,
        artist_term,
    })
}

/// `smartUserPlaylists`: every playlist's ordered ids; one-track lists share nothing.
pub fn smart_user_playlists<'a>(
    playlists: impl IntoIterator<Item = &'a SmartPlaylist>,
) -> Vec<Vec<TrackId>> {
    playlists
        .into_iter()
        .map(|p| p.track_ids.iter().map(TrackId::new).collect::<Vec<_>>())
        .filter(|ids| ids.iter().collect::<HashSet<_>>().len() >= 2)
        .collect()
}

/// `smartPersonalPlaylists`: the playlists the chain's personal term reads, the unmarked ones (a
/// marked one acts only through keep together).
pub fn smart_personal_playlists(playlists: &[SmartPlaylist]) -> Vec<Vec<TrackId>> {
    smart_user_playlists(playlists.iter().filter(|p| !p.include_in_smart))
}

/// `smartCompanionMemberships`: the marked playlists as keep-together groups, each its distinct
/// ids sorted (`String.compareTo`), one-track and identical groups dropped, in canonical order.
pub fn smart_companion_memberships(playlists: &[SmartPlaylist]) -> Vec<Vec<TrackId>> {
    let mut normalized: Vec<Vec<String>> = Vec::new();
    for playlist in playlists.iter().filter(|p| p.include_in_smart) {
        let mut seen = HashSet::new();
        let mut ids: Vec<String> = playlist
            .track_ids
            .iter()
            .filter(|id| seen.insert(id.as_str()))
            .cloned()
            .collect();
        ids.sort_by(|a, b| cmp_utf16(a, b));
        if ids.len() >= 2 && !normalized.contains(&ids) {
            normalized.push(ids);
        }
    }
    normalized.sort_by(|left, right| {
        for i in 0..left.len().min(right.len()) {
            let c = cmp_utf16(&left[i], &right[i]);
            if c != Ordering::Equal {
                return c;
            }
        }
        left.len().cmp(&right.len())
    });
    normalized
        .into_iter()
        .map(|ids| ids.iter().map(TrackId::new).collect())
        .collect()
}

/// The listener's calendar day of a time in the device's zone (`localTimePoint(it).epochDay`).
pub fn device_local_day(offset: Arc<dyn LocalOffset>) -> impl Fn(i64) -> i64 + Send + Sync {
    move |ms| offset.time_point(ms).epoch_day
}

/// Why a cache build gave no model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildFailure {
    /// The build did not fit in memory (Android's `OutOfMemoryError`): the cache plans without the
    /// personal term and waits for the history or library to move on.
    OutOfMemory,
    /// Any other failure is a bug and is passed on.
    Bug(String),
}

impl fmt::Display for BuildFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildFailure::OutOfMemory => write!(f, "out of memory"),
            BuildFailure::Bug(message) => write!(f, "{message}"),
        }
    }
}

/// What [PersonalModelCache::model] can fail with.
#[derive(Debug)]
pub enum CacheError {
    /// The history could not be read.
    History(lj_history::Error),
    /// A failure that was not memory (a bug), passed on as Kotlin rethrows it.
    Bug(String),
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CacheError::History(e) => write!(f, "history: {e}"),
            CacheError::Bug(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for CacheError {}

/// A track's artist keys as SMART's chain reads them (`artistKeysOf`), or why it could not say.
pub type ArtistKeysOf =
    Box<dyn Fn(&TrackDescriptor) -> Result<Vec<String>, BuildFailure> + Send + Sync>;
/// `songVersionKey(track, artistKey, v2 = true)` (see [super::evidence::SongVersionKey]).
pub type SongVersionKeyFn = Box<dyn Fn(&TrackDescriptor, &str) -> String + Send + Sync>;

/// `PersonalModelCache`: SMART's personal evidence as a cache of the listening history, rebuilt
/// when the log, the library or the local day changes, never stored. A build that did not fit in
/// memory is not retried until the history grows by a quarter, shrinks, or the library changes;
/// the Statistics page's builds keep their own such memory. Callers serialise access (`&mut self`
/// stands for the Kotlin mutex).
pub struct PersonalModelCache {
    artist_keys_of: ArtistKeysOf,
    song_version_key: SongVersionKeyFn,
    local_day: Box<dyn Fn(i64) -> i64 + Send + Sync>,
    clock: Box<dyn Fn() -> i64 + Send + Sync>,
    stamp: Option<[i64; 5]>,
    model: Arc<PersonalModel>,
    failed_events: i64,
    failed_library_hash: i64,
    display_failed_events: i64,
    display_failed_library_hash: i64,
}

impl PersonalModelCache {
    /// `PersonalModelCache(history, artistKeysOf, localDay, clock)`; the history is passed to
    /// [model](Self::model), the version key is the text module's.
    pub fn new(
        artist_keys_of: ArtistKeysOf,
        song_version_key: SongVersionKeyFn,
        local_day: Box<dyn Fn(i64) -> i64 + Send + Sync>,
        clock: Box<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        PersonalModelCache {
            artist_keys_of,
            song_version_key,
            local_day,
            clock,
            stamp: None,
            model: Arc::new(PersonalModel::empty()),
            failed_events: -1,
            failed_library_hash: 0,
            display_failed_events: -1,
            display_failed_library_hash: 0,
        }
    }

    /// `model`: the model, or none when building it did not fit in memory.
    pub fn model<S: HistoryStore>(
        &mut self,
        history: &ListeningHistory<S>,
        library: &[TrackDescriptor],
        for_display: bool,
    ) -> Result<Option<Arc<PersonalModel>>, CacheError> {
        let events = history.all_events().map_err(CacheError::History)?;
        let library_hash = library_hash(library);
        let now_ms = (self.clock)();
        let newest = events.iter().map(|e| e.started_at_ms).max();
        let size = events.len() as i64;
        let now = [
            size,
            newest.unwrap_or(0),
            library.len() as i64,
            library_hash,
            (self.local_day)(now_ms),
        ];
        if Some(now) != self.stamp {
            let within = |failed: i64| size >= failed && size < failed + failed / 4;
            if self.failed_events >= 0
                && library_hash == self.failed_library_hash
                && within(self.failed_events)
            {
                return Ok(None);
            }
            if for_display
                && self.display_failed_events >= 0
                && library_hash == self.display_failed_library_hash
                && within(self.display_failed_events)
            {
                return Ok(None);
            }
            match self.build(&events, library, now_ms.max(newest.unwrap_or(0))) {
                Ok(model) => self.model = Arc::new(model),
                Err(BuildFailure::OutOfMemory) => {
                    if for_display {
                        self.display_failed_events = size;
                        self.display_failed_library_hash = library_hash;
                    } else {
                        self.failed_events = size;
                        self.failed_library_hash = library_hash;
                    }
                    self.stamp = None;
                    self.model = Arc::new(PersonalModel::empty());
                    return Ok(None);
                }
                Err(BuildFailure::Bug(message)) => return Err(CacheError::Bug(message)),
            }
            self.failed_events = -1;
            self.display_failed_events = -1;
            self.stamp = Some(now);
        }
        Ok(Some(Arc::clone(&self.model)))
    }

    fn build(
        &self,
        events: &[Arc<ListenEvent>],
        library: &[TrackDescriptor],
        now_ms: i64,
    ) -> Result<PersonalModel, BuildFailure> {
        let mut sorted = events.to_vec();
        sorted.sort_by_key(|e| e.started_at_ms);
        let listens: Vec<_> = join_resumed(&sorted)
            .iter()
            .map(|e| personal_listen(e))
            .collect();
        let mut tracks: Vec<PersonalTrack> = Vec::with_capacity(library.len());
        for t in library {
            let artists = (self.artist_keys_of)(t)?;
            tracks.push(personal_track(t, artists, &*self.song_version_key));
        }
        Ok(PersonalModel::build(
            &listens,
            &tracks,
            &*self.local_day,
            Some(now_ms),
        ))
    }
}

/// The cache's library hash: `hash * 31 + id.hashCode()` over the library, in Long arithmetic.
pub fn library_hash(library: &[TrackDescriptor]) -> i64 {
    library.iter().fold(0i64, |h, t| {
        h.wrapping_mul(31)
            .wrapping_add(i64::from(java_string_hash(t.id.as_str())))
    })
}
