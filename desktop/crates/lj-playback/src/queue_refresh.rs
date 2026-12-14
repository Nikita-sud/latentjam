// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Swapping fresher track descriptors into a queue (port of `QueueRefresh.kt`).

use std::collections::HashMap;

use crate::model::{TrackDescriptor, TrackId};

/// `queue` with each track `updates` holds a fresher copy of swapped in, by id, order kept.
/// `None` when nothing differs, so a controller can skip republishing.
pub fn refreshed_tracks(
    queue: &[TrackDescriptor],
    updates: &HashMap<TrackId, TrackDescriptor>,
) -> Option<Vec<TrackDescriptor>> {
    let mut changed = false;
    let refreshed: Vec<TrackDescriptor> = queue
        .iter()
        .map(|track| match updates.get(&track.id) {
            Some(fresh) if fresh != track => {
                changed = true;
                fresh.clone()
            }
            _ => track.clone(),
        })
        .collect();
    if changed {
        Some(refreshed)
    } else {
        None
    }
}

/// The queue rows, by index in `queue_ids`, that `updates` refreshes, each with whether its cover
/// changed: whether `previous_artwork_uris`, the covers held before the refresh, lacks the track or
/// names another cover. Only those rows get their artwork republished, so a title edit keeps a
/// generated cover, and one song's new cover leaves the rest of its album as it was.
///
/// `previous_tracks` holds the tracks as they were before the refresh, where known (Kotlin's
/// default is an empty map). A library pass hands over every track; a row whose track is as it
/// was is left out, so one retagged song does not republish every row of a queued library.
///
/// As in Kotlin, both maps are read by the fresh descriptor's own id, not by the row's id.
pub fn refreshed_items(
    queue_ids: &[String],
    previous_artwork_uris: &HashMap<TrackId, Option<String>>,
    updates: &HashMap<TrackId, TrackDescriptor>,
    previous_tracks: &HashMap<TrackId, Option<TrackDescriptor>>,
) -> Vec<(usize, bool)> {
    queue_ids
        .iter()
        .enumerate()
        .filter_map(|(index, id)| {
            let fresh = updates.get(&TrackId(id.clone()))?;
            if previous_tracks.get(&fresh.id).and_then(Option::as_ref) == Some(fresh) {
                return None;
            }
            let unchanged_cover = previous_artwork_uris
                .get(&fresh.id)
                .is_some_and(|previous| *previous == fresh.artwork_uri);
            Some((index, !unchanged_cover))
        })
        .collect()
}

#[cfg(test)]
mod tests;
