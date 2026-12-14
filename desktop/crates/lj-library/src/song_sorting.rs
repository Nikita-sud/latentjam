// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/SongSorting.kt

use std::cmp::Ordering;

use crate::alphabet_fold;
use crate::group::group_by;
use crate::kt;
use crate::natural_order::compare_natural;
use crate::track::{Track, TrackDescriptor};

/// How the songs list is ordered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SongSort {
    Title,
    Artist,
    /// Date added ([`TrackDescriptor::added_at_ms`]). Persisted as "recent".
    Recent,
    /// Date modified ([`TrackDescriptor::modified_at_ms`]).
    Modified,
}

impl SongSort {
    /// Every value, in declaration order (Kotlin's `entries`).
    pub const ALL: [SongSort; 4] = [
        SongSort::Title,
        SongSort::Artist,
        SongSort::Recent,
        SongSort::Modified,
    ];

    /// The direction listeners expect when choosing a sort for the first time.
    pub fn default_direction(self) -> SongSortDirection {
        match self {
            SongSort::Title | SongSort::Artist => SongSortDirection::Ascending,
            SongSort::Recent | SongSort::Modified => SongSortDirection::Descending,
        }
    }
}

/// Direction applied to the selected sort.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SongSortDirection {
    Ascending,
    Descending,
}

impl SongSortDirection {
    pub const ALL: [SongSortDirection; 2] =
        [SongSortDirection::Ascending, SongSortDirection::Descending];

    pub fn toggled(self) -> SongSortDirection {
        match self {
            SongSortDirection::Ascending => SongSortDirection::Descending,
            SongSortDirection::Descending => SongSortDirection::Ascending,
        }
    }
}

/// A run of tracks sharing one index bucket (initial letter, or a date band).
#[derive(Clone, Debug, PartialEq)]
pub struct SongSection {
    pub bucket: String,
    pub tracks: Vec<Track>,
}

/// What [`sort_key`] returns for a name with nothing to shelve it under: sorts after every real
/// name, as U+FFFF has no assigned character above it.
pub const LAST_SORT_KEY: &str = "\u{FFFF}";

/// Between a key's folded letters and the spelling they came from: below every character.
const SPELLING: char = '\u{0}';

/// English only: other languages' articles double as ordinary words too often to strip.
const ARTICLES: [&str; 3] = ["the", "an", "a"];

/// Sorts a plain track list. Kotlin's sort is stable and so is this one: tracks whose selected
/// metadata is equal keep their source order.
pub fn sort(tracks: &[Track], sort: SongSort, direction: SongSortDirection) -> Vec<Track> {
    match sort {
        SongSort::Title => {
            let mut keyed: Vec<(&Track, String)> = tracks
                .iter()
                .map(|t| (t, sort_key(t.title.as_deref())))
                .collect();
            keyed.sort_by(|a, b| compare_sort_keys(&a.1, &b.1, direction));
            keyed.into_iter().map(|(t, _)| t.clone()).collect()
        }
        SongSort::Artist => {
            let mut keyed: Vec<(&Track, String, String)> = tracks
                .iter()
                .map(|t| {
                    (
                        t,
                        sort_key(t.artist.as_deref()),
                        sort_key(t.title.as_deref()),
                    )
                })
                .collect();
            keyed.sort_by(|a, b| {
                compare_sort_keys(&a.1, &b.1, direction)
                    .then_with(|| compare_sort_keys(&a.2, &b.2, direction))
            });
            keyed.into_iter().map(|(t, _, _)| t.clone()).collect()
        }
        SongSort::Recent => by_date(tracks, direction, |t| t.added_at_ms),
        SongSort::Modified => by_date(tracks, direction, |t| t.modified_at_ms),
    }
}

/// `tracks` by the date `date_of` reads, newest or oldest first. A track whose date is unknown
/// follows every dated one in both directions; tracks of one date, and the undated ones, follow
/// each other A–Z by title, and then keep the order they came in.
pub fn by_date(
    tracks: &[Track],
    direction: SongSortDirection,
    date_of: impl Fn(&TrackDescriptor) -> Option<i64>,
) -> Vec<Track> {
    let mut keyed: Vec<(&Track, Option<i64>, String)> = tracks
        .iter()
        .map(|t| (t, date_of(t), sort_key(t.title.as_deref())))
        .collect();
    keyed.sort_by(|a, b| {
        let by_date = match (a.1, b.1) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(l), Some(r)) => match direction {
                SongSortDirection::Ascending => l.cmp(&r),
                SongSortDirection::Descending => r.cmp(&l),
            },
        };
        by_date.then_with(|| compare_sort_keys(&a.2, &b.2, SongSortDirection::Ascending))
    });
    keyed.into_iter().map(|(t, _, _)| t.clone()).collect()
}

