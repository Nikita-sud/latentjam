// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `MediaBrowseSearch.kt`: browse-page slicing and the deterministic voice-search ranking
//! shared by search results and Play-from-search.

use std::collections::HashSet;

use crate::model::TrackDescriptor;
use crate::search_fold;

/// Validates and slices zero-based browse pages without overflowing `Int` arithmetic: `None` for a
/// negative page or a page size below one, an empty page past the end.
pub fn browse_page<T: Clone>(items: &[T], page: i32, page_size: i32) -> Option<Vec<T>> {
    if page < 0 || page_size <= 0 {
        return None;
    }
    let from = page as i64 * page_size as i64;
    if from >= items.len() as i64 {
        return Some(Vec::new());
    }
    let start = from as usize;
    let end = (from + page_size as i64).min(items.len() as i64) as usize;
    Some(items[start..end].to_vec())
}

/// Ranks `tracks` for a spoken or typed `query`: an exact title first, then artist + title in either
/// order, then title, artist, album and genre matches (exact, prefix, substring), and last a
/// request whose every word is a word of the title, the artist or the album. Ties keep the input
/// order; a repeated id counts once (its first row). A title request must not lose to an earlier
/// row whose genre merely contains the words.
pub fn rank_media_search(tracks: &[TrackDescriptor], query: &str) -> Vec<TrackDescriptor> {
    // A request made only of signs ("!!!", "+", "?") folds to nothing: it is compared as written,
    // lower-cased, which is how it found the artist or the album of that name before the fold.
    let folded = normalized_search_text(Some(query));
    let normalize: fn(Option<&str>) -> String = if folded.is_empty() {
        plain_search_text
    } else {
        normalized_search_text
    };
    let needle = if folded.is_empty() {
        plain_search_text(Some(query))
    } else {
        folded
    };
    if needle.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut ranked: Vec<(&TrackDescriptor, i32, usize)> = tracks
        .iter()
        .filter(|track| seen.insert(&track.id))
        .enumerate()
        .filter_map(|(index, track)| {
            media_search_rank(track, &needle, normalize).map(|rank| (track, rank, index))
        })
        .collect();
    ranked.sort_by_key(|&(_, rank, index)| (rank, index));
    ranked
        .into_iter()
        .map(|(track, _, _)| track.clone())
        .collect()
}

fn media_search_rank(
    track: &TrackDescriptor,
    needle: &str,
    normalize: fn(Option<&str>) -> String,
) -> Option<i32> {
    let title = normalize(track.title.as_deref());
    let artist = normalize(track.artist.as_deref());
    let album = normalize(track.album.as_deref());
    let genre = normalize(track.genre.as_deref());
    let rank = if title == needle {
        0
    } else if !artist.is_empty()
        && !title.is_empty()
        && (format!("{artist} {title}") == needle || format!("{title} {artist}") == needle)
    {
        1
    } else if title.starts_with(needle) {
        2
    } else if title.contains(needle) {
        3
    } else if artist == needle {
        4
    } else if artist.starts_with(needle) {
        5
    } else if artist.contains(needle) {
        6
    } else if album == needle {
        7
    } else if album.starts_with(needle) {
        8
    } else if album.contains(needle) {
        9
    } else if genre == needle {
        10
    } else if genre.starts_with(needle) {
        11
    } else if genre.contains(needle) {
        12
    } else if spans_fields(needle, &[&title, &artist, &album]) {
        // A request that names two things at once, "Abbey Road The Beatles" or "Heroes by David
        // Bowie": no one field holds the phrase, but every word is a word of one of them.
        13
    } else {
        return None;
    };
    Some(rank)
}

fn spans_fields(needle: &str, fields: &[&str]) -> bool {
    let words: Vec<&str> = needle.split(' ').collect();
    if words.len() < 2 {
        return false;
    }
    let known: HashSet<&str> = fields.iter().flat_map(|field| field.split(' ')).collect();
    // "by" joins a song to its artist in a spoken request; it is no word to look for unless the
    // fields have it.
    words
        .iter()
        .all(|word| known.contains(word) || *word == "by")
        && words
            .iter()
            .any(|word| known.contains(word) && *word != "by")
}

/// Text as the two sides of a search are compared: folded like the in-app search
/// ([`search_fold::fold`]: no accents, Cyrillic as Latin, no punctuation), so a spoken "bjork"
/// reaches Björk and "kino" reaches Кино. A hyphen, a slash and an underscore part words first, as
/// a voice says them: "anti hero", "ac dc". `None` gives the empty string.
pub fn normalized_search_text(value: Option<&str>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    let joined: String = value
        .chars()
        .map(|ch| if is_media_search_joiner(ch) { ' ' } else { ch })
        .collect();
    join_words(&search_fold::fold(&joined))
}

/// Lower-cased, with runs of whitespace as one space, and nothing else changed. `None` gives the
/// empty string.
pub fn plain_search_text(value: Option<&str>) -> String {
    match value {
        Some(value) => join_words(&value.to_lowercase()),
        None => String::new(),
    }
}

/// `split(Regex("\\s+")).filter(isNotEmpty).joinToString(" ")`. Java's `\s` is ASCII only:
/// space, tab, line feed, vertical tab, form feed, carriage return.
fn join_words(value: &str) -> String {
    value
        .split([' ', '\t', '\n', '\u{b}', '\u{c}', '\r'])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The joiners `[-/_‐‑]`, with the typographic hyphens a tagger writes ("Wu‐Tang"),
/// which the fold deletes like the ASCII one.
fn is_media_search_joiner(ch: char) -> bool {
    matches!(ch, '-' | '/' | '_' | '\u{2010}' | '\u{2011}')
}

#[cfg(test)]
mod tests;
