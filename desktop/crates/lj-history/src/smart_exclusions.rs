// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tracks and artists the listener keeps but does not want SMART to suggest (port of
//! `SmartExclusions.kt`). File `smart_exclusions.txt`: `T:<hex of a track id>` lines sorted by id,
//! then `A:<hex of an artist>` lines sorted by the lower-cased artist (UTF-16 order), joined by
//! `\n` without a final line feed. On read the hex is decoded leniently (malformed UTF-8 becomes
//! U+FFFD). A line this build reads as no exclusion (one without a known tag, with bad hex or with
//! a blank value: a later build's, or one damaged) is kept as it was read and written back after
//! the exclusions by every write, as the history and the heart times keep theirs; only [clear]
//! (SmartExclusions::clear), which empties the list on purpose, removes such lines.

use std::io;
use std::sync::{Mutex, PoisonError};

pub use lj_library::name_key::is_same_name;
use lj_library::name_key::name_key;
use lj_tags::text_repair::TextRepair;

use crate::files::{changed_meanwhile, LinesStore, SinceRead, CHANGE_ATTEMPTS};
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

    /// Artist exclusions match in any spelling of the name.
    pub fn excludes_artist(&self, artist: Option<&str>) -> bool {
        let Some(normalized) = artist.map(kotlin::trim).filter(|a| !a.is_empty()) else {
            return false;
        };
        self.artists.iter().any(|it| is_same_name(it, normalized))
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
        SmartExclusionState {
            track_ids: self
                .track_ids
                .iter()
                .filter(|id| !kotlin::is_blank(id.as_str()))
                .cloned()
                .collect(),
            artists: one_row_each(self.artists.iter()),
        }
    }
}

/// One row an artist: the first spelling stays, a second of the same name adds nothing, as the
/// row hides every spelling. A name an older tagger garbled is the one the library shows.
fn one_row_each<'a>(names: impl Iterator<Item = &'a String>) -> LinkedSet<String> {
    let mut seen = std::collections::HashSet::new();
    names
        .map(|name| kotlin::trim(&TextRepair::repair(name)).to_owned())
        .filter(|name| seen.insert(name_key(Some(name)).unwrap_or_else(|| name.clone())))
        .filter(|name| !name.is_empty())
        .collect()
}

fn serialize(state: &SmartExclusionState, unread: &[String]) -> Vec<String> {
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
        .chain(unread.iter().cloned())
        .collect()
}

/// The exclusions [lines] name, and the lines that name none (empty ones aside), in file order.
fn parse(lines: &[String]) -> (SmartExclusionState, Vec<String>) {
    let mut state = SmartExclusionState::default();
    let mut unread = Vec::new();
    for line in lines {
        if line.trim().is_empty() {
            continue;
        }
        // substringAfter(':', "") / substringBefore(':')
        let (tag, hex) = match line.split_once(':') {
            Some((tag, hex)) => (tag, hex),
            None => (line.as_str(), ""),
        };
        let Some(value) = kotlin::decode_hex_lenient(hex) else {
            unread.push(line.clone());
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
            _ => unread.push(line.clone()),
        }
    }
    // An earlier version kept a row for each spelling of one name.
    state.artists = one_row_each(state.artists.iter());
    (state, unread)
}

/// The lines of [lines] that name no exclusion and that the store keeps as they are, in file
/// order (empty ones aside): what a backup carries of the file beyond the exclusions.
pub fn unread_lines(lines: &[String]) -> Vec<String> {
    parse(lines).1
}

struct Inner<S> {
    store: S,
    loaded: bool,
    state: SmartExclusionState,
    /// The file's lines that name no exclusion, written back after them (see the module).
    unread: Vec<String>,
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
                unread: Vec::new(),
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

    /// The exclusions as the store holds them: read again when another writer changed them since
    /// the last read (one `stat` of the file when none did).
    pub fn load(&self) -> io::Result<SmartExclusionState> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.loaded && inner.store.since_read()? == SinceRead::Changed {
            Self::reread(&mut inner)?;
        }
        Self::ensure_loaded(&mut inner)?;
        Ok(inner.state.clone())
    }

    fn ensure_loaded(inner: &mut Inner<S>) -> io::Result<()> {
        if !inner.loaded {
            Self::reread(inner)?;
            inner.loaded = true;
        }
        Ok(())
    }

    /// The exclusions and the unread lines as the store holds them now; a failed read keeps
    /// those held.
    fn reread(inner: &mut Inner<S>) -> io::Result<()> {
        let lines = inner.store.read()?;
        (inner.state, inner.unread) = parse(&lines);
        Ok(())
    }

    /// Makes [transform] on the exclusions as the store holds them now: read again first when
    /// another writer changed them since, and made again when one comes in before the write
    /// lands. A failed write leaves the state as it was.
    fn update(
        &self,
        transform: impl Fn(&SmartExclusionState) -> SmartExclusionState,
    ) -> io::Result<()> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        Self::ensure_loaded(&mut inner)?;
        for _ in 0..CHANGE_ATTEMPTS {
            if inner.store.since_read()? == SinceRead::Changed {
                Self::reread(&mut inner)?;
            }
            let next = transform(&inner.state);
            if next == inner.state {
                return Ok(());
            }
            let lines = serialize(&next, &inner.unread);
            if inner.store.write_if_unchanged(&lines)? {
                inner.state = next;
                return Ok(());
            }
        }
        Err(changed_meanwhile())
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
            if !state.artists.iter().any(|it| is_same_name(it, normalized)) {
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
                .filter(|it| !is_same_name(it, normalized))
                .cloned()
                .collect(),
        })
    }

    /// Empties the list, the lines this build cannot read included. A list that looks empty is
    /// looked at again first (one `stat`): another writer may have filled it since it was read.
    pub fn clear(&self) -> io::Result<()> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        Self::ensure_loaded(&mut inner)?;
        let empty = SmartExclusionState::default();
        let empty_as_read = |inner: &Inner<S>| inner.state == empty && inner.unread.is_empty();
        if empty_as_read(&inner) {
            if inner.store.since_read()? == SinceRead::Changed {
                Self::reread(&mut inner)?;
            }
            if empty_as_read(&inner) {
                return Ok(());
            }
        }
        inner.store.write(&serialize(&empty, &[]))?;
        inner.state = empty;
        inner.unread.clear();
        Ok(())
    }

    /// Replaces both sets in one durable write (local backup restore). The lines this build cannot
    /// read stay.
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
