// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/PlaylistM3u.kt (matchM3uEntries and its helpers). The desktop adds whole-path
// steps in front of the phone's (it knows the playlist's folder and every track's path), reports
// why a row found nothing, and refuses streams instead of guessing from their last segment.

//! Finding the library track each playlist row names, with the evidence it was found by.
//!
//! The steps, strongest evidence first:
//!
//! 1. exact local identity: a `#LATENTJAM-TRACK-ID` hint or a `latentjam:track-id:` locator;
//! 2. the exact path, a relative row resolved against the playlist's folder ([`MatchKind::ExactPath`]);
//! 3. the same path as the system compares paths: case aside on Windows and macOS, the Unicode
//!    form aside on macOS ([`MatchKind::NormalizedPath`]);
//! 4. the file path matched by the longest run of trailing names, ignoring case and Unicode form:
//!    another machine names the same file under its own root, so the root is never compared,
//!    but the file name always is ([`MatchKind::FolderAndName`] when a folder agrees too);
//! 5. EXTINF artist + title ([`MatchKind::Tags`]);
//! 6. a file name whose folder disagrees with the row's ([`MatchKind::FileName`]);
//! 7. the file name's stem, then the EXTINF title, against tag titles ([`MatchKind::Title`]).
//!
//! Every step resolves duplicates by exact whole-second duration (then by the row's `#EXTALB`)
//! or not at all, never by library order.
//!
//! One confidence rule holds at every step. A path or locator that names a file with its folder
//! *names* a track: that is the file any player would play for the row, and the EXTINF line is
//! only its label, so it is not consulted. This app's own id names a track only on the machine
//! that wrote it, so it alone is checked against the row. Every other match is a *guess*, and
//! the row's own EXTINF can rule a guess out: a duration more than 2 seconds off the track's
//! rules out any guess, and an artist other than the track's (case aside) rules out a guess made
//! from tags. A ruled-out track is not accepted by that step or any later one; the next step may
//! still find another. Missing evidence contradicts nothing.

use std::borrow::{Borrow, Cow};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::kt;
use crate::track::{TrackDescriptor, TrackId};

use super::parse::{LineFlaw, M3uEntry};
use super::path::{
    canonical, canonical_storage_root, classify_locator, FilePath, Locator, PathRoot, Platform,
};

/// How far apart, in whole seconds, an EXTINF duration and a track may be before a guessed track
/// is taken for another song. Exporters round or truncate.
const GUESS_DURATION_SLACK_SECONDS: i64 = 2;

/// The evidence a row found its track by, strongest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MatchKind {
    /// This app's own track id, written by its export.
    PrivateId,
    /// The path itself.
    ExactPath,
    /// The path as the system compares paths (case or Unicode form aside).
    NormalizedPath,
    /// The file name and at least the folder holding it, under another root.
    FolderAndName,
    /// The EXTINF artist and title.
    Tags,
    /// The file name alone.
    FileName,
    /// The file name's stem or the EXTINF title, as a tag title.
    Title,
}

/// How sure a match is, for a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Confidence {
    /// The row names the file (or this app's id for it).
    Certain,
    /// The folder and name agree from another root, or the artist and title agree.
    Strong,
    /// A file name or a title alone, which nothing in the row contradicted.
    Guess,
}

impl MatchKind {
    /// Every kind, strongest first.
    pub const ALL: [MatchKind; 7] = [
        MatchKind::PrivateId,
        MatchKind::ExactPath,
        MatchKind::NormalizedPath,
        MatchKind::FolderAndName,
        MatchKind::Tags,
        MatchKind::FileName,
        MatchKind::Title,
    ];

    pub fn confidence(self) -> Confidence {
        match self {
            MatchKind::PrivateId | MatchKind::ExactPath | MatchKind::NormalizedPath => {
                Confidence::Certain
            }
            MatchKind::FolderAndName | MatchKind::Tags => Confidence::Strong,
            MatchKind::FileName | MatchKind::Title => Confidence::Guess,
        }
    }
}

