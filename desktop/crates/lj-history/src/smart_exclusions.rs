// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tracks and artists the listener keeps but does not want SMART to suggest (port of
//! `SmartExclusions.kt`). File `smart_exclusions.txt`: `T:<hex of a track id>` lines sorted by id,
//! then `A:<hex of an artist>` lines sorted by the lower-cased artist (UTF-16 order), joined by
//! `\n` without a final line feed. On read the hex is decoded leniently (malformed UTF-8 becomes
//! U+FFFD); a line without a known tag or with bad hex is skipped; a blank artist is skipped.

use std::io;
use std::sync::{Mutex, PoisonError};

use crate::files::LinesStore;
use crate::kotlin;
use crate::linked::LinkedSet;
use crate::types::{TrackDescriptor, TrackId};

/// `SmartExclusionState`. Equality ignores order, as for Kotlin sets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SmartExclusionState {
    pub track_ids: LinkedSet<TrackId>,
    pub artists: LinkedSet<String>,
}

impl SmartExclusionState {
    /// True when [track] must stay out of every SMART surface (artists by display credit only).
    pub fn excludes(&self, track: &TrackDescriptor) -> bool {
        self.track_ids.contains(&track.id) || self.excludes_artist(track.artist.as_deref())
    }

    /// Artist exclusions match case-insensitively after trimming.
    pub fn excludes_artist(&self, artist: Option<&str>) -> bool {
        let Some(normalized) = artist.map(kotlin::trim).filter(|a| !a.is_empty()) else {
            return false;
        };
        self.artists
            .iter()
            .any(|it| kotlin::equals_ignore_case(it, normalized))
    }

    /// The test for every SMART surface, with artists matched by [artist_exclusion] (the engine's
    /// artist keys and credit segments). Built once per state.
    pub fn matcher<'a>(
        &'a self,
        artist_exclusion: impl FnOnce(&LinkedSet<String>) -> Box<dyn Fn(&TrackDescriptor) -> bool + 'a>,
    ) -> Box<dyn Fn(&TrackDescriptor) -> bool + 'a> {
        if self.artists.is_empty() {
            return Box::new(move |track| self.track_ids.contains(&track.id));
        }
        let by_artist = artist_exclusion(&self.artists);
        Box::new(move |track| self.track_ids.contains(&track.id) || by_artist(track))
    }

    fn normalized(&self) -> SmartExclusionState {
        let mut artists = LinkedSet::new();
        let mut seen = std::collections::HashSet::new();
        for artist in self.artists.iter() {
            let trimmed = kotlin::trim(artist);
            if trimmed.is_empty() {
                continue;
            }
            if seen.insert(kotlin::lowercase(trimmed)) {
                artists.insert(trimmed.to_owned());
            }
        }
        SmartExclusionState {
            track_ids: self
                .track_ids
                .iter()
                .filter(|id| !kotlin::is_blank(id.as_str()))
                .cloned()
                .collect(),
            artists,
        }
    }
}

fn serialize(state: &SmartExclusionState) -> Vec<String> {
    let mut tracks: Vec<&TrackId> = state.track_ids.iter().collect();
    tracks.sort_by(|a, b| kotlin::cmp_utf16(a.as_str(), b.as_str()));
    let mut artists: Vec<(&String, String)> = state
        .artists
        .iter()
        .map(|a| (a, kotlin::lowercase(a)))
        .collect();
    artists.sort_by(|a, b| kotlin::cmp_utf16(&a.1, &b.1));
    tracks
        .into_iter()
        .map(|id| format!("T:{}", kotlin::encode_hex(id.as_str())))
        .chain(
            artists
                .into_iter()
                .map(|(artist, _)| format!("A:{}", kotlin::encode_hex(artist))),
        )
        .collect()
}

