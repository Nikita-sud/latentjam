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

/// [`sections`] of one track list for every sort and direction, worked out together and held as
/// positions in that list: what a page needs to switch its order without sorting again.
///
/// Each name's [`sort_key`] is worked out once and replaced by its rank among the list's keys
/// (equal keys share a rank, the missing key ranks last), so the eight sorts compare integers.
/// A rank orders exactly as its key does under [`compare_sort_keys`], and every sort here is
/// stable over the list's own order as [`sort`] is, so each order and its sections are the
/// ones [`sections`] gives (the tests check this on generated lists).
#[derive(Clone, Debug, Default)]
pub struct SongOrders {
    /// By `slot(sort, direction)`: (bucket, positions in the list) in section order.
    orders: Vec<Vec<(String, Vec<u32>)>>,
}

/// A rank no key has: the missing key's.
const MISSING: u32 = u32::MAX;

fn slot(sort: SongSort, direction: SongSortDirection) -> usize {
    let s = match sort {
        SongSort::Title => 0,
        SongSort::Artist => 1,
        SongSort::Recent => 2,
        SongSort::Modified => 3,
    };
    s * 2 + usize::from(direction == SongSortDirection::Descending)
}

/// The rank of each key among all of them in [`compare_sort_keys`]'s ascending order; the
/// missing key gets [`MISSING`].
fn ranks(keys: &[String]) -> Vec<u32> {
    let mut by_key: Vec<u32> = (0..keys.len() as u32).collect();
    by_key.sort_unstable_by(|&a, &b| {
        compare_sort_keys(
            &keys[a as usize],
            &keys[b as usize],
            SongSortDirection::Ascending,
        )
    });
    let mut out = vec![MISSING; keys.len()];
    let mut rank = 0u32;
    let mut previous: Option<&str> = None;
    for &i in &by_key {
        let key = keys[i as usize].as_str();
        if key == LAST_SORT_KEY {
            continue;
        }
        if previous.is_some_and(|p| p != key) {
            rank += 1;
        }
        previous = Some(key);
        out[i as usize] = rank;
    }
    out
}

/// A rank compared as [`compare_sort_keys`] compares its key: missing last in both directions.
fn compare_ranks(left: u32, right: u32, direction: SongSortDirection) -> Ordering {
    match (left == MISSING, right == MISSING) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Greater,
        (false, true) => Ordering::Less,
        _ => match direction {
            SongSortDirection::Ascending => left.cmp(&right),
            SongSortDirection::Descending => right.cmp(&left),
        },
    }
}

/// Kotlin's `groupBy` over positions whose bucket is a small number.
fn group_positions(
    order: Vec<u32>,
    bucket_of: &[u32],
    names: &[String],
) -> Vec<(String, Vec<u32>)> {
    let mut at: Vec<Option<usize>> = vec![None; names.len()];
    let mut groups: Vec<(String, Vec<u32>)> = Vec::new();
    for i in order {
        let b = bucket_of[i as usize] as usize;
        match at[b] {
            Some(g) => groups[g].1.push(i),
            None => {
                at[b] = Some(groups.len());
                groups.push((names[b].clone(), vec![i]));
            }
        }
    }
    groups
}

