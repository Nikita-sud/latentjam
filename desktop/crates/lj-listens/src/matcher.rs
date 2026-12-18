// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/ListenBrainzImport.kt (ListenBrainzMatcher).

//! Finds the library track a listen names. The index is built once, so a match costs a few hash
//! lookups rather than a pass over the library.
//!
//! The library carries no recording MBIDs, so matching is by text:
//!
//! 1. Artist and title after a strict normalisation: Unicode NFKC, lowercase, typographic quotes
//!    made plain, whitespace collapsed.
//! 2. Only when step 1 finds nothing: a loose form of both, with diacritics dropped, "feat./ft./
//!    featuring" credits removed, trailing bracketed or dash suffixes such as "(Remastered 2011)" or
//!    " - Live" removed, "&" read as "and" and punctuation dropped. The loose artist is also indexed
//!    under each credited individual of the track's own tags.
//! 3. Steps 1 and 2 again with MusicBrainz's names (`mbid_mapping`) when ListenBrainz mapped the
//!    listen and the names as submitted found nothing.
//! 4. Only then the credit as a set of artists (ArtistSets), first as submitted, then as mapped: a
//!    separator-free whole credit, and the credit split at its separators into the library's own
//!    artists (and the artist list's, when given). Each artist is looked up with the loose title; a
//!    track qualifies only when it credits the listen's whole credit or its lead artist, and the
//!    qualifying tracks sharing the most artists are the candidates.
//!
//! A listen is only credited to a track of its own version (live, instrumental, remix, acoustic,
//! sped up …, see [`crate::forms::version_marks`]); a mapped lookup wants the markers of the
//! submitted and the mapped title together. A remaster or a single edit is no other version.
//!
//! Several candidates are narrowed by the release name, then by duration: with a duration on the
//! row the closest candidate within [`DURATION_TOLERANCE_MS`] wins; without one the candidates
//! must all last about as long (copies of one recording), and the first in id order is taken.
//! Anything else is ambiguous and matches none. A copy the library shows comes before one hidden
//! inside the app.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lj_smart::text::artist_sets::{self, KnownArtists, NoKnownArtists};
use lj_smart::TrackDescriptor;

use crate::forms::{
    loose_form, split_credit, split_lead, strict_form, version_marks, without_word_separators,
};
use crate::reader::ListenRow;

/// What [`ListenMatcher::matches`] answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    /// The index into [`ListenMatcher::tracks`].
    Track(usize),
    /// No track of the library is this song.
    None,
    /// Several could be, and none can be picked.
    Ambiguous,
}

/// How far apart two durations may be and still describe one recording.
pub const DURATION_TOLERANCE_MS: i64 = 10_000;
/// A lone candidate is refused only more than 30 s and a quarter apart.
pub const LONE_CANDIDATE_TOLERANCE_MS: i64 = 30_000;
/// A match by an unsplit credit's first name wants the lengths this close.
pub const LEAD_NAME_TOLERANCE_MS: i64 = 3_000;
const MAX_REMEMBERED_LOOKUPS: usize = 200_000;
const MAX_REMEMBERED_MISSES: usize = 100_000;

#[derive(Clone)]
struct Found {
    indices: Arc<[usize]>,
    by_lead_name_only: bool,
}

/// What a credit may split into: an artist of this library, or else one of the given list.
struct SplitInto<'a> {
    atoms: &'a HashSet<i64>,
    known: &'a dyn KnownArtists,
}

impl KnownArtists for SplitInto<'_> {
    fn canonical(&self, key: i64) -> Option<i64> {
        if self.atoms.contains(&key) {
            Some(key)
        } else {
            self.known.canonical(key)
        }
    }
}

/// A credit's lead artist key; `split` when ArtistSets split the credit.
struct Lead {
    key: i64,
    split: bool,
}

/// The library index a listen is matched against (`ListenBrainzMatcher`).
pub struct ListenMatcher {
    /// Library tracks in id order (UTF-16 order, as Kotlin sorts strings), first of each id.
    pub tracks: Vec<TrackDescriptor>,
    /// Per track, the lowest index of the tracks sharing one of its strict artist and title keys:
    /// copies of one song share a group.
    pub groups: Vec<usize>,
    strict: HashMap<String, Arc<[usize]>>,
    loose: HashMap<String, Arc<[usize]>>,
    credited: HashMap<String, Vec<usize>>,
    albums: Vec<Option<String>>,
    shown: Vec<bool>,
    marks: Vec<String>,
    lookups: HashMap<String, Found>,
    set_lookups: HashMap<String, Found>,
    misses: HashSet<i64>,
    atoms: HashSet<i64>,
    known: Box<dyn KnownArtists + Send + Sync>,
}

