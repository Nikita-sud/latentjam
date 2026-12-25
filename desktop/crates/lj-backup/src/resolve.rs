// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/LocalBackup.kt — LocalBackupService.TrackReferenceResolver, IndexedTrack,
// NormalizedReference, MetadataKey, MetadataCandidates, normalizedBackupIdentity and
// backupDurationsNear.

//! Which track of this library a backup's reference names, by the phone's rule:
//!
//! 1. The id still names a track: taken when the reference fits it (every field it gives equal
//!    after [`crate::kt::normalized_identity`], the length within 2 s), or, for a reference that
//!    is its id alone, while every described reference of the backup fits its id's track. The
//!    length is passed over for a file of a kind it was once read wrongly for
//!    ([`length_once_misread`]) when the tags are the same and leave no doubt which song it is.
//! 2. Else the title (with the artist and album the reference gives) names one track within 2 s
//!    of the saved length, or several of which exactly one has the saved length.
//! 3. Else, on the device that made the backup (its ids trusted), the id's track if its length is
//!    within 2 s: the tags were edited since. Or, for the kinds of file of rule 1, if its title is
//!    the saved one.
//! 4. Else, on another device, the title and artist with the album left aside, if the one track
//!    they fit has none: a phone names the folder of a song without an album for one.

use std::collections::{HashMap, HashSet};

use lj_library::TrackDescriptor;

use crate::codec::TrackReference;
use crate::kt::normalized_identity;

/// The length difference two copies of one recording may show.
pub const DURATION_TOLERANCE_MS: i64 = 2_000;

/// `backupDurationsNear`, with the JVM's wrapping arithmetic.
pub fn durations_near(first: i64, second: i64) -> bool {
    if first >= second {
        second >= first.wrapping_sub(DURATION_TOLERANCE_MS)
    } else {
        first >= second.wrapping_sub(DURATION_TOLERANCE_MS)
    }
}

/// Whether `id` is the path of a file of a kind whose length an earlier version read wrongly for
/// some: a backup it made holds the wrong length. Ids are in capitals on Windows.
pub(crate) fn length_once_misread(id: &str) -> bool {
    const KINDS: [&str; 9] = [
        "aac", "aif", "aifc", "aiff", "mp3", "oga", "ogg", "opus", "wav",
    ];
    id.rsplit_once('.')
        .is_some_and(|(_, kind)| KINDS.iter().any(|k| kind.eq_ignore_ascii_case(k)))
}

struct IndexedTrack<'a> {
    track: &'a TrackDescriptor,
    title: Option<String>,
    artist: Option<String>,
    /// The artists the tags list, joined, where that is not the credit: what backups of the
    /// desktop's first versions name the song's artist by.
    listed: Option<String>,
    album: Option<String>,
}

impl IndexedTrack<'_> {
    fn has_artist(&self, artist: &Option<String>) -> bool {
        artist == &self.artist || (artist.is_some() && artist == &self.listed)
    }
}

struct NormalizedReference {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    duration_ms: Option<i64>,
}

impl NormalizedReference {
    fn new(reference: &TrackReference) -> Self {
        NormalizedReference {
            title: normalized_identity(reference.title.as_deref()),
            artist: normalized_identity(reference.artist.as_deref()),
            album: normalized_identity(reference.album.as_deref()),
            duration_ms: reference.duration_ms,
        }
    }

    fn has_identity(&self) -> bool {
        self.title.is_some()
            || self.artist.is_some()
            || self.album.is_some()
            || self.duration_ms.is_some()
    }

    /// The title, with the artist and the album: `None` without a title.
    fn key(&self) -> Option<MetadataKey> {
        Some(MetadataKey {
            title: self.title.clone()?,
            artist: self.artist.clone(),
            album: self.album.clone(),
        })
    }

    /// Whether `track`, which has this reference's id, may differ from it in length alone: a file
    /// of a kind whose length was once misread, with a title, and the same tags.
    fn differs_in_length_alone(&self, track: &IndexedTrack<'_>) -> bool {
        length_once_misread(&track.track.id.0)
            && self.title.is_some()
            && self.title == track.title
            && track.has_artist(&self.artist)
            && self.album == track.album
    }

