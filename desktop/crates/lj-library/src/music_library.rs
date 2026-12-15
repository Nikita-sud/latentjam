// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/MusicLibrary.kt, the platform-free part: the scan result types, the
// "provably missing" rule and the port a platform implements (synchronous here; Kotlin's is
// `suspend`). Left out: `supersededChanges` (a Kotlin StateFlow), `coverSaved`/`coverKept`
// (Android MediaStore cover bookkeeping) and the Koin module.

use std::collections::{HashMap, HashSet};
use std::io;

use crate::track::{TrackDescriptor, TrackId};

/// A user-manageable place from which LatentJam discovers music.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibrarySource {
    /// Stable platform-owned identity. Never shown directly to the user.
    pub id: String,
    /// Human-readable folder or collection name; `None` is the platform's unnamed root.
    pub name: Option<String>,
    /// Number of currently discoverable tracks in this source.
    pub track_count: i32,
    /// Disabled sources stay on the device but disappear from LatentJam.
    pub enabled: bool,
    /// Some platform collections are informational and cannot be toggled.
    pub can_toggle: bool,
}

/// Rows produced by one library scan and whether the source was read completely. Only a complete
/// snapshot may be used as evidence that previously indexed rows disappeared.
#[derive(Clone, Debug, PartialEq)]
pub struct LibraryScan {
    pub tracks: Vec<TrackDescriptor>,
    pub complete: bool,
    /// False when the source gave no answer at all: `tracks` then says nothing about the library.
    pub answered: bool,
    /// Songs the source holds that `tracks` leaves out because the listener hid them or switched
    /// their source off. They are on the device.
    pub not_shown: HashSet<TrackId>,
}

impl LibraryScan {
    /// Kotlin's defaults: answered, nothing hidden.
    pub fn new(tracks: Vec<TrackDescriptor>, complete: bool) -> LibraryScan {
        LibraryScan {
            tracks,
            complete,
            answered: true,
            not_shown: HashSet::new(),
        }
    }
}

/// A track whose file is `gone`, and the copy of it that took its place.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SupersededTrack {
    pub gone: TrackId,
    pub successor: TrackId,
}

/// [`LibraryScan::not_shown`] for a scan that found `known` and lists `shown` of them.
pub fn not_shown_ids<'a>(
    known: impl IntoIterator<Item = &'a TrackDescriptor>,
    shown: &[TrackDescriptor],
) -> HashSet<TrackId> {
    let listed: HashSet<&TrackId> = shown.iter().map(|t| &t.id).collect();
    known
        .into_iter()
        .filter(|t| !listed.contains(&t.id))
        .map(|t| t.id.clone())
        .collect()
}

/// The missing-track rule: an id is missing when no source holds it (`present`) and the source
/// that would hold it answered in full. Nothing is missing when no source answered with a single
/// track. In `ids` order, without repeats (Kotlin's `LinkedHashSet`).
pub fn provably_missing(
    ids: &[TrackId],
    present: &HashSet<TrackId>,
    answered: &dyn Fn(&TrackId) -> bool,
) -> Vec<TrackId> {
    if present.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    ids.iter()
        .filter(|id| !present.contains(*id) && answered(id))
        .filter(|id| seen.insert((*id).clone()))
        .cloned()
        .collect()
}

/// Whether any of `ids` is still a file on the device, as far as `present` can say: false only
/// when every one of them is provably gone. The missing ids come without repeats, so they are
/// counted against the distinct ids: a gone track named twice is still gone.
pub fn any_still_on_device(ids: &[TrackId], present: &HashSet<TrackId>) -> bool {
    !ids.is_empty()
        && provably_missing(ids, present, &|_| true).len()
            < ids.iter().collect::<HashSet<_>>().len()
}

/// Read-only port onto the device's music collection (Kotlin's `MusicLibrary`, synchronous).
pub trait MusicLibrary {
    /// One visible-library scan and whether its source completed.
    fn scan(&mut self) -> io::Result<LibraryScan> {
        Ok(LibraryScan::new(self.tracks()?, true))
    }

    /// Asks the platform's media index to take in music it has not indexed yet.
    fn index_new_files(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Every music track currently visible to the app.
    fn tracks(&mut self) -> io::Result<Vec<TrackDescriptor>>;

    /// Every discoverable track, hidden ones and disabled sources' included (first of each id).
    fn all_known_tracks(&mut self) -> io::Result<Vec<TrackDescriptor>> {
        let mut all = self.tracks()?;
        all.extend(self.hidden_tracks()?);
        let mut seen = HashSet::new();
        all.retain(|t| seen.insert(t.id.clone()));
        Ok(all)
    }

    /// Which of `ids` are certainly not on this device. The default reports nothing.
    fn missing_track_ids(&mut self, _ids: &[TrackId]) -> io::Result<HashSet<TrackId>> {
        Ok(HashSet::new())
    }

    /// Learns relocation evidence; never changes a published track's id.
    fn remember_track_identities(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Tracks whose files were moved by copy-and-delete. The default knows of none.
    fn superseded_tracks(&mut self) -> io::Result<Vec<SupersededTrack>> {
        Ok(Vec::new())
    }

    /// `tracks` were acted on and are not reported again.
    fn forget_superseded(&mut self, _tracks: &[SupersededTrack]) -> io::Result<()> {
        Ok(())
    }

    /// This source can keep an id while recovering a moved file under a new location.
    fn preserves_relocated_track_ids(&self) -> bool {
        false
    }

    /// Absolute file paths for `ids`, for M3U export. Best effort; empty where unknown.
    fn file_paths(&mut self, _ids: &[TrackId]) -> io::Result<HashMap<TrackId, String>> {
        Ok(HashMap::new())
    }

    /// Hides tracks in LatentJam without touching their files.
    fn hide(&mut self, track_ids: &[TrackId]) -> io::Result<()>;

    /// Makes hidden tracks visible again.
    fn unhide(&mut self, track_ids: &[TrackId]) -> io::Result<()>;

    /// Tracks hidden only inside LatentJam, with their last readable metadata.
    fn hidden_tracks(&mut self) -> io::Result<Vec<TrackDescriptor>>;

    /// Every app-only hidden id, in first-seen order.
    fn hidden_track_ids(&mut self) -> io::Result<Vec<TrackId>> {
        let mut seen = HashSet::new();
        Ok(self
            .hidden_tracks()?
            .into_iter()
            .map(|t| t.id)
            .filter(|id| seen.insert(id.clone()))
            .collect())
    }

    fn has_hidden_tracks(&mut self) -> io::Result<bool>;

    fn unhide_all(&mut self) -> io::Result<()>;

    /// Replaces the app-only hidden set.
    fn replace_hidden(&mut self, track_ids: &[TrackId]) -> io::Result<()> {
        self.unhide_all()?;
        self.hide(track_ids)
    }

    /// Sources known to the platform, with their current visibility.
    fn sources(&mut self) -> io::Result<Vec<LibrarySource>>;

    fn set_source_enabled(&mut self, source_id: &str, enabled: bool) -> io::Result<()>;

    /// What the system calls each storage volume, by the id `storage_volume` holds.
    fn storage_volume_names(&mut self) -> io::Result<HashMap<String, String>> {
        Ok(HashMap::new())
    }
}