/// Why a row found no track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnresolvedReason {
    /// Nothing in the library fits the row.
    NotInLibrary,
    /// Several tracks fit equally well and nothing in the row tells them apart.
    Ambiguous,
    /// The only tracks that fit are ruled out by the row's own duration or artist.
    Contradicted,
    /// The row names no file (nothing but slashes and dots, a `file:` URI without a path) and
    /// its EXTINF found nothing either.
    NotAFile,
    /// The line is longer than any path (see [`super::MAX_LOCATOR_BYTES`]).
    LineTooLong,
    /// The line holds control characters no path can: binary data, most likely.
    ControlCharacters,
}

/// What one row came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolution {
    Found {
        track: TrackId,
        kind: MatchKind,
    },
    NotFound(UnresolvedReason),
    /// A stream or another device's row (`http`, `https`, `rtsp`, `content`, ...): this app plays
    /// files on this machine only.
    Unsupported {
        scheme: String,
    },
}

/// One library track as the resolver compares it.
struct LibraryTrack {
    id: TrackId,
    /// Whole seconds; `None` when unknown (the desktop catalog says 0 for that).
    seconds: Option<i64>,
    artist: Option<String>,
    /// The credited individuals, normalised: a row naming one of them names the track's artist.
    artists: Vec<String>,
    album: Option<String>,
    /// The file path's names, decomposed, from the first folder down to the file, joined by `/`
    /// (which no name holds): one allocation where a list of names would take one each.
    names: Option<Box<str>>,
    /// The title can be written in an M3U row (the export then writes no private id).
    title_line_safe: bool,
}

/// The library prepared for matching playlist rows: build it once for any number of files.
pub struct M3uLibrary {
    platform: Platform,
    tracks: Vec<LibraryTrack>,
    by_id: Index<TrackId>,
    by_exact_path: Index<String>,
    /// Only where the platform folds names (on Linux it would repeat `by_exact_path`).
    by_folded_path: Index<String>,
    by_file_name: Index<String>,
    by_title: Index<String>,
    by_artist_title: Index<(String, String)>,
}

/// The end of an [`Index`] chain.
const END: u32 = u32::MAX;

/// Tracks by one key without a list per key: each key holds its last track, and each track the
/// one before it under the same key. Most keys name one track, and a list each nearly doubled
/// the prepared library's memory. A track is put in an index once at most.
struct Index<K> {
    last: HashMap<K, u32>,
    previous: Vec<u32>,
}

impl<K: Hash + Eq> Index<K> {
    fn new() -> Index<K> {
        Index {
            last: HashMap::new(),
            previous: Vec::new(),
        }
    }

    fn insert(&mut self, key: K, index: u32) {
        let at = index as usize;
        if self.previous.len() <= at {
            self.previous.resize(at + 1, END);
        }
        self.previous[at] = self.last.insert(key, index).unwrap_or(END);
    }

    /// The tracks under `key`, in the order they were put there.
    fn get<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<Vec<u32>>
    where
        K: Borrow<Q>,
    {
        let mut at = *self.last.get(key)?;
        let mut tracks = Vec::new();
        while at != END {
            tracks.push(at);
            at = self.previous[at as usize];
        }
        tracks.reverse();
        Some(tracks)
    }

    fn contains_key<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> bool
    where
        K: Borrow<Q>,
    {
        self.last.contains_key(key)
    }

    fn is_empty(&self) -> bool {
        self.last.is_empty()
    }
}

/// What the steps saw on their way to finding nothing.
#[derive(Default)]
struct Why {
    ambiguous: bool,
    contradicted: bool,
}

/// The library files that share the most trailing names with one row.
struct RankedPath {
    best: Vec<u32>,
    shared: usize,
    exact: usize,
}

/// A track found by its file path; `elsewhere` when only the file name agreed, not its folder.
struct PathMatch {
    track: u32,
    shared: usize,
    elsewhere: bool,
}

/// A track's absolute file path from its descriptor: the desktop catalog keeps the folder
/// (absolute) and the file name apart. `None` without a file name.
pub fn track_file_path(track: &TrackDescriptor) -> Option<String> {
    let name = track.file_name.as_deref().filter(|n| !n.is_empty())?;
    match track.folder_path.as_deref().filter(|f| !f.is_empty()) {
        None => Some(name.to_string()),
        Some(folder) if folder.ends_with(['/', '\\']) => Some(format!("{folder}{name}")),
        Some(folder) if folder.contains('\\') && !folder.contains('/') => {
            Some(format!("{folder}\\{name}"))
        }
        Some(folder) => Some(format!("{folder}/{name}")),
    }
}