    fn is_compatible_with(&self, track: &IndexedTrack<'_>) -> bool {
        (self.title.is_none() || self.title == track.title)
            && (self.artist.is_none() || track.has_artist(&self.artist))
            && (self.album.is_none() || self.album == track.album)
            && self.duration_ms.is_none_or(|saved| {
                track
                    .track
                    .duration_ms
                    .is_some_and(|current| durations_near(saved, current))
            })
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct MetadataKey {
    title: String,
    artist: Option<String>,
    album: Option<String>,
}

/// The library's tracks under one metadata key, sorted by length when first asked.
struct MetadataCandidates {
    tracks: Vec<usize>,
    duration_sorted: std::cell::OnceCell<Vec<(i64, usize)>>,
}

impl MetadataCandidates {
    fn unique_near(&self, indexed: &[IndexedTrack<'_>], duration_ms: Option<i64>) -> Option<usize> {
        let Some(duration) = duration_ms else {
            return (self.tracks.len() == 1).then(|| self.tracks[0]);
        };
        let sorted = self.duration_sorted.get_or_init(|| {
            let mut sorted: Vec<(i64, usize)> = self
                .tracks
                .iter()
                .filter_map(|i| indexed[*i].track.duration_ms.map(|d| (d, *i)))
                .collect();
            sorted.sort_by_key(|(d, _)| *d);
            sorted
        });
        let minimum = duration.wrapping_sub(DURATION_TOLERANCE_MS).max(0);
        let maximum = if duration > i64::MAX - DURATION_TOLERANCE_MS {
            i64::MAX
        } else {
            duration + DURATION_TOLERANCE_MS
        };
        let first = sorted.partition_point(|(d, _)| *d < minimum);
        let after_last = sorted.partition_point(|(d, _)| *d <= maximum);
        if after_last.saturating_sub(first) == 1 {
            return Some(sorted[first].1);
        }
        // Several copies within the tolerance: the one of exactly the saved length is the file the
        // reference was made from; two of that length stay unresolved.
        let exact_first = sorted.partition_point(|(d, _)| *d < duration);
        let exact_after = sorted.partition_point(|(d, _)| *d <= duration);
        (exact_after.saturating_sub(exact_first) == 1).then(|| sorted[exact_first].1)
    }
}

/// The library indexed once for a whole restore (`TrackReferenceResolver`).
pub struct Resolver<'a> {
    indexed: Vec<IndexedTrack<'a>>,
    normalized_by_id: HashMap<&'a str, NormalizedReference>,
    exact_by_id: HashMap<&'a str, usize>,
    metadata_by_key: HashMap<MetadataKey, MetadataCandidates>,
    /// The title, artist and album several references have: two songs, or two copies of one.
    shared_keys: HashSet<MetadataKey>,
    ids_preserved: bool,
    ids_trusted: bool,
}

impl<'a> Resolver<'a> {
    /// `tracks` without repeated ids (the first of each kept, as the caller's `distinctBy`).
    pub fn new(tracks: &'a [TrackDescriptor], references: &'a [TrackReference]) -> Self {
        let normalized_by_id: HashMap<&str, NormalizedReference> = references
            .iter()
            .map(|r| (&*r.original_id, NormalizedReference::new(r)))
            .collect();
        let requested: HashSet<MetadataKey> = normalized_by_id
            .values()
            .filter_map(|r| r.title.as_ref().map(|title| (r, title)))
            .flat_map(|(r, title)| {
                [r.album.clone(), None].map(|album| MetadataKey {
                    title: title.clone(),
                    artist: r.artist.clone(),
                    album,
                })
            })
            .collect();
        let indexed: Vec<IndexedTrack<'a>> = tracks
            .iter()
            .map(|track| IndexedTrack {
                track,
                title: normalized_identity(track.title.as_deref()),
                artist: normalized_identity(track.artist.as_deref()),
                listed: (track.artists.len() > 1)
                    .then(|| normalized_identity(Some(&track.artists.join(", "))))
                    .flatten()
                    .filter(|listed| {
                        Some(listed) != normalized_identity(track.artist.as_deref()).as_ref()
                    }),
                album: normalized_identity(track.album.as_deref()),
            })
            .collect();
        let mut exact_by_id: HashMap<&str, usize> = HashMap::new();
        for (index, item) in indexed.iter().enumerate() {
            let id = item.track.id.0.as_str();
            if normalized_by_id.contains_key(id) {
                // associateBy: the last track of an id wins.
                exact_by_id.insert(id, index);
            }
        }
        let mut builders: HashMap<MetadataKey, Vec<usize>> = HashMap::new();
        for (index, item) in indexed.iter().enumerate() {
            let Some(title) = &item.title else { continue };
            let mut add = |artist: Option<&String>, album: Option<&String>| {
                let key = MetadataKey {
                    title: title.clone(),
                    artist: artist.cloned(),
                    album: album.cloned(),
                };
                if requested.contains(&key) {
                    builders.entry(key).or_default().push(index);
                }
            };
            add(None, None);
            for artist in [&item.artist, &item.listed].into_iter().flatten() {
                add(Some(artist), None);
                if item.album.is_some() {
                    add(Some(artist), item.album.as_ref());
                }
            }
            if item.album.is_some() {
                add(None, item.album.as_ref());
            }
        }
        let metadata_by_key: HashMap<MetadataKey, MetadataCandidates> = builders
            .into_iter()
            .map(|(key, tracks)| {
                (
                    key,
                    MetadataCandidates {
                        tracks,
                        duration_sorted: std::cell::OnceCell::new(),
                    },
                )
            })
            .collect();
        let mut resolver = Resolver {
            indexed,
            normalized_by_id,
            exact_by_id,
            metadata_by_key,
            shared_keys: HashSet::new(),
            ids_preserved: false,
            ids_trusted: false,
        };
        let mut keys: HashSet<MetadataKey> = HashSet::new();
        for key in resolver.normalized_by_id.values().filter_map(|r| r.key()) {
            if keys.contains(&key) {
                resolver.shared_keys.insert(key);
            } else {
                keys.insert(key);
            }
        }
        resolver.ids_trusted = resolver.are_ids_trusted();
        resolver.ids_preserved = resolver.normalized_by_id.iter().all(|(id, reference)| {
            !reference.has_identity()
                || resolver
                    .exact_by_id
                    .get(id)
                    .is_some_and(|i| resolver.still_names(reference, &resolver.indexed[*i]))
        });
        resolver
    }

    fn are_ids_trusted(&self) -> bool {
        let mut held = 0usize;
        let mut fitting = 0usize;
        for (id, reference) in &self.normalized_by_id {
            if !reference.has_identity() {
                continue;
            }
            let Some(index) = self.exact_by_id.get(id) else {
                continue;
            };
            let track = &self.indexed[*index];
            // A reference that gives a length alone fits any track of that length: no evidence.
            if reference.title.is_some() && self.fits(reference, track) {
                fitting += 1;
            } else if reference.differs_in_length_alone(track) {
                // Its length may have been misread then: no evidence against the ids either.
                continue;
            }
            held += 1;
        }
        fitting > 0 && fitting * 2 >= held
    }

    /// Whether `reference` describes `track`, which has its id, on its own evidence. Without the
    /// length, title, artist and album must all be known and name one song in the backup and one
    /// in the library: an untagged file is titled by its name, and another computer has its own
    /// "Track 01.mp3".
    fn fits(&self, reference: &NormalizedReference, track: &IndexedTrack<'_>) -> bool {
        reference.is_compatible_with(track)
            || (reference.differs_in_length_alone(track)
                && reference.artist.is_some()
                && reference.album.is_some()
                && reference.key().is_some_and(|key| {
                    !self.shared_keys.contains(&key)
                        && self
                            .metadata_by_key
                            .get(&key)
                            .is_some_and(|found| found.tracks.len() == 1)
                }))
    }

    /// [`Self::fits`], or the length alone differs where the ids are this device's.
    fn still_names(&self, reference: &NormalizedReference, track: &IndexedTrack<'_>) -> bool {
        self.fits(reference, track)
            || (self.ids_trusted && reference.differs_in_length_alone(track))
    }

    /// True while the backup's ids are this device's: of the described references whose id the
    /// library holds, at least half (and at least one, with a title) still describe that track.
    pub fn ids_trusted(&self) -> bool {
        self.ids_trusted
    }

    /// Every one of `references` with the track it names here, or `None` (`resolveAll`). Those
    /// [`Self::resolve`] finds nothing for are tried once more without their album
    /// ([`Self::without_album`]); such a match that is only near in length is dropped where another
    /// reference leads to the same track, for then nothing says which of the two songs it is.
    pub fn resolve_all<'r>(
        &self,
        references: &'r [TrackReference],
    ) -> HashMap<&'r str, Option<String>> {
        let mut found: HashMap<&str, Option<String>> = references
            .iter()
            .map(|r| (&*r.original_id, self.resolve(r)))
            .collect();
        // On the device that made the backup the ids tell more.
        if self.ids_trusted {
            return found;
        }
        let loose: Vec<(&str, usize)> = found
            .iter()
            .filter(|(_, track)| track.is_none())
            .filter_map(|(id, _)| Some((*id, self.without_album(self.normalized_by_id.get(id)?)?)))
            .collect();
        let track = |index: usize| self.indexed[index].track;
        let mut claims: HashMap<String, usize> = HashMap::new();
        for id in found.values().flatten() {
            *claims.entry(id.clone()).or_insert(0) += 1;
        }
        for (_, index) in &loose {
            *claims.entry(track(*index).id.0.clone()).or_insert(0) += 1;
        }
        for (id, index) in loose {
            let same_length = track(index).duration_ms == self.normalized_by_id[id].duration_ms;
            let here = &track(index).id.0;
            if same_length || claims[here] == 1 {
                found.insert(id, Some(here.clone()));
            }
        }
        found
    }