/// Missing metadata stays last in both directions.
pub(crate) fn compare_sort_keys(left: &str, right: &str, direction: SongSortDirection) -> Ordering {
    let left_missing = left == LAST_SORT_KEY;
    let right_missing = right == LAST_SORT_KEY;
    match (left_missing, right_missing) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => match direction {
            SongSortDirection::Ascending => kt::compare_utf16(left, right),
            SongSortDirection::Descending => kt::compare_utf16(right, left),
        },
    }
}

/// Sorted tracks grouped into index buckets. The date sorts return a single unlabeled section.
/// Like Kotlin's `groupBy`, a bucket met again later joins its first section.
pub fn sections(tracks: &[Track], by: SongSort, direction: SongSortDirection) -> Vec<SongSection> {
    let sorted = sort(tracks, by, direction);
    if by == SongSort::Recent || by == SongSort::Modified {
        return if sorted.is_empty() {
            Vec::new()
        } else {
            vec![SongSection {
                bucket: String::new(),
                tracks: sorted,
            }]
        };
    }
    let label = |t: &Track| -> String {
        if by == SongSort::Artist {
            bucket(t.artist.as_deref())
        } else {
            bucket(t.title.as_deref())
        }
    };
    group_by(sorted, label)
        .into_iter()
        .map(|(bucket, tracks)| SongSection { bucket, tracks })
        .collect()
}

/// Case-folded key with leading punctuation and article stripped; blanks sort last.
///
/// A name with marked letters is keyed by its plain letters, with its own spelling behind them:
/// "Élan" files beside "Elan" instead of after "Zebra", and the two still have different keys.
pub fn sort_key(value: Option<&str>) -> String {
    let lowered = kt::lowercase(shelved_name(value));
    if lowered.is_empty() {
        return LAST_SORT_KEY.to_string();
    }
    match alphabet_fold::fold(&lowered) {
        None => lowered,
        Some(folded) => {
            let mut key = folded;
            key.push(SPELLING);
            key.push_str(&lowered);
            key
        }
    }
}

/// Whether a track with the sort key `next` may follow one with `previous` in a list ordered by
/// title: in plain key order or in natural order ("chapter 2" before "chapter 10").
pub fn follows_in_title_order(previous: &str, next: &str) -> bool {
    kt::le_utf16(previous, next) || compare_natural(previous, next) != Ordering::Greater
}

/// Index bucket: uppercase initial, "#" for digits, or "?" when no indexable name exists. The
/// initial is the plain letter a marked one is filed under: one "E" for "Eagle" and "Élan".
pub fn bucket(value: Option<&str>) -> String {
    let Some(first) = shelved_name(value).chars().next() else {
        return "?".to_string();
    };
    if !kt::is_letter(first) {
        return "#".to_string();
    }
    // Lowered first, as the key is: a capital ẞ sorts with "ss" and must not get a bucket of its own.
    let lowered = kt::lowercase(first.encode_utf8(&mut [0u8; 4]));
    let plain = match alphabet_fold::fold(&lowered) {
        Some(folded) => folded.chars().next(),
        None => lowered.chars().next(),
    }
    .unwrap_or(first);
    kt::uppercase_char(plain).to_string()
}

/// The part of a name it is shelved under: leading punctuation and one leading article removed.
/// The article must be a whole word followed by more name — "The The" still files under T,
/// "A-ha" under A, and a title that IS an article keeps it.
pub fn shelved_name(value: Option<&str>) -> &str {
    let name = value
        .unwrap_or("")
        .trim_start_matches(|c: char| !kt::is_letter_or_digit(c));
    for article in ARTICLES {
        if kt::len16(name) <= article.len() {
            continue;
        }
        if !kt::starts_with_ignore_case(name, article) {
            continue;
        }
        // The article matched ASCII-for-character, so it ends after `article.len()` characters.
        let Some((at, next)) = name.char_indices().nth(article.len()) else {
            continue;
        };
        if !kt::is_whitespace(next) {
            continue;
        }
        let rest = name[at..].trim_start_matches(|c: char| !kt::is_letter_or_digit(c));
        if !rest.is_empty() {
            return rest;
        }
    }
    name
}