/// Where `track`'s file is: the caller's path for it, else its folder and file name, else its
/// audio URI when that names a file.
fn library_path(track: &TrackDescriptor, paths: &HashMap<TrackId, String>) -> Option<FilePath> {
    if let Some(path) = paths
        .get(&track.id)
        .cloned()
        .or_else(|| track_file_path(track))
    {
        return Some(FilePath::parse(&path));
    }
    match classify_locator(kt::trim(track.audio_uri.as_deref()?)) {
        Locator::File { path, .. } => Some(path),
        _ => None,
    }
}

/// A tag value as the matching steps compare it: trimmed, decomposed, lower-cased; `None` when
/// blank.
fn norm(value: Option<&str>) -> Option<String> {
    let trimmed = kt::trim(value?);
    (!trimmed.is_empty()).then(|| kt::lowercase(&canonical(trimmed)))
}

/// Kotlin's `isM3uLineSafe`: text that can stand alone on an M3U row.
pub(crate) fn is_m3u_line_safe(s: &str) -> bool {
    !kt::is_blank(s) && !s.contains(['\n', '\r']) && !kt::trim(s).starts_with('#')
}

fn index_of(i: usize) -> u32 {
    u32::try_from(i).expect("fewer than 2^32 tracks")
}

impl M3uLibrary {
    /// Prepares `tracks` for matching under `platform`'s path rules. `paths` holds each track's
    /// absolute file path where the caller has it (as `MusicLibrary::file_paths` answers);
    /// otherwise [`track_file_path`] makes it from the descriptor.
    pub fn new<'a>(
        tracks: impl IntoIterator<Item = &'a TrackDescriptor>,
        paths: &HashMap<TrackId, String>,
        platform: Platform,
    ) -> M3uLibrary {
        let folds = platform.ignores_case() || platform.ignores_unicode_form();
        let mut library = M3uLibrary {
            platform,
            tracks: Vec::new(),
            by_id: Index::new(),
            by_exact_path: Index::new(),
            by_folded_path: Index::new(),
            by_file_name: Index::new(),
            by_title: Index::new(),
            by_artist_title: Index::new(),
        };
        for track in tracks {
            let index = index_of(library.tracks.len());
            let path = library_path(track, paths).filter(|p| !p.names.is_empty());
            let mut names = None;
            if let Some(path) = &path {
                if path.is_absolute() {
                    library.by_exact_path.insert(path.exact_key(), index);
                    if folds {
                        library.by_folded_path.insert(path.key(platform), index);
                    }
                }
                let rooted = match path.root {
                    PathRoot::Root => canonical_storage_root(&path.names),
                    _ => (&path.names[..]).into(),
                };
                let decomposed: Vec<Cow<'_, str>> = rooted.iter().map(|n| canonical(n)).collect();
                let file = kt::lowercase(decomposed.last().expect("a path with names"));
                library.by_file_name.insert(file, index);
                names = Some(decomposed.join("/").into_boxed_str());
            }
            let title = norm(track.title.as_deref());
            let artist = norm(track.artist.as_deref());
            if let Some(title) = &title {
                library.by_title.insert(title.clone(), index);
                if let Some(artist) = &artist {
                    library
                        .by_artist_title
                        .insert((artist.clone(), title.clone()), index);
                }
            }
            library.by_id.insert(track.id.clone(), index);
            library.tracks.push(LibraryTrack {
                id: track.id.clone(),
                seconds: track.duration_ms.filter(|&ms| ms > 0).map(|ms| ms / 1000),
                artist,
                artists: track.artists.iter().filter_map(|a| norm(Some(a))).collect(),
                album: norm(track.album.as_deref()),
                names,
                title_line_safe: track.title.as_deref().is_some_and(is_m3u_line_safe),
            });
        }
        library
    }

    /// The number of tracks prepared.
    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// The path rules this library was prepared under.
    pub fn platform(&self) -> Platform {
        self.platform
    }

    /// Finds the track `entry` names. `playlist_folder` is the folder the playlist file is in
    /// (absolute), against which relative rows resolve; without it they match by names only.
    pub fn resolve(&self, entry: &M3uEntry, playlist_folder: Option<&FilePath>) -> Resolution {
        match entry.flaw {
            Some(LineFlaw::TooLong) => {
                return Resolution::NotFound(UnresolvedReason::LineTooLong);
            }
            Some(LineFlaw::ControlCharacters) => {
                return Resolution::NotFound(UnresolvedReason::ControlCharacters);
            }
            None => {}
        }
        let mut why = Why::default();
        let locator = classify_locator(&entry.locator);
        let written: Option<&FilePath> = match &locator {
            Locator::File { path, .. } => Some(path),
            _ => None,
        };
        let found = |index: u32, kind: MatchKind| Resolution::Found {
            track: self.tracks[index as usize].id.clone(),
            kind,
        };

        if let Some(hinted) = &entry.private_id {
            if let Some(index) = self.pick(self.by_id.get(hinted).as_deref(), entry, &mut why) {
                if self.agrees_with_private_id(entry, index, written) {
                    return found(index, MatchKind::PrivateId);
                }
            }
        }
        let (path, decoded) = match locator {
            Locator::Stream { scheme } => return Resolution::Unsupported { scheme },
            Locator::PrivateId(id) => {
                // The row has nothing but the id and its EXTINF. Only the duration can rule the
                // track out: the artist of such a row is read from a label that may not split
                // where the tags do.
                if let Some(index) = self.pick(self.by_id.get(&id).as_deref(), entry, &mut why) {
                    if !self.contradicts(entry, index, false, &mut why) {
                        return found(index, MatchKind::PrivateId);
                    }
                }
                (None, None)
            }
            Locator::NotAFile => (None, None),
            Locator::File { path, decoded } => (Some(path), decoded),
        };

        // The row as written, then percent-decoded; each seen from the playlist's folder.
        let forms: Vec<FilePath> = path
            .iter()
            .chain(decoded.iter())
            .map(|p| match playlist_folder {
                Some(folder) => p.resolved_against(folder, self.platform),
                None => p.clone(),
            })
            .collect();
        for form in forms.iter().filter(|f| f.is_absolute()) {
            if let Some(candidates) = self.by_exact_path.get(&form.exact_key()) {
                return match self.pick(Some(&candidates), entry, &mut why) {
                    Some(index) => found(index, MatchKind::ExactPath),
                    None => Resolution::NotFound(UnresolvedReason::Ambiguous),
                };
            }
        }
        if !self.by_folded_path.is_empty() {
            for form in forms.iter().filter(|f| f.is_absolute()) {
                if let Some(candidates) = self.by_folded_path.get(&form.key(self.platform)) {
                    return match self.pick(Some(&candidates), entry, &mut why) {
                        Some(index) => found(index, MatchKind::NormalizedPath),
                        None => Resolution::NotFound(UnresolvedReason::Ambiguous),
                    };
                }
            }
        }

        // Whether the row itself names a folder above its file.
        let row_has_folder = path.as_ref().is_some_and(|p| p.names.len() > 1);
        let mut best: Option<RankedPath> = None;
        for form in &forms {
            let rooted = match form.root {
                PathRoot::Root => canonical_storage_root(&form.names),
                _ => (&form.names[..]).into(),
            };
            let names: Vec<String> = rooted.iter().map(|n| canonical(n).into_owned()).collect();
            if let Some(ranked) = self.rank_path(&names) {
                // A tie keeps the reading as written.
                if best
                    .as_ref()
                    .is_none_or(|b| (ranked.shared, ranked.exact) > (b.shared, b.exact))
                {
                    best = Some(ranked);
                }
            }
        }
        let path_match =
            best.and_then(|ranked| self.match_path(entry, &ranked, row_has_folder, &mut why));
        if let Some(m) = &path_match {
            if !m.elsewhere {
                let kind = if m.shared >= 2 {
                    MatchKind::FolderAndName
                } else {
                    MatchKind::FileName
                };
                return found(m.track, kind);
            }
        }

        // EXTINF supplied both fields explicitly. Honour that pair before a file name found in
        // another folder: a library can hold many songs called "Intro".
        let entry_artist = norm(entry.artist.as_deref());
        let entry_title = norm(entry.title.as_deref());
        if let (Some(artist), Some(title)) = (&entry_artist, &entry_title) {
            if let Some(candidates) = self.by_artist_title.get(&(artist.clone(), title.clone())) {
                // Identical tags the duration cannot split: the file name may still point at one
                // of them, but never at an unrelated track.
                let index = match self.pick(Some(&candidates), entry, &mut why) {
                    Some(index) => index,
                    None => match path_match
                        .as_ref()
                        .filter(|m| candidates.contains(&m.track))
                    {
                        Some(m) => m.track,
                        None => return Resolution::NotFound(UnresolvedReason::Ambiguous),
                    },
                };
                if !self.contradicts(entry, index, true, &mut why) {
                    return found(index, MatchKind::Tags);
                }
            }
        }
        if let Some(m) = path_match {
            return found(m.track, MatchKind::FileName);
        }

        let stem = path
            .as_ref()
            .and_then(|p| p.names.last())
            .map(|file| kt::substring_before_last(file, '.', file))
            .and_then(|stem| norm(Some(stem)));
        let stem_pair = stem.as_ref().and_then(|stem| {
            stem.find(" - ").filter(|&at| at > 0).map(|at| {
                (
                    kt::trim(&stem[..at]).to_string(),
                    kt::trim(&stem[at + 3..]).to_string(),
                )
            })
        });
        let title_steps = [
            stem.as_ref().and_then(|s| self.by_title.get(s)),
            stem_pair.as_ref().and_then(|p| self.by_artist_title.get(p)),
            entry_title.as_ref().and_then(|t| self.by_title.get(t)),
        ];
        for candidates in title_steps.into_iter().flatten() {
            // A tie ends the search rather than letting a weaker step guess; a ruled-out track
            // leaves the next step free to find another.
            let Some(index) = self.pick(Some(&candidates), entry, &mut why) else {
                return Resolution::NotFound(UnresolvedReason::Ambiguous);
            };
            if !self.contradicts(entry, index, true, &mut why) {
                return found(index, MatchKind::Title);
            }
        }
        Resolution::NotFound(if why.ambiguous {
            UnresolvedReason::Ambiguous
        } else if why.contradicted {
            UnresolvedReason::Contradicted
        } else if path.is_none() {
            UnresolvedReason::NotAFile
        } else {
            UnresolvedReason::NotInLibrary
        })
    }

    /// Never the duplicate that happened to come first. A unique identity wins directly;
    /// otherwise an exact whole-second duration may resolve the ambiguity left by identical
    /// tags, and then the row's `#EXTALB`.
    fn pick(&self, candidates: Option<&[u32]>, entry: &M3uEntry, why: &mut Why) -> Option<u32> {
        let candidates = candidates?;
        let mut seen = HashSet::new();
        let mut pool: Vec<u32> = candidates
            .iter()
            .copied()
            .filter(|&i| seen.insert(&self.tracks[i as usize].id))
            .collect();
        if pool.len() == 1 {
            return Some(pool[0]);
        }
        if let Some(seconds) = entry.duration_seconds {
            pool.retain(|&i| self.tracks[i as usize].seconds == Some(seconds));
            if pool.len() == 1 {
                return Some(pool[0]);
            }
        }
        if let Some(album) = norm(entry.album_hint.as_deref()) {
            pool.retain(|&i| self.tracks[i as usize].album.as_ref() == Some(&album));
            if pool.len() == 1 {
                return Some(pool[0]);
            }
        }
        why.ambiguous = true;
        None
    }

    /// Whether `entry`'s own EXTINF rules the track out as a guess: a duration off by more than
    /// the slack, or, for a guess made `from_tags`, an artist other than the track's (or than
    /// every one of its credited individuals).
    fn contradicts(&self, entry: &M3uEntry, index: u32, from_tags: bool, why: &mut Why) -> bool {
        let track = &self.tracks[index as usize];
        let ruled_out =
            if let (Some(listed), Some(seconds)) = (entry.duration_seconds, track.seconds) {
                (seconds - listed).abs() > GUESS_DURATION_SLACK_SECONDS
            } else {
                false
            } || (from_tags
                && match (norm(entry.artist.as_deref()), &track.artist) {
                    (Some(listed), Some(own)) => listed != *own && !track.artists.contains(&listed),
                    _ => false,
                });
        why.contradicted |= ruled_out;
        ruled_out
    }

    /// The library files sharing the most names with `names` counted from the file upwards, or
    /// `None` when no file has its name. Names compare ignoring case; exact case only breaks a
    /// tie.
    fn rank_path(&self, names: &[String]) -> Option<RankedPath> {
        let candidates = self.by_file_name.get(&kt::lowercase(names.last()?))?;
        let mut ranked = RankedPath {
            best: Vec::new(),
            shared: 0,
            exact: 0,
        };
        for index in candidates {
            let Some(own) = &self.tracks[index as usize].names else {
                continue;
            };
            let shared = shared_trailing_names(names, own, true);
            // Case folding can disagree with lowercase() on a few letters; such a file shares
            // nothing, not even its name.
            if shared == 0 {
                continue;
            }
            let exact = shared_trailing_names(names, own, false);
            if (shared, exact) > (ranked.shared, ranked.exact) {
                ranked.best.clear();
                ranked.shared = shared;
                ranked.exact = exact;
            }
            if (shared, exact) == (ranked.shared, ranked.exact) {
                ranked.best.push(index);
            }
        }
        (!ranked.best.is_empty()).then_some(ranked)
    }

    /// The one file `ranked` points at for `entry`, or `None` when its best files tie or the row
    /// rules out a file that only shares its name.
    fn match_path(
        &self,
        entry: &M3uEntry,
        ranked: &RankedPath,
        row_has_folder: bool,
        why: &mut Why,
    ) -> Option<PathMatch> {
        let index = self.pick(Some(&ranked.best), entry, why)?;
        // Only the file name agrees: a guess ("01 Intro.mp3" is in every album), which the row's
        // duration can rule out.
        if ranked.shared == 1 && self.contradicts(entry, index, false, why) {
            return None;
        }
        let own_has_folder = self.tracks[index as usize]
            .names
            .as_ref()
            .is_some_and(|n| n.contains('/'));
        // Both sides name a folder above the file, and the folders differ: the same file name in
        // another place, so stronger tag evidence is heard first.
        Some(PathMatch {
            track: index,
            shared: ranked.shared,
            elsewhere: ranked.shared == 1 && row_has_folder && own_has_folder,
        })
    }

    /// Whether the track a private id points at can be the one `entry` was written for. The id is
    /// this app's own and means something only on the machine that wrote the playlist (on
    /// Android a media row's number, which another phone gives another song), so the row's own
    /// words are heard too:
    ///
    /// - a duration that rules the track out: not believed;
    /// - the track's file is called as the row says: believed;
    /// - it is called otherwise and the library has a file of the written name: not believed,
    ///   the path decides;
    /// - it is called otherwise and no file has the written name: the file was renamed since the
    ///   export, which is what the id is there for. Believed when the track has no title that
    ///   can be written in the row, the kind the id is written for.
    fn agrees_with_private_id(
        &self,
        entry: &M3uEntry,
        index: u32,
        written: Option<&FilePath>,
    ) -> bool {
        let mut ignored = Why::default();
        if self.contradicts(entry, index, false, &mut ignored) {
            return false;
        }
        let track = &self.tracks[index as usize];
        let written = written
            .and_then(|p| p.names.last())
            .map(|n| canonical(n).into_owned());
        let own = track.names.as_deref().and_then(|n| n.rsplit('/').next());
        if let (Some(written), Some(own)) = (&written, own) {
            if lj_tags::kt::equals_ignore_case(written, own) {
                return true;
            }
        }
        if let Some(written) = &written {
            if self.by_file_name.contains_key(&kt::lowercase(written)) {
                return false;
            }
        }
        !track.title_line_safe
    }
}

/// How many names `a` and `b` (names joined by `/`) share counting from their ends.
fn shared_trailing_names(a: &[String], b: &str, ignore_case: bool) -> usize {
    a.iter()
        .rev()
        .zip(b.rsplit('/'))
        .take_while(|(x, y)| {
            if ignore_case {
                lj_tags::kt::equals_ignore_case(x, y)
            } else {
                x == y
            }
        })
        .count()
}