    /// The track `reference` names if its album is left aside (`withoutAlbum`): Android files a
    /// song whose file names no album under its folder's name, which no other device gives it.
    /// Title and artist must agree and exactly one track be near in length, any album counted,
    /// and that track must have none (an album here is the file's own: two albums are two songs).
    /// A title without an artist says little: there the length must be the very same.
    fn without_album(&self, reference: &NormalizedReference) -> Option<usize> {
        reference.album.as_ref()?;
        let length = reference.duration_ms?;
        let key = MetadataKey {
            title: reference.title.clone()?,
            artist: reference.artist.clone(),
            album: None,
        };
        let index = self
            .metadata_by_key
            .get(&key)?
            .unique_near(&self.indexed, Some(length))?;
        let found = &self.indexed[index];
        let same_length = found.track.duration_ms == Some(length);
        (found.has_artist(&reference.artist)
            && found.album.is_none()
            && (same_length || found.artist.is_some()))
        .then_some(index)
    }

    /// The id of the track `reference` names here, if one does.
    fn resolve(&self, reference: &TrackReference) -> Option<String> {
        let normalized = self.normalized_by_id.get(&*reference.original_id)?;
        let exact = self.exact_by_id.get(&*reference.original_id).copied();
        if let Some(index) = exact {
            let matches = if normalized.has_identity() {
                self.still_names(normalized, &self.indexed[index])
            } else {
                self.ids_preserved
            };
            if matches {
                return Some(self.indexed[index].track.id.0.clone());
            }
        }
        if let Some(key) = normalized.key() {
            if let Some(found) = self
                .metadata_by_key
                .get(&key)
                .and_then(|c| c.unique_near(&self.indexed, normalized.duration_ms))
            {
                return Some(self.indexed[found].track.id.0.clone());
            }
        }
        // The id still names a track of the same length, or of the same title where the length may
        // have been misread, and the description singles out no other: the tags were edited after
        // the backup. Only on the device that made it.
        let here = &self.indexed[exact?];
        let same_length = normalized
            .duration_ms
            .zip(here.track.duration_ms)
            .is_some_and(|(saved, current)| durations_near(saved, current));
        let same_title = normalized.title.is_some()
            && normalized.title == here.title
            && length_once_misread(&here.track.id.0);
        (self.ids_trusted && (same_length || same_title)).then(|| here.track.id.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_near_is_symmetric_and_inclusive() {
        assert!(durations_near(1_000, 3_000));
        assert!(durations_near(3_000, 1_000));
        assert!(!durations_near(1_000, 3_001));
        assert!(durations_near(i64::MAX, i64::MAX - 2_000));
    }

    #[test]
    fn the_kinds_of_file_whose_length_was_misread() {
        for id in ["/m/a.mp3", "C:\\M\\A.OGG", "/m/b.c.aiff", "/m/a.Wav"] {
            assert!(length_once_misread(id), "{id}");
        }
        for id in ["/m/a.flac", "/m/a.m4a", "77", "/m/mp3", "/m.mp3/song", ""] {
            assert!(!length_once_misread(id), "{id}");
        }
    }
}
