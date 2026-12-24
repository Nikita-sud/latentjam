// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Which row of the queue a command means. The queue may change between the moment the listener
//! saw it and the moment the command is taken (a song is gone, SMART trims or adds rows): the
//! command carries the queue as it was seen, and the player finds the same entry in its own.

use std::sync::Arc;

use lj_playback::model::TrackDescriptor;
use lj_playback::temporary::is_temporary_track_id;

/// A row of the queue, as the listener saw it ([`PlayerState::queue_row`]).
///
/// [`PlayerState::queue_row`]: crate::PlayerState::queue_row
#[derive(Clone, Debug)]
pub struct QueueRow {
    pub(crate) row: usize,
    /// The queue seen, and its version; `None`: the player's own, whatever it is by then.
    pub(crate) seen: Option<(Arc<[TrackDescriptor]>, u64)>,
}

impl QueueRow {
    /// Row `row` of the queue the player has when it takes the command.
    pub fn now(row: usize) -> QueueRow {
        QueueRow { row, seen: None }
    }
}

/// The same song, also when an opened file has become the library's track since.
fn same(a: &TrackDescriptor, b: &TrackDescriptor) -> bool {
    a.id == b.id
        || ((is_temporary_track_id(&a.id.0) || is_temporary_track_id(&b.id.0))
            && a.audio_uri.is_some()
            && a.audio_uri == b.audio_uri)
}

/// Where the entry at `row` of the queue `seen` is in `now`; `None` when it left, or when a song
/// queued several times leaves open which of its entries it is.
pub(crate) fn entry_now(
    seen: &[TrackDescriptor],
    now: &[TrackDescriptor],
    row: usize,
) -> Option<usize> {
    let entry = seen.get(row)?;
    // A change in one place leaves the rows before it, and those after it counted from the end.
    if now.len() > row && seen.iter().zip(now).take(row + 1).all(|(a, b)| same(a, b)) {
        return Some(row);
    }
    let after = seen.len() - row;
    let mut ends = seen.iter().rev().zip(now.iter().rev()).take(after);
    if now.len() >= after && ends.all(|(a, b)| same(a, b)) {
        return Some(now.len() - after);
    }
    let rows = |queue: &[TrackDescriptor]| -> Vec<usize> {
        (0..queue.len())
            .filter(|&r| same(&queue[r], entry))
            .collect()
    };
    let (before, there) = (rows(seen), rows(now));
    let nth = before.iter().position(|&r| r == row)?;
    there
        .get(nth)
        .copied()
        .filter(|_| before.len() == there.len())
}

/// Where `now`'s row `from` goes when the entry seen at `seen_from` was put at `to`: behind the
/// entry it was put behind, else before the one it was put before.
pub(crate) fn place_now(
    seen: &[TrackDescriptor],
    now: &[TrackDescriptor],
    (seen_from, from): (usize, usize),
    to: usize,
) -> Option<usize> {
    // The entry seen at `place` once the moved one is lifted out, and where it is now likewise.
    let neighbour = |place: usize| {
        let row = entry_now(seen, now, place + usize::from(place >= seen_from))?;
        (row != from).then(|| row - usize::from(row > from))
    };
    let above = to.checked_sub(1).and_then(neighbour);
    above.map(|row| row + 1).or_else(|| neighbour(to))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lj_playback::model::TrackId;

    fn queue(ids: &str) -> Vec<TrackDescriptor> {
        let track = |c: char| TrackDescriptor::new(TrackId(c.to_string()));
        ids.chars().map(track).collect()
    }

    #[test]
    fn an_entry_is_found_where_it_is_now() {
        for (seen, now, row, found) in [
            ("abcde", "abcde", 2, Some(2)),
            ("abcde", "bcde", 2, Some(1)),
            ("abcde", "abcdefg", 4, Some(4)),
            ("abcde", "cdefg", 3, Some(1)),
            ("abcde", "edcba", 1, Some(3)),
            ("abcde", "abde", 2, None),
            ("abcde", "", 0, None),
            // One song in two entries.
            ("abcb", "bcb", 1, Some(0)),
            ("abcb", "bcb", 3, Some(2)),
            ("abcb", "xbacb", 1, Some(1)),
            ("abcbd", "xbde", 1, None),
        ] {
            let at = entry_now(&queue(seen), &queue(now), row);
            assert_eq!(at, found, "row {row} of {seen} in {now}");
        }
    }

    #[test]
    fn a_moved_entry_lands_beside_the_one_it_was_put_beside() {
        for (seen, now, from, to, found) in [
            // d behind a, whose row moved up.
            ("xabcd", "abcd", 4, 2, Some(1)),
            // d to the top, before a; more rows came above it.
            ("abcd", "xyabcd", 3, 0, Some(2)),
            // a down behind c.
            ("abcd", "xabcd", 0, 2, Some(3)),
            // Behind b, which left: before c.
            ("abcd", "acd", 3, 2, Some(1)),
            ("abcd", "xd", 3, 2, None),
        ] {
            let (seen, now) = (queue(seen), queue(now));
            let there = entry_now(&seen, &now, from).unwrap();
            let place = place_now(&seen, &now, (from, there), to);
            assert_eq!(place, found, "{from} to {to}");
        }
    }
}
