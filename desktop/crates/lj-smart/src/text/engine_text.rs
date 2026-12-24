// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The text helpers of `DefaultSimilarityEngine.kt` (core/smart, `smart`, lines 1940–1963 and
//! 2562–2717) as pure functions over descriptors and the artist knowledge: `artistSetOf`,
//! `artistKeyLongsOf`, `mainArtistKeysOf`, `packLanguagesOf`, `trustedPackFacts`,
//! `albumArtists`, `albumKey`, `placeholderDedupKey`, `artistKeyOf`, `artistKeysOf`,
//! `artistExclusion` (with `SimilarityEngine.artistExclusion`'s display match), and the metadata
//! half of `toSmartTrack`.
//!
//! Engine state they read is explicit here: the knowledge, `SmartEngineConfig.artistSets`, the
//! engine-lifetime [`EntityAliases`] (`unionKnown`), and the album guess built from the engine's
//! known tracks ([`AlbumGuess`]). The union's keys depend on the order spellings are first seen,
//! so a caller must make these calls in the Kotlin engine's order (for a snapshot build: per row,
//! the artist set, then the languages, then the placeholder key, which may build the album guess
//! over every known track at that moment).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::OnceLock;

use lj_analysis::text::{foreign_entity, ArtistFacts};
use lj_library::name_key::name_key;

use super::artist_sets::{self, is_placeholder, KnownArtists, NoKnownArtists};
use super::credit_segments;
use super::entity_aliases::EntityAliases;
use super::knowledge::SmartKnowledge;
use super::metadata::{habit_artist_key, normalize_title, TrackMeta, TrackMetaFields};
use crate::kt::strings::{
    equals_ignore_case, is_blank, substring_before_last, trim, ulong_to_base36,
};
use crate::types::TrackDescriptor;

/// `knownArtists`: the pack's named entities ([`SmartKnowledge::known_artists`]), or nothing
/// without the knowledge.
#[derive(Clone, Default)]
pub struct EngineKnownArtists {
    knowledge: Option<Arc<SmartKnowledge>>,
}

impl KnownArtists for EngineKnownArtists {
    fn canonical(&self, _match_key: i64) -> Option<i64> {
        None
    }

    fn canonical_of(&self, raw: &str) -> Option<i64> {
        match &self.knowledge {
            Some(k) => k.known_artists().canonical_of(raw),
            None => NoKnownArtists.canonical_of(raw),
        }
    }
}

/// The engine's text state: the knowledge, `config.artistSets` and `unionKnown`.
pub struct EngineText {
    knowledge: Option<Arc<SmartKnowledge>>,
    artist_sets: bool,
    known: EngineKnownArtists,
    union: EntityAliases<EngineKnownArtists>,
}

/// The album guess of `placeholderDedupKey` (`albumArtistGuess`): album key → its most credited
/// artist key, built over `tracks` (the engine's known tracks, in its order) the first time a row
/// needs it.
pub struct AlbumGuess<'a> {
    tracks: &'a [TrackDescriptor],
    built: OnceLock<HashMap<String, String>>,
}

impl<'a> AlbumGuess<'a> {
    /// Over the engine's known tracks at the time of the snapshot build.
    pub fn new(tracks: &'a [TrackDescriptor]) -> AlbumGuess<'a> {
        AlbumGuess {
            tracks,
            built: OnceLock::new(),
        }
    }
}

/// `albumKey`: the normalised album, or `None` for a blank or placeholder album.
pub fn album_key(album: Option<&str>) -> Option<String> {
    let a = album.filter(|a| !is_blank(a) && !is_placeholder(a, false))?;
    Some(artist_sets::normalize(Some(a))).filter(|k| !k.is_empty())
}

/// `ArtistSets.normalize` of a name that is neither blank nor a placeholder, if not empty.
fn named_key(value: Option<&str>) -> Option<String> {
    album_key(value)
}

impl EngineText {
    /// The text state of an engine with `knowledge` (may be absent) and
    /// `SmartEngineConfig.artistSets`.
    pub fn new(knowledge: Option<Arc<SmartKnowledge>>, artist_sets: bool) -> EngineText {
        let known = EngineKnownArtists {
            knowledge: knowledge.clone(),
        };
        EngineText {
            knowledge,
            artist_sets,
            union: EntityAliases::new(known.clone()),
            known,
        }
    }

    /// `knownArtists`.
    pub fn known_artists(&self) -> &EngineKnownArtists {
        &self.known
    }

    /// `unionKnown`.
    pub fn union_known(&self) -> &EntityAliases<EngineKnownArtists> {
        &self.union
    }

