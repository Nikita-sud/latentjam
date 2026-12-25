// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `WorldNamingGroups.kt` (`core/smart/.../smart/cluster`): the named groups a region may take its
//! name from, as [`named_after_naming_groups`](super::library_worlds::named_after_naming_groups)
//! should see them: the listener's playlists and the library's real albums, each reduced to the
//! tracks the library holds now.

use std::collections::{HashMap, HashSet};

use crate::kt::strings::{is_regex_space, lowercase, trim};
use crate::TrackDescriptor;

/// Kotlin's `\s` as Android reads it (ICU: `[\t\n\f\r\p{Z}]`), which a Japanese tag's full-width
/// space is; the JVM's, which the rest of the port follows, knows ASCII only.
fn is_space(c: char) -> bool {
    is_regex_space(c)
        || matches!(
            c,
            '\u{A0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
        )
}

/// `ALBUM_ARTIST_SHARE`: the share of an album one artist must be credited on for the album to
/// name a region.
pub const ALBUM_ARTIST_SHARE: f64 = 0.5;

/// `PLACEHOLDER_ARTISTS`.
const PLACEHOLDER_ARTISTS: [&str; 7] = [
    "unknown",
    "<unknown>",
    "[unknown]",
    "unknown artist",
    "various",
    "various artists",
    "va",
];

/// `WorldNamingGroups`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorldNamingGroups {
    /// `playlists`: name and present track ids, in preference order; empty ones dropped.
    pub playlists: Vec<(String, HashSet<String>)>,
    /// `albums`: title and present track ids of multi-track albums that look like albums.
    pub albums: Vec<(String, HashSet<String>)>,
}

impl WorldNamingGroups {
    /// `WorldNamingGroups.of(library, playlists, albums)`.
    ///
    /// * `library`: ids of the tracks the library holds now (a playlist keeps ids of files that
    ///   are gone; counted as members they would shrink every overlap).
    /// * `playlists`: name and stored track ids of each playlist, in the order to prefer them.
    /// * `albums`: title and tracks of each album as the library groups them.
    pub fn of(
        library: &HashSet<String>,
        playlists: &[(String, Vec<String>)],
        albums: &[(Option<String>, Vec<&TrackDescriptor>)],
    ) -> WorldNamingGroups {
        let playlists = playlists
            .iter()
            .filter_map(|(name, ids)| {
                let present: HashSet<String> = ids
                    .iter()
                    .filter(|id| library.contains(*id))
                    .cloned()
                    .collect();
                if crate::kt::strings::is_blank(name) || present.is_empty() {
                    None
                } else {
                    Some((name.clone(), present))
                }
            })
            .collect();
        let albums = albums
            .iter()
            .filter_map(|(title, tracks)| {
                let title = title
                    .as_ref()
                    .filter(|t| !crate::kt::strings::is_blank(t))?;
                let mut seen = HashSet::new();
                let present: Vec<&TrackDescriptor> = tracks
                    .iter()
                    .copied()
                    .filter(|t| library.contains(&t.id))
                    .filter(|t| seen.insert(t.id.as_str()))
                    .collect();
                if present.len() < 2 || !looks_like_album(&present) {
                    return None;
                }
                Some((
                    title.clone(),
                    present.iter().map(|t| t.id.clone()).collect(),
                ))
            })
            .collect();
        WorldNamingGroups { playlists, albums }
    }
}

/// `looksLikeAlbum`: some artist (album artist, a track's artist or its lead credit, or a tag
/// list entry) is credited on at least [`ALBUM_ARTIST_SHARE`] of `tracks`.
pub fn looks_like_album(tracks: &[&TrackDescriptor]) -> bool {
    if tracks.is_empty() {
        return false;
    }
    let mut credited: HashMap<String, usize> = HashMap::new();
    for track in tracks {
        for credit in album_credits(track) {
            *credited.entry(credit).or_insert(0) += 1;
        }
    }
    let Some(&best) = credited.values().max() else {
        return false;
    };
    best as f64 >= tracks.len() as f64 * ALBUM_ARTIST_SHARE
}

/// `albumCredits`: each artist a track credits, once.
fn album_credits(track: &TrackDescriptor) -> Vec<String> {
    let mut credits: Vec<String> = Vec::new();
    let mut add = |name: Option<&str>| {
        if let Some(key) = credit_key(name) {
            if !credits.contains(&key) {
                credits.push(key);
            }
        }
    };
    add(track.album_artist.as_deref());
    if let Some(display) = track.artist.as_deref() {
        add(Some(display));
        for part in display.split(';') {
            add(Some(before_featuring(part)));
        }
    }
    for artist in &track.artists {
        add(Some(artist));
    }
    credits
}

/// `creditKey`: trimmed, whitespace runs as one space, lower-cased; `None` for a placeholder.
fn credit_key(name: Option<&str>) -> Option<String> {
    let trimmed = trim(name?);
    let mut collapsed = String::with_capacity(trimmed.len());
    let mut in_space = false;
    for c in trimmed.chars() {
        if is_space(c) {
            if !in_space {
                collapsed.push(' ');
            }
            in_space = true;
        } else {
            collapsed.push(c);
            in_space = false;
        }
    }
    let key = lowercase(&collapsed);
    if key.is_empty() || PLACEHOLDER_ARTISTS.contains(&key.as_str()) {
        None
    } else {
        Some(key)
    }
}

/// `part.split(FEATURING, limit = 2).first()`, `FEATURING` being
/// `\s+[(\[]?(?:feat\.?|ft\.?|featuring)\s+` (case-insensitive, Unicode case): the text before
/// the first match. A match can only start at the first space of a run, so the runs are tried in
/// order.
fn before_featuring(part: &str) -> &str {
    let chars: Vec<(usize, char)> = part.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        if !is_space(chars[i].1) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && is_space(chars[i].1) {
            i += 1;
        }
        if featuring_follows(&chars, i) {
            return &part[..chars[start].0];
        }
    }
    part
}

/// Whether `[(\[]?(?:feat\.?|ft\.?|featuring)\s+` matches at `at`.
fn featuring_follows(chars: &[(usize, char)], at: usize) -> bool {
    let keyword_then_space = |from: usize| -> bool {
        for word in ["feat", "ft", "featuring"] {
            let Some(after) = word_at(chars, from, word) else {
                continue;
            };
            let dotted = word != "featuring" && chars.get(after).is_some_and(|c| c.1 == '.');
            if dotted && chars.get(after + 1).is_some_and(|c| is_space(c.1)) {
                return true;
            }
            if chars.get(after).is_some_and(|c| is_space(c.1)) {
                return true;
            }
        }
        false
    };
    if chars.get(at).is_some_and(|c| c.1 == '(' || c.1 == '[') && keyword_then_space(at + 1) {
        return true;
    }
    keyword_then_space(at)
}

/// The index after `word` when it is at `from`, case-insensitively as Java's `UNICODE_CASE`
/// compares (only `i` has other-script equivalents among these letters: U+0130 and U+0131).
fn word_at(chars: &[(usize, char)], from: usize, word: &str) -> Option<usize> {
    let mut at = from;
    for w in word.chars() {
        let c = chars.get(at)?.1;
        let same =
            c.to_ascii_lowercase() == w || (w == 'i' && matches!(c, '\u{0130}' | '\u{0131}'));
        if !same {
            return None;
        }
        at += 1;
    }
    Some(at)
}

#[cfg(test)]
#[path = "world_naming_groups_tests.rs"]
mod tests;