impl SongOrders {
    /// Every order of `tracks`. Seconds of work for a very large list: not for a window's thread.
    pub fn new(tracks: &[Track]) -> SongOrders {
        let n = tracks.len();
        assert!(n < MISSING as usize, "too many tracks");
        let title_keys: Vec<String> = tracks
            .iter()
            .map(|t| sort_key(t.title.as_deref()))
            .collect();
        let artist_keys: Vec<String> = tracks
            .iter()
            .map(|t| sort_key(t.artist.as_deref()))
            .collect();
        let title = ranks(&title_keys);
        let artist = ranks(&artist_keys);
        drop(title_keys);
        drop(artist_keys);
        // Buckets as numbers into one list of names.
        let mut names: Vec<String> = Vec::new();
        let mut index: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
        let mut number = |b: String| -> u32 {
            if let Some(&k) = index.get(&b) {
                return k;
            }
            let k = names.len() as u32;
            index.insert(b.clone(), k);
            names.push(b);
            k
        };
        let title_bucket: Vec<u32> = tracks
            .iter()
            .map(|t| number(bucket(t.title.as_deref())))
            .collect();
        let artist_bucket: Vec<u32> = tracks
            .iter()
            .map(|t| number(bucket(t.artist.as_deref())))
            .collect();
        let added: Vec<Option<i64>> = tracks.iter().map(|t| t.added_at_ms).collect();
        let modified: Vec<Option<i64>> = tracks.iter().map(|t| t.modified_at_ms).collect();

        let mut orders = vec![Vec::new(); 8];
        for sort in SongSort::ALL {
            for direction in SongSortDirection::ALL {
                let mut order: Vec<u32> = (0..n as u32).collect();
                // `sort_by` is stable, as `sort` is.
                match sort {
                    SongSort::Title => order.sort_by(|&a, &b| {
                        compare_ranks(title[a as usize], title[b as usize], direction)
                    }),
                    SongSort::Artist => order.sort_by(|&a, &b| {
                        let (a, b) = (a as usize, b as usize);
                        compare_ranks(artist[a], artist[b], direction)
                            .then_with(|| compare_ranks(title[a], title[b], direction))
                    }),
                    SongSort::Recent | SongSort::Modified => {
                        let dates = if sort == SongSort::Recent {
                            &added
                        } else {
                            &modified
                        };
                        order.sort_by(|&a, &b| {
                            let (a, b) = (a as usize, b as usize);
                            let by_date = match (dates[a], dates[b]) {
                                (None, None) => Ordering::Equal,
                                (None, Some(_)) => Ordering::Greater,
                                (Some(_), None) => Ordering::Less,
                                (Some(l), Some(r)) => match direction {
                                    SongSortDirection::Ascending => l.cmp(&r),
                                    SongSortDirection::Descending => r.cmp(&l),
                                },
                            };
                            by_date.then_with(|| {
                                compare_ranks(title[a], title[b], SongSortDirection::Ascending)
                            })
                        })
                    }
                }
                orders[slot(sort, direction)] = match sort {
                    SongSort::Recent | SongSort::Modified if n == 0 => Vec::new(),
                    SongSort::Recent | SongSort::Modified => vec![(String::new(), order)],
                    SongSort::Title => group_positions(order, &title_bucket, &names),
                    SongSort::Artist => group_positions(order, &artist_bucket, &names),
                };
            }
        }
        SongOrders { orders }
    }

    /// The sections of one order: (bucket, positions in the list given to [`new`](Self::new)).
    /// Empty for an empty list (and for a default value).
    pub fn sections(&self, sort: SongSort, direction: SongSortDirection) -> &[(String, Vec<u32>)] {
        self.orders
            .get(slot(sort, direction))
            .map_or(&[], |o| o.as_slice())
    }
}

/// Case-folded key with leading punctuation and article stripped; blanks sort last.
///
/// A name with marked letters is keyed by its plain letters, with its own spelling behind them:
/// "Élan" files beside "Elan" instead of after "Zebra", and the two still have different keys. A
/// letter of its own alphabet that its code unit misfiles ("ї", after "я") is keyed by its place
/// there ([`alphabet_fold::placed`]), and a name whose marks are characters of their own has the key
/// of the same name in one piece ([`alphabet_fold::compose`]). For comparing only, never shown or
/// saved.
pub fn sort_key(value: Option<&str>) -> String {
    let lowered = kt::lowercase(shelved_name(value));
    if lowered.is_empty() {
        return LAST_SORT_KEY.to_string();
    }
    if lowered.is_ascii() {
        return lowered;
    }
    let lowered = alphabet_fold::compose(lowered);
    let folded = alphabet_fold::fold(&lowered);
    let placed = alphabet_fold::placed(folded.as_deref().unwrap_or(&lowered));
    match placed.or(folded) {
        None => lowered,
        Some(mut key) => {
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
/// initial is the plain letter a marked one is filed under: one "E" for "Eagle" and "Élan". A
/// letter of its own keeps its own bucket wherever its alphabet puts it.
pub fn bucket(value: Option<&str>) -> String {
    let name = shelved_name(value);
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return "?".to_string();
    };
    if !kt::is_letter(first) {
        return "#".to_string();
    }
    // Lowered first, as the key is: a capital ẞ sorts with "ss" and must not get a bucket of its own.
    // The first letter alone, unless what follows it is a part of it.
    let lowered = if chars.next().is_some_and(alphabet_fold::joins_previous) {
        alphabet_fold::compose(kt::lowercase(name))
    } else {
        kt::lowercase(first.encode_utf8(&mut [0u8; 4]))
    };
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
