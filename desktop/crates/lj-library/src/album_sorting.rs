// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/AlbumSorting.kt

use std::cmp::Ordering;

use crate::catalog::{release_year, AlbumGroup};
use crate::group::group_by;
use crate::kt;
use crate::song_sorting::{bucket, sort_key, SongSortDirection, LAST_SORT_KEY};

/// How a list of albums is ordered: the Albums tab, and an artist's discography.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlbumSort {
    Title,
    Artist,
    /// Release year, per [`release_year`].
    Year,
    /// When the album's most recently added track arrived.
    Recent,
}

impl AlbumSort {
    pub const ALL: [AlbumSort; 4] = [
        AlbumSort::Title,
        AlbumSort::Artist,
        AlbumSort::Year,
        AlbumSort::Recent,
    ];

    /// A–Z, newest first.
    pub fn default_direction(self) -> SongSortDirection {
        match self {
            AlbumSort::Title | AlbumSort::Artist => SongSortDirection::Ascending,
            AlbumSort::Year | AlbumSort::Recent => SongSortDirection::Descending,
        }
    }
}

/// A run of albums sharing one index bucket (an initial letter), or the whole list unlabeled.
#[derive(Clone, Debug, PartialEq)]
pub struct AlbumSection {
    pub bucket: String,
    pub albums: Vec<AlbumGroup>,
}

struct KeyedAlbum {
    album: AlbumGroup,
    title: String,
    artist: String,
    year: Option<i32>,
    added: Option<i64>,
}

/// The order is total: albums equal on the chosen field fall back to title, then artist, then
/// [`AlbumGroup::key`], always A–Z whichever way the field runs.
pub fn sort(albums: &[AlbumGroup], by: AlbumSort, direction: SongSortDirection) -> Vec<AlbumGroup> {
    let mut keyed: Vec<KeyedAlbum> = albums
        .iter()
        .map(|album| KeyedAlbum {
            album: album.clone(),
            title: sort_key(album.title.as_deref()),
            artist: sort_key(album.artist.as_deref()),
            year: if by == AlbumSort::Year {
                release_year(&album.tracks)
            } else {
                None
            },
            added: if by == AlbumSort::Recent {
                album.tracks.iter().filter_map(|t| t.added_at_ms).max()
            } else {
                None
            },
        })
        .collect();
    keyed.sort_by(|left, right| {
        let field = match by {
            AlbumSort::Title => compare_text(&left.title, &right.title, direction),
            AlbumSort::Artist => compare_text(&left.artist, &right.artist, direction),
            AlbumSort::Year => compare_missing_last(left.year, right.year, direction),
            AlbumSort::Recent => compare_missing_last(left.added, right.added, direction),
        };
        field
            .then_with(|| kt::compare_utf16(&left.title, &right.title))
            .then_with(|| kt::compare_utf16(&left.artist, &right.artist))
            .then_with(|| kt::compare_utf16(&left.album.key, &right.album.key))
    });
    keyed.into_iter().map(|k| k.album).collect()
}

/// Sorted albums grouped into index buckets. Only the alphabetical sorts get letters; Year and
/// Recent return a single unlabeled section.
pub fn sections(
    albums: &[AlbumGroup],
    by: AlbumSort,
    direction: SongSortDirection,
) -> Vec<AlbumSection> {
    let sorted = sort(albums, by, direction);
    let label = match by {
        AlbumSort::Title => |a: &AlbumGroup| bucket(a.title.as_deref()),
        AlbumSort::Artist => |a: &AlbumGroup| bucket(a.artist.as_deref()),
        AlbumSort::Year | AlbumSort::Recent => {
            return if sorted.is_empty() {
                Vec::new()
            } else {
                vec![AlbumSection {
                    bucket: String::new(),
                    albums: sorted,
                }]
            };
        }
    };
    group_by(sorted, label)
        .into_iter()
        .map(|(bucket, albums)| AlbumSection { bucket, albums })
        .collect()
}

/// Blank names stay last in both directions.
fn compare_text(left: &str, right: &str, direction: SongSortDirection) -> Ordering {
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

/// An undated album cannot be placed in either direction, so it goes last in both.
pub(crate) fn compare_missing_last<T: Ord>(
    left: Option<T>,
    right: Option<T>,
    direction: SongSortDirection,
) -> Ordering {
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(l), Some(r)) => match direction {
            SongSortDirection::Ascending => l.cmp(&r),
            SongSortDirection::Descending => r.cmp(&l),
        },
    }
}