fn key(artist: &str, title: &str) -> String {
    let mut k = String::with_capacity(artist.len() + title.len() + 1);
    k.push_str(artist);
    k.push('\0');
    k.push_str(title);
    k
}

fn add_distinct(list: &mut Vec<usize>, index: usize) {
    if list.last() != Some(&index) {
        list.push(index);
    }
}

fn credits(track: &TrackDescriptor) -> Vec<&str> {
    track
        .artist
        .as_deref()
        .into_iter()
        .chain(track.artists.iter().map(String::as_str))
        .collect()
}

fn insert_distinct(keys: &mut Vec<i64>, key: i64) {
    if !keys.contains(&key) {
        keys.push(key);
    }
}

impl ListenMatcher {
    /// The index of `library` (no artist list, nothing hidden).
    pub fn new(library: &[TrackDescriptor]) -> Self {
        Self::with(library, Box::new(NoKnownArtists), &HashSet::new())
    }

    /// The index of `library`; `known` is the artist list ArtistSets may split credits into besides
    /// the library's own artists, `hidden` the ids of the tracks hidden inside the app.
    pub fn with(
        library: &[TrackDescriptor],
        known: Box<dyn KnownArtists + Send + Sync>,
        hidden: &HashSet<String>,
    ) -> Self {
        let mut seen = HashSet::new();
        let mut tracks: Vec<TrackDescriptor> = library
            .iter()
            .filter(|t| seen.insert(t.id.clone()))
            .cloned()
            .collect();
        tracks.sort_by(|a, b| lj_library::kt::compare_utf16(&a.id, &b.id));
        let mut atoms = HashSet::new();
        for track in &tracks {
            for credit in credits(track) {
                atoms.insert(artist_sets::key_hash(&artist_sets::normalize(Some(credit))));
                atoms
                    .extend(artist_sets::parse_credit(Some(credit), None, &NoKnownArtists).artists);
            }
        }
        atoms.remove(&0);
        let mut matcher = ListenMatcher {
            groups: (0..tracks.len()).collect(),
            albums: tracks
                .iter()
                .map(|t| strict_form(t.album.as_deref()))
                .collect(),
            shown: tracks.iter().map(|t| !hidden.contains(&t.id)).collect(),
            marks: tracks
                .iter()
                .map(|t| version_marks(t.title.as_deref()))
                .collect(),
            tracks,
            strict: HashMap::new(),
            loose: HashMap::new(),
            credited: HashMap::new(),
            lookups: HashMap::new(),
            set_lookups: HashMap::new(),
            misses: HashSet::new(),
            atoms,
            known,
        };
        matcher.index();
        matcher
    }