    /// `artistKeyLongsOf`: the keys of every credit (the file's `ARTISTS` list when it has more
    /// than one, else the display credit, with the title's feat. on the first), first-seen order.
    pub fn artist_key_longs_of(track: &TrackDescriptor, known: &dyn KnownArtists) -> Vec<i64> {
        let mut keys: Vec<i64> = Vec::new();
        let display = [track.artist.clone().unwrap_or_default()];
        let credits: &[String] = if track.artists.len() > 1 {
            &track.artists
        } else {
            &display
        };
        for (i, credit) in credits.iter().enumerate() {
            let title = if i == 0 { track.title.as_deref() } else { None };
            for k in artist_sets::parse_credit(Some(credit), title, known).artists {
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
        }
        keys
    }

    /// `artistSetOf`: the track's artists as stable keys (base 36 of the unsigned key), primary
    /// first, in the union's key space.
    pub fn artist_set_of(&self, track: &TrackDescriptor) -> Vec<String> {
        Self::artist_key_longs_of(track, &self.union)
            .into_iter()
            .map(ulong_to_base36)
            .collect()
    }

    /// `mainArtistKeysOf`: the credit's main artists as pack keys (entity keys where the pack
    /// names one), feat. guests left out.
    pub fn main_artist_keys_of(&self, track: &TrackDescriptor) -> Vec<i64> {
        let display = [track.artist.clone().unwrap_or_default()];
        let credits: &[String] = if track.artists.len() > 1 {
            &track.artists
        } else {
            &display
        };
        let mut keys: Vec<i64> = Vec::new();
        for (i, credit) in credits.iter().enumerate() {
            let title = if i == 0 { track.title.as_deref() } else { None };
            let set = artist_sets::parse_credit(Some(credit), title, &self.known);
            for k in set.artists.iter().filter(|k| !set.featured.contains(k)) {
                if !keys.contains(k) {
                    keys.push(*k);
                }
            }
        }
        keys
    }

    /// `trustedPackFacts`: the pack's facts for the track's credit, unless they name a
    /// foreign-script homonym of the title's language.
    pub fn trusted_pack_facts(&self, track: &TrackDescriptor) -> Option<ArtistFacts> {
        let facts = self.knowledge.as_ref()?.facts(
            track.artist.as_deref(),
            track.artists.first().map(String::as_str),
        )?;
        (!foreign_entity(facts.language, track.title.as_deref())).then_some(facts)
    }

    /// `packLanguagesOf`: the credit's sung languages as the pack knows them (every main artist
    /// that names a pack entity, else the whole-credit lookup), an ordered set; empty when the
    /// pack knows nothing.
    pub fn pack_languages_of(&self, track: &TrackDescriptor) -> Vec<String> {
        let Some(knowledge) = &self.knowledge else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        if self.artist_sets {
            for key in self.main_artist_keys_of(track) {
                let Some(lang) = knowledge.entity_facts(key).and_then(|f| f.language) else {
                    continue;
                };
                if !foreign_entity(Some(lang), track.title.as_deref())
                    && !out.iter().any(|l| l == lang)
                {
                    out.push(lang.to_string());
                }
            }
        }
        if out.is_empty() {
            if let Some(lang) = self.trusted_pack_facts(track).and_then(|f| f.language) {
                out.push(lang.to_string());
            }
        }
        out
    }

    /// `albumArtists`: album key → its most credited artist key (ties: first seen).
    pub fn album_artists(&self, tracks: &[TrackDescriptor]) -> HashMap<String, String> {
        let mut counts: Vec<(String, Vec<(String, i32)>)> = Vec::new();
        for t in tracks {
            let Some(album) = album_key(t.ranking_album()) else {
                continue;
            };
            let keys = if self.artist_sets {
                self.artist_set_of(t)
            } else {
                vec![habit_artist_key(t)]
            };
            let Some(key) = keys.into_iter().find(|k| !k.is_empty()) else {
                continue;
            };
            let at = match counts.iter().position(|(a, _)| *a == album) {
                Some(at) => at,
                None => {
                    counts.push((album, Vec::new()));
                    counts.len() - 1
                }
            };
            let m = &mut counts[at].1;
            match m.iter_mut().find(|(k, _)| *k == key) {
                Some((_, n)) => *n += 1,
                None => m.push((key, 1)),
            }
        }
        counts
            .into_iter()
            .filter_map(|(album, m)| {
                // `maxBy`: the first entry with the greatest count.
                let mut best: Option<&(String, i32)> = None;
                for e in &m {
                    if best.is_none_or(|b| e.1 > b.1) {
                        best = Some(e);
                    }
                }
                best.map(|b| (album, b.0.clone()))
            })
            .collect()
    }

    /// `placeholderDedupKey`: a row with no artist gets a title-repeat identity, never an
    /// artist: its album's most credited artist key when the album has credited rows, else
    /// `~album artist`, `~album` or `~folder/file name`.
    pub fn placeholder_dedup_key(
        &self,
        track: &TrackDescriptor,
        artist_set: Option<&[String]>,
        guess: &AlbumGuess<'_>,
    ) -> Option<(String, String)> {
        let empty = match artist_set {
            Some(keys) => keys.is_empty(),
            None => habit_artist_key(track).is_empty(),
        };
        if !empty {
            return None;
        }
        let mut title = normalize_title(track.title.as_deref(), false);
        if title.is_empty() {
            title = normalize_title(
                track
                    .file_name
                    .as_deref()
                    .map(|f| substring_before_last(f, '.')),
                false,
            );
        }
        if title.is_empty() {
            return None;
        }
        let map = guess.built.get_or_init(|| self.album_artists(guess.tracks));
        if let Some(artist) = album_key(track.ranking_album()).and_then(|a| map.get(&a)) {
            return Some((artist.clone(), title));
        }
        let named = [track.album_artist.as_deref(), track.ranking_album()]
            .into_iter()
            .flatten()
            .find(|v| !is_blank(v) && !is_placeholder(v, false))
            .map(|v| artist_sets::normalize(Some(v)))
            .filter(|v| !v.is_empty());
        if let Some(named) = named {
            return Some((format!("~{named}"), title));
        }
        // Only a file name: "01.mp3" in two folders are two songs.
        let file = named_key(
            track
                .file_name
                .as_deref()
                .map(|f| substring_before_last(f, '.')),
        )?;
        Some((
            format!("~{}/{file}", track.folder_path.as_deref().unwrap_or("")),
            title,
        ))
    }

    /// `artistKeyOf`: the primary key (artist sets) or `HabitSlots.artistKey`.
    pub fn artist_key_of(&self, track: &TrackDescriptor) -> String {
        if self.artist_sets {
            self.artist_set_of(track)
                .into_iter()
                .next()
                .unwrap_or_default()
        } else {
            habit_artist_key(track)
        }
    }

    /// `artistKeysOf`: every artist key SMART counts the track under.
    pub fn artist_keys_of(&self, track: &TrackDescriptor) -> Vec<String> {
        if self.artist_sets {
            self.artist_set_of(track)
                .into_iter()
                .filter(|k| !k.is_empty())
                .collect()
        } else {
            let k = self.artist_key_of(track);
            if k.is_empty() {
                Vec::new()
            } else {
                vec![k]
            }
        }
    }

    /// The `TrackMeta` of `toSmartTrack`: the artist set (artist sets on), the pack languages and
    /// the placeholder key, computed in that order.
    pub fn track_meta_of(&self, track: &TrackDescriptor, guess: &AlbumGuess<'_>) -> TrackMeta {
        let keys = self.artist_sets.then(|| self.artist_set_of(track));
        let languages = self.pack_languages_of(track);
        let dedup = self.placeholder_dedup_key(track, keys.as_deref(), guess);
        TrackMeta::new(TrackMetaFields {
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.ranking_album().map(str::to_string),
            genre: track.genre.clone(),
            year: track.year,
            duration_ms: track.duration_ms,
            primary_artist: track.artists.first().cloned(),
            original_year: track.original_year,
            artist_set: keys,
            artist_languages: Some(languages),
            dedup_key: dedup,
        })
    }

    /// `artistExclusion(names)`: the test "Don't recommend artist" `names` put on a track.
    pub fn artist_exclusion(&self, names: &[&str]) -> ArtistExclusion<'_> {
        let wanted: Vec<String> = names
            .iter()
            .map(|n| trim(n))
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .collect();
        let name_keys = if self.artist_sets {
            wanted
                .iter()
                .map(|w| {
                    let mut set: Vec<i64> = Vec::new();
                    for k in artist_sets::parse_credit(Some(w), None, &self.union).artists {
                        if !set.contains(&k) {
                            set.push(k);
                        }
                    }
                    set
                })
                .collect()
        } else {
            Vec::new()
        };
        ArtistExclusion {
            text: self,
            keys: wanted.iter().filter_map(|w| name_key(Some(w))).collect(),
            wanted,
            name_keys,
        }
    }
}

/// A built "Don't recommend artist" test (the lambda `artistExclusion` returns).
pub struct ArtistExclusion<'a> {
    text: &'a EngineText,
    wanted: Vec<String>,
    /// What the library files the names under: one of them hides every spelling filed with it.
    keys: Vec<String>,
    name_keys: Vec<Vec<i64>>,
}

