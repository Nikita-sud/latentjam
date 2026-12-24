// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A command about a row of the queue means the entry the listener saw there, also when the queue
//! has changed on the command's way. No sound device is opened.

mod common;

use common::*;
use lj_player::{Command, PlayerState, QueueRow, TrackDescriptor};

/// a to f queued, a playing; the state the listener sees; then a song above leaves the queue.
fn changed_since(name: &str) -> (Rig, PlayerState, Vec<TrackDescriptor>) {
    let dir = temp_dir(name);
    let songs: Vec<TrackDescriptor> = (["a", "b", "c", "d", "e", "f"].iter().zip(1i16..))
        .map(|(id, n)| {
            let path = dir.join(format!("{id}.wav"));
            write_wav(&path, RATE, &level(n * 1000, 2.0, RATE));
            track(&path, id, 2_000)
        })
        .collect();
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: songs.clone(),
        index: 0,
    });
    rig.run_ms(200);
    let seen = rig.core.publish_now().clone();
    rig.send(Command::RemoveTracks([songs[1].id.clone()].into()));
    assert_eq!(queue(&mut rig), "acdef");
    (rig, seen, songs)
}

fn queue(rig: &mut Rig) -> String {
    let queue = rig.core.publish_now().queue.clone();
    queue.iter().map(|t| t.title.clone().unwrap()).collect()
}

fn row(seen: &PlayerState, row: usize) -> QueueRow {
    seen.queue_row(row)
}

#[test]
fn a_row_that_moved_is_removed_moved_and_played_where_it_is() {
    let (mut rig, seen, _) = changed_since("rows-moved");
    // d, seen in row 3; pressed twice, it goes once.
    rig.send(Command::RemoveQueueItem(row(&seen, 3)));
    rig.send(Command::RemoveQueueItem(row(&seen, 3)));
    assert_eq!(queue(&mut rig), "acef");
    // f to right behind c.
    let from = row(&seen, 5);
    rig.send(Command::MoveQueueItem { from, to: 3 });
    assert_eq!(queue(&mut rig), "acfe");
    rig.send(Command::PlayAt(row(&seen, 4)));
    let s = rig.core.publish_now();
    assert_eq!(s.track.as_ref().unwrap().title.as_deref(), Some("e"));
}

#[test]
fn a_row_that_left_is_not_taken_for_another() {
    let (mut rig, seen, songs) = changed_since("rows-left");
    let starts = seen.user_starts;
    rig.send(Command::PlayAt(row(&seen, 1)));
    rig.send(Command::RemoveQueueItem(row(&seen, 1)));
    let from = row(&seen, 1);
    rig.send(Command::MoveQueueItem { from, to: 4 });
    assert_eq!(queue(&mut rig), "acdef");
    let s = rig.core.publish_now().clone();
    assert_eq!((s.queue_index, s.user_starts), (0, starts));
    // Another queue started meanwhile holds the same song: it is not the entry seen.
    rig.send(Command::PlayTracks {
        tracks: songs,
        index: 2,
    });
    rig.send(Command::RemoveQueueItem(row(&seen, 3)));
    assert_eq!(queue(&mut rig), "abcdef");
}
