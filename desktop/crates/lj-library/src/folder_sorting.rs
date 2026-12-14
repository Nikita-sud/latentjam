// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/FolderSorting.kt

use std::cmp::Ordering;

use crate::catalog::folder_track_order;
use crate::song_sorting::SongSortDirection;
use crate::track::TrackDescriptor;

/// How the Folders tab orders what it shows. Name orders the folders by name, in either
/// direction, and each folder's tracks in folder order. The date orders keep the folders A–Z and
/// order each folder's own tracks by a file date.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FolderSort {
    Name,
    /// Date added.
    Recent,
    /// Date modified.
    Modified,
}

/// The order of one folder's tracks.
pub type TrackOrder = dyn Fn(&TrackDescriptor, &TrackDescriptor) -> Ordering + Send + Sync;

impl FolderSort {
    pub const ALL: [FolderSort; 3] = [FolderSort::Name, FolderSort::Recent, FolderSort::Modified];

    /// A–Z for names, newest first for dates.
    pub fn default_direction(self) -> SongSortDirection {
        match self {
            FolderSort::Name => SongSortDirection::Ascending,
            FolderSort::Recent | FolderSort::Modified => SongSortDirection::Descending,
        }
    }

    /// The order of one folder's tracks under this sort in `direction`. A date order puts the
    /// undated tracks after the dated ones in both directions; ties keep folder order.
    pub fn track_order(self, direction: SongSortDirection) -> Box<TrackOrder> {
        match self {
            FolderSort::Name => Box::new(folder_track_order),
            FolderSort::Recent => {
                Box::new(move |l, r| by_date(direction, l.added_at_ms, r.added_at_ms, l, r))
            }
            FolderSort::Modified => {
                Box::new(move |l, r| by_date(direction, l.modified_at_ms, r.modified_at_ms, l, r))
            }
        }
    }
}

fn by_date(
    direction: SongSortDirection,
    l: Option<i64>,
    r: Option<i64>,
    left: &TrackDescriptor,
    right: &TrackDescriptor,
) -> Ordering {
    let by_date = match (l, r) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => match direction {
            SongSortDirection::Ascending => a.cmp(&b),
            SongSortDirection::Descending => b.cmp(&a),
        },
    };
    by_date.then_with(|| folder_track_order(left, right))
}