impl ArtistExclusion<'_> {
    /// `SimilarityEngine.artistExclusion`'s display match: the trimmed credit is one of the
    /// names, in any spelling the library files under it.
    fn display(&self, track: &TrackDescriptor) -> bool {
        let Some(credit) = track.artist.as_deref().map(trim).filter(|c| !c.is_empty()) else {
            return false;
        };
        self.wanted.iter().any(|w| equals_ignore_case(w, credit))
            || name_key(Some(credit)).is_some_and(|key| self.keys.contains(&key))
    }

    /// Whether any of the names hides `track`.
    pub fn hides(&self, track: &TrackDescriptor) -> bool {
        if self.display(track) {
            return true;
        }
        if !self.text.artist_sets || self.wanted.is_empty() {
            return false;
        }
        let keys = EngineText::artist_key_longs_of(track, &self.text.union);
        let credit = track.artist.as_deref().unwrap_or("");
        let title = track.title.as_deref().unwrap_or("");
        let known_whole = |s: &str| self.text.known.canonical_of(s).is_some();
        self.wanted.iter().enumerate().any(|(i, name)| {
            let k = &self.name_keys[i];
            let by_key = !k.is_empty()
                && if k.len() == 1 {
                    keys.iter().any(|x| k.contains(x))
                } else {
                    k.iter().all(|x| keys.contains(x))
                };
            by_key || credit_segments::matches(name, credit, title, &known_whole)
        })
    }
}