fn parse(lines: &[String]) -> SmartExclusionState {
    let mut state = SmartExclusionState::default();
    for line in lines {
        // substringAfter(':', "") / substringBefore(':')
        let (tag, hex) = match line.split_once(':') {
            Some((tag, hex)) => (tag, hex),
            None => (line.as_str(), ""),
        };
        let Some(value) = kotlin::decode_hex_lenient(hex) else {
            continue;
        };
        match tag {
            // As `normalized` keeps them: a line with no id ("T" or "T:") names no track.
            "T" if !kotlin::is_blank(&value) => {
                state.track_ids.insert(TrackId::new(value));
            }
            "A" if !kotlin::is_blank(&value) => {
                state.artists.insert(value);
            }
            _ => {}
        }
    }
    state
}

struct Inner<S> {
    store: S,
    loaded: bool,
    state: SmartExclusionState,
}

/// `SmartExclusions`.
pub struct SmartExclusions<S: LinesStore> {
    inner: Mutex<Inner<S>>,
}

impl<S: LinesStore> SmartExclusions<S> {
    pub fn new(store: S) -> Self {
        SmartExclusions {
            inner: Mutex::new(Inner {
                store,
                loaded: false,
                state: SmartExclusionState::default(),
            }),
        }
    }

    /// The state as last published (empty before the first load).
    pub fn state(&self) -> SmartExclusionState {
        self.inner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .state
            .clone()
    }

    pub fn load(&self) -> io::Result<SmartExclusionState> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        Self::ensure_loaded(&mut inner)?;
        Ok(inner.state.clone())
    }

    fn ensure_loaded(inner: &mut Inner<S>) -> io::Result<()> {
        if !inner.loaded {
            let lines = inner.store.read()?;
            inner.state = parse(&lines);
            inner.loaded = true;
        }
        Ok(())
    }

    fn update(
        &self,
        transform: impl FnOnce(&SmartExclusionState) -> SmartExclusionState,
    ) -> io::Result<()> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        Self::ensure_loaded(&mut inner)?;
        let next = transform(&inner.state);
        if next == inner.state {
            return Ok(());
        }
        // A failed write leaves the state as it was.
        inner.store.write(&serialize(&next))?;
        inner.state = next;
        Ok(())
    }

    pub fn exclude_track(&self, id: &TrackId) -> io::Result<()> {
        self.update(|state| {
            let mut next = state.clone();
            next.track_ids.insert(id.clone());
            next
        })
    }

    pub fn include_track(&self, id: &TrackId) -> io::Result<()> {
        self.update(|state| {
            let mut next = state.clone();
            next.track_ids.remove(id);
            next
        })
    }

    pub fn exclude_artist(&self, artist: &str) -> io::Result<()> {
        let normalized = kotlin::trim(artist);
        if normalized.is_empty() {
            return Ok(());
        }
        self.update(|state| {
            let mut next = state.clone();
            if !state
                .artists
                .iter()
                .any(|it| kotlin::equals_ignore_case(it, normalized))
            {
                next.artists.insert(normalized.to_owned());
            }
            next
        })
    }

    pub fn include_artist(&self, artist: &str) -> io::Result<()> {
        let normalized = kotlin::trim(artist);
        if normalized.is_empty() {
            return Ok(());
        }
        self.update(|state| SmartExclusionState {
            track_ids: state.track_ids.clone(),
            artists: state
                .artists
                .iter()
                .filter(|it| !kotlin::equals_ignore_case(it, normalized))
                .cloned()
                .collect(),
        })
    }

    pub fn clear(&self) -> io::Result<()> {
        self.update(|_| SmartExclusionState::default())
    }

    /// Replaces both sets in one durable write (local backup restore).
    pub fn replace(&self, state: &SmartExclusionState) -> io::Result<()> {
        self.update(|_| state.normalized())
    }

    /// Adds [imported] to both sets in one locked step (a restore that merges).
    pub fn merge(&self, imported: &SmartExclusionState) -> io::Result<()> {
        self.update(|state| {
            let mut next = state.clone();
            for id in imported.track_ids.iter() {
                next.track_ids.insert(id.clone());
            }
            for artist in imported.artists.iter() {
                next.artists.insert(artist.clone());
            }
            next.normalized()
        })
    }
}