    fn index(&mut self) {
        let mut credited: HashMap<String, Vec<usize>> = HashMap::new();
        let mut strict: HashMap<String, Vec<usize>> = HashMap::new();
        let mut loose: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, track) in self.tracks.iter().enumerate() {
            let Some(title) = track.title.as_deref() else {
                continue;
            };
            let artists = credits(track);
            if let Some(strict_title) = strict_form(Some(title)) {
                for artist in &artists {
                    if let Some(a) = strict_form(Some(artist)) {
                        add_distinct(strict.entry(key(&a, &strict_title)).or_default(), index);
                    }
                }
            }
            let Some(loose_title) = loose_form(Some(title), true) else {
                continue;
            };
            for artist in &artists {
                if let Some(a) = loose_form(Some(artist), false) {
                    add_distinct(loose.entry(key(&a, &loose_title)).or_default(), index);
                }
            }
            let mut credit_keys = Vec::new();
            for artist in &artists {
                for k in self.track_keys(artist) {
                    insert_distinct(&mut credit_keys, k);
                }
            }
            for k in credit_keys {
                add_distinct(
                    credited
                        .entry(key(&k.to_string(), &loose_title))
                        .or_default(),
                    index,
                );
            }
        }
        for list in strict.values() {
            let lowest = *list.iter().min().unwrap_or(&0);
            for &index in list {
                if lowest < self.groups[index] {
                    self.groups[index] = lowest;
                }
            }
        }
        self.credited = credited;
        self.strict = strict.into_iter().map(|(k, v)| (k, v.into())).collect();
        self.loose = loose.into_iter().map(|(k, v)| (k, v.into())).collect();
    }

    fn split_into(&self) -> SplitInto<'_> {
        SplitInto {
            atoms: &self.atoms,
            known: &*self.known,
        }
    }

    /// Remembered found lookups of both steps (misses never fill the name caches).
    pub fn remembered_lookups(&self) -> usize {
        self.lookups.len() + self.set_lookups.len()
    }

    /// The track the row names (`match`).
    pub fn matches(&mut self, row: &ListenRow) -> Match {
        match self.match_index(row) {
            NONE => Match::None,
            AMBIGUOUS => Match::Ambiguous,
            index => Match::Track(index as usize),
        }
    }

    fn match_index(&mut self, row: &ListenRow) -> i64 {
        let is_mapped = row.mapped_artist.is_some() || row.mapped_title.is_some();
        let mapped_artist = row.mapped_artist.as_deref().or(row.artist.as_deref());
        let mapped_title = row.mapped_title.as_deref().or(row.title.as_deref());
        let submitted_marks = version_marks(row.title.as_deref());
        let mut both: Vec<String> = submitted_marks
            .split(',')
            .chain(version_marks(mapped_title).split(','))
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        both.sort();
        both.dedup();
        let mapped_marks = both.join(",");
        let artist = row.artist.as_deref();
        let title = row.title.as_deref();
        let found = self.candidates(artist, title);
        if let Some(same) = self.same_version(found.as_ref(), &submitted_marks) {
            return self.choose(&same, row);
        }
        if is_mapped {
            let found = self.candidates(mapped_artist, mapped_title);
            if let Some(same) = self.same_version(found.as_ref(), &mapped_marks) {
                return self.choose(&same, row);
            }
        }
        let set = self.set_candidates(artist, title);
        if let Some(same) = self.same_version(set.as_ref(), &submitted_marks) {
            return self.choose_from_set(set.as_ref(), &same, row);
        }
        if is_mapped {
            let set = self.set_candidates(mapped_artist, mapped_title);
            if let Some(same) = self.same_version(set.as_ref(), &mapped_marks) {
                return self.choose_from_set(set.as_ref(), &same, row);
            }
        }
        NONE
    }

    /// A set match by the lead name of an unsplit credit is the same song only when its length
    /// agrees closely too.
    fn choose_from_set(&self, set: Option<&Found>, candidates: &[usize], row: &ListenRow) -> i64 {
        if !set.is_some_and(|f| f.by_lead_name_only) {
            return self.choose(candidates, row);
        }
        let Some(listened) = row.duration_ms else {
            return NONE;
        };
        let close: Vec<usize> = candidates
            .iter()
            .copied()
            .filter(|&index| {
                self.tracks[index]
                    .duration_ms
                    .filter(|&d| d > 0)
                    .is_some_and(|d| {
                        d.wrapping_sub(listened).wrapping_abs() <= LEAD_NAME_TOLERANCE_MS
                    })
            })
            .collect();
        if close.is_empty() {
            NONE
        } else {
            self.choose(&close, row)
        }
    }

    /// The found candidates with the wanted version marks, or `None` when none has them.
    fn same_version(&self, lookup: Option<&Found>, wanted: &str) -> Option<Vec<usize>> {
        let same: Vec<usize> = lookup?
            .indices
            .iter()
            .copied()
            .filter(|&i| self.marks[i] == wanted)
            .collect();
        (!same.is_empty()).then_some(same)
    }

    /// The credit as a set (step 4).
    fn set_candidates(&mut self, artist: Option<&str>, title: Option<&str>) -> Option<Found> {
        let (artist, title) = (artist?, title?);
        let raw = key(artist, title);
        if let Some(found) = self.set_lookups.get(&raw) {
            return Some(found.clone());
        }
        let miss = artist_sets::key_hash(&format!("set\0{raw}"));
        if self.misses.contains(&miss) {
            return None;
        }
        let found = self.set_lookup(artist, title);
        self.remember(true, raw, miss, found.as_ref());
        found
    }

    fn set_lookup(&self, artist: &str, title: &str) -> Option<Found> {
        let loose_title = loose_form(Some(title), true)?;
        let mut qualifying = HashSet::new();
        let lead = self.lead_key(artist);
        for artist_key in [
            self.whole_key(artist),
            if lead.split { lead.key } else { 0 },
        ] {
            if artist_key != 0 {
                if let Some(list) = self
                    .credited
                    .get(&key(&artist_key.to_string(), &loose_title))
                {
                    qualifying.extend(list.iter().copied());
                }
            }
        }
        // An unsplit credit's first name alone qualifies only under a close length.
        let by_lead_name_only = qualifying.is_empty();
        if by_lead_name_only && lead.key != 0 {
            if let Some(list) = self.credited.get(&key(&lead.key.to_string(), &loose_title)) {
                qualifying.extend(list.iter().copied());
            }
        }
        if qualifying.is_empty() {
            return None;
        }
        let mut shared: HashMap<usize, usize> = HashMap::new();
        for artist_key in self.credit_keys(artist) {
            if let Some(list) = self
                .credited
                .get(&key(&artist_key.to_string(), &loose_title))
            {
                for &index in list {
                    if qualifying.contains(&index) {
                        *shared.entry(index).or_default() += 1;
                    }
                }
            }
        }
        let most = *shared.values().max()?;
        let mut indices: Vec<usize> = shared
            .into_iter()
            .filter(|&(_, count)| count == most)
            .map(|(index, _)| index)
            .collect();
        indices.sort_unstable();
        Some(Found {
            indices: indices.into(),
            by_lead_name_only,
        })
    }

    /// Keeps a found lookup under its names, a miss only as its hash: an export of unknown songs
    /// must not fill memory.
    fn remember(&mut self, set: bool, raw: String, miss: i64, found: Option<&Found>) {
        match found {
            Some(found) => {
                let cache = if set {
                    &mut self.set_lookups
                } else {
                    &mut self.lookups
                };
                if cache.len() < MAX_REMEMBERED_LOOKUPS {
                    cache.insert(raw, found.clone());
                }
            }
            None => {
                if self.misses.len() < MAX_REMEMBERED_MISSES {
                    self.misses.insert(miss);
                }
            }
        }
    }

    /// A listen's artists as ArtistSets keys, for counting: its split, its separator-free whole
    /// credit, and the pieces between its separators.
    fn credit_keys(&self, credit: &str) -> Vec<i64> {
        let mut keys = artist_sets::parse_credit(Some(credit), None, &self.split_into()).artists;
        insert_distinct(
            &mut keys,
            artist_sets::key_hash(&artist_sets::normalize(Some(&without_word_separators(
                credit,
            )))),
        );
        for piece in split_credit(credit) {
            insert_distinct(
                &mut keys,
                artist_sets::key_hash(&artist_sets::normalize(Some(&piece))),
            );
        }
        keys.retain(|&k| k != 0);
        keys
    }

    /// A track credit's artists as ArtistSets keys, what a listen must name: its split and its
    /// separator-free whole credit; no placeholder and no one-letter name.
    fn track_keys(&self, credit: &str) -> Vec<i64> {
        let mut keys = artist_sets::parse_credit(Some(credit), None, &self.split_into()).artists;
        insert_distinct(&mut keys, self.whole_key(credit));
        let unusable = self.unusable_keys(credit);
        keys.retain(|k| *k != 0 && !unusable.contains(k));
        keys
    }

    /// The separator-free whole credit ("A, B", "A & B", "A x B" and "A feat. B" all read "a b");
    /// 0 when unusable.
    fn whole_key(&self, credit: &str) -> i64 {
        usable_key(&without_word_separators(credit))
    }

    /// The listen's lead artist: the first of its ArtistSets split when the credit split, else its
    /// first piece before a separator ArtistSets splits at, or a spaced feat.
    fn lead_key(&self, credit: &str) -> Lead {
        let set = artist_sets::parse_credit(Some(credit), None, &self.split_into());
        if set.rules.contains(&"cond_split") || set.rules.contains(&"feat_split") {
            let Some(&lead) = set.artists.first() else {
                return Lead {
                    key: 0,
                    split: true,
                };
            };
            let unusable = self.unusable_keys(credit);
            return Lead {
                key: if unusable.contains(&lead) { 0 } else { lead },
                split: true,
            };
        }
        let pieces = split_lead(credit);
        Lead {
            key: usable_key(&pieces[0]),
            split: false,
        }
    }

    /// The keys a credit's placeholder or one-letter pieces could take (as written, or through the
    /// artist list).
    fn unusable_keys(&self, credit: &str) -> HashSet<i64> {
        let mut unusable = HashSet::new();
        let split_into = self.split_into();
        for piece in split_lead(credit) {
            if usable_key(&piece) != 0 {
                continue;
            }
            unusable.insert(artist_sets::key_hash(&artist_sets::normalize(Some(&piece))));
            if let Some(k) = split_into.canonical_of(&piece) {
                unusable.insert(k);
            }
        }
        unusable.remove(&0);
        unusable
    }

    /// The candidates for one artist and title, remembered.
    fn candidates(&mut self, artist: Option<&str>, title: Option<&str>) -> Option<Found> {
        let (artist, title) = (artist?, title?);
        let raw = key(artist, title);
        if let Some(found) = self.lookups.get(&raw) {
            return Some(found.clone());
        }
        let miss = artist_sets::key_hash(&format!("text\0{raw}"));
        if self.misses.contains(&miss) {
            return None;
        }
        let found = self.lookup(artist, title);
        self.remember(false, raw, miss, found.as_ref());
        found
    }

    fn lookup(&self, artist: &str, title: &str) -> Option<Found> {
        let found = |indices: &Arc<[usize]>| Found {
            indices: indices.clone(),
            by_lead_name_only: false,
        };
        if let (Some(a), Some(t)) = (strict_form(Some(artist)), strict_form(Some(title))) {
            if let Some(indices) = self.strict.get(&key(&a, &t)) {
                return Some(found(indices));
            }
        }
        let a = loose_form(Some(artist), false)?;
        let t = loose_form(Some(title), true)?;
        self.loose.get(&key(&a, &t)).map(found)
    }

    /// The candidates the library shows are asked first, by themselves; only when none of them can
    /// take the listen all the candidates decide.
    fn choose(&self, candidates: &[usize], row: &ListenRow) -> i64 {
        if candidates.len() > 1 {
            let visible: Vec<usize> = candidates
                .iter()
                .copied()
                .filter(|&i| self.shown[i])
                .collect();
            if !visible.is_empty() && visible.len() < candidates.len() {
                let pick = self.choose_among(&visible, row);
                if pick >= 0 {
                    return pick;
                }
            }
        }
        self.choose_among(candidates, row)
    }

    fn choose_among(&self, candidates: &[usize], row: &ListenRow) -> i64 {
        if candidates.len() == 1 {
            return self.plausible(candidates[0], row);
        }
        let mut pool: Vec<usize> = candidates.to_vec();
        if let Some(release) = strict_form(row.release.as_deref()) {
            let same: Vec<usize> = pool
                .iter()
                .copied()
                .filter(|&i| self.albums[i].as_deref() == Some(release.as_str()))
                .collect();
            if !same.is_empty() {
                pool = same;
            }
        }
        if pool.len() == 1 {
            return self.plausible(pool[0], row);
        }
        if let Some(duration) = row.duration_ms {
            let near: Vec<(usize, i64)> = pool
                .iter()
                .filter_map(|&i| {
                    self.tracks[i]
                        .duration_ms
                        .map(|d| (i, d.wrapping_sub(duration).wrapping_abs()))
                })
                .filter(|&(_, apart)| apart <= DURATION_TOLERANCE_MS)
                .collect();
            let shown: Vec<(usize, i64)> = near
                .iter()
                .copied()
                .filter(|&(i, _)| self.shown[i])
                .collect();
            let near = if shown.is_empty() { near } else { shown };
            return near
                .into_iter()
                .min_by_key(|&(i, apart)| (apart, i))
                .map_or(AMBIGUOUS, |(i, _)| i as i64);
        }
        let durations: Vec<i64> = pool
            .iter()
            .filter_map(|&i| self.tracks[i].duration_ms)
            .collect();
        let same_length = match (durations.iter().max(), durations.iter().min()) {
            (Some(max), Some(min)) => max.wrapping_sub(*min) <= DURATION_TOLERANCE_MS,
            _ => true,
        };
        if !same_length {
            return AMBIGUOUS;
        }
        let shown: Vec<usize> = pool.iter().copied().filter(|&i| self.shown[i]).collect();
        let from = if shown.is_empty() { &pool } else { &shown };
        from.iter().min().map_or(AMBIGUOUS, |&i| i as i64)
    }

    /// A lone candidate is taken unless both lengths are known and far apart.
    fn plausible(&self, index: usize, row: &ListenRow) -> i64 {
        let Some(listened) = row.duration_ms else {
            return index as i64;
        };
        let Some(own) = self.tracks[index].duration_ms.filter(|&d| d > 0) else {
            return index as i64;
        };
        let apart = own.wrapping_sub(listened).wrapping_abs();
        if apart > LONE_CANDIDATE_TOLERANCE_MS && apart.wrapping_mul(4) > own {
            AMBIGUOUS
        } else {
            index as i64
        }
    }
}

const NONE: i64 = -1;
const AMBIGUOUS: i64 = -2;

/// `raw`'s ArtistSets key, or 0 for a placeholder or a name under two characters.
fn usable_key(raw: &str) -> i64 {
    let normalized = artist_sets::normalize(Some(raw));
    if lj_library::kt::len16(&normalized) < 2 || artist_sets::is_placeholder(raw, false) {
        return 0;
    }
    artist_sets::key_hash(&normalized)
}
