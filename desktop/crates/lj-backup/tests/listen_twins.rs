// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// A merged backup may hold a listen in another form than the log: imported from a scrobbler on one
// side and heard in the app on the other, or counted for another copy of the song.

mod common;

use std::sync::Arc;

use common::*;
use lj_backup::{RestoreMode, Sections};
use lj_history::ListenEvent;
use lj_library::TrackDescriptor;

const AT: i64 = 1_600_000_000_000;
const LENGTH: i64 = 200_000;

fn song(id: &str) -> TrackDescriptor {
    track(id, "Song", "Band", "Album", LENGTH)
}

fn imported(id: &str, at: i64) -> ListenEvent {
    ListenEvent::new(hid(id), at, LENGTH, Some(LENGTH), true, false)
}

fn heard(id: &str, at: i64) -> ListenEvent {
    ListenEvent::new(hid(id), at, 150_000, Some(LENGTH), false, false).with_listened_ms(149_000)
}

/// What a device of `tracks` with `own` has after each of two merges of a backup with `other`.
fn merged(
    tracks: &[TrackDescriptor],
    own: &[ListenEvent],
    other_tracks: &[TrackDescriptor],
    other: &[ListenEvent],
) -> Vec<ListenEvent> {
    let mut source = device(other_tracks.to_vec());
    other.iter().for_each(|e| source.record(e.clone()));
    let backup = source.export();
    let mut home = device(tracks.to_vec());
    own.iter().for_each(|e| home.record(e.clone()));
    home.import(&backup, RestoreMode::Merge);
    let once = home.events();
    home.import(&backup, RestoreMode::Merge);
    assert_eq!(once, home.events(), "the second merge changes nothing");
    once
}

#[test]
fn a_heard_listen_is_not_joined_by_its_imported_form_from_a_backup() {
    let songs = [song("song")];
    let other = imported("song", AT + 90_000_000);
    let own = [heard("song", AT + 321), other.clone()];
    let backup = [imported("song", AT + 30_000), other];
    assert_eq!(own.to_vec(), merged(&songs, &own, &songs, &backup));
}

#[test]
fn a_heard_listen_from_a_backup_takes_the_place_of_its_imported_form() {
    let songs = [song("song")];
    let other = imported("song", AT + 90_000_000);
    let own = [imported("song", AT + 30_000), other.clone()];
    let backup = [heard("song", AT + 321), other];
    assert_eq!(backup.to_vec(), merged(&songs, &own, &songs, &backup));
}

#[test]
fn an_imported_listen_further_away_or_of_another_song_stays() {
    let songs = [song("song"), track("else", "Else", "Band", "Album", LENGTH)];
    let own = [heard("song", AT + 1)];
    let backup = [imported("else", AT + 1_000), imported("song", AT + 121_000)];
    let all = [own.to_vec(), backup.to_vec()].concat();
    assert_eq!(all, merged(&songs, &own, &songs, &backup));
}

#[test]
fn two_listens_heard_in_the_app_stay_two() {
    let songs = [song("song")];
    let own = [heard("song", AT + 1), heard("song", AT + 2_001)];
    let backup = [heard("song", AT + 1_001), heard("song", AT + 2_001)];
    let starts: Vec<i64> = merged(&songs, &own, &songs, &backup)
        .iter()
        .map(|e| e.started_at_ms - AT)
        .collect();
    assert_eq!(vec![1, 1_001, 2_001], starts);
}

#[test]
fn listens_both_sides_hold_side_by_side_stay() {
    let songs = [song("song")];
    let own = [heard("song", AT + 321), imported("song", AT + 30_000)];
    assert_eq!(own.to_vec(), merged(&songs, &own, &songs, &own));
    // One the backup alone has beside a listen both hold was there beside it.
    assert_eq!(own.to_vec(), merged(&songs, &own[..1], &songs, &own));
}

#[test]
fn of_two_imported_forms_the_more_exact_stays() {
    // 1_600_000_020_000 is a whole minute.
    let minute = imported("song", AT + 20_000);
    let exact = imported("song", AT + 47_000);
    let songs = [song("song")];
    for (own, backup) in [(&minute, &exact), (&exact, &minute)] {
        let all = merged(
            &songs,
            std::slice::from_ref(own),
            &songs,
            std::slice::from_ref(backup),
        );
        assert_eq!(vec![exact.clone()], all);
    }
    // A repeat of a short song, a whole play apart.
    let short = [track("short", "Short", "Band", "Album", 60_000)];
    let play = |at: i64| ListenEvent::new(hid("short"), at, 60_000, Some(60_000), true, false);
    let (first, second) = (play(AT + 1_000), play(AT + 61_000));
    assert_eq!(
        vec![first.clone(), second.clone()],
        merged(&short, &[first], &short, &[second])
    );
}

#[test]
fn a_listen_the_log_has_for_another_copy_is_not_added_again() {
    let here = [
        song("copy"),
        track("other", "Song", "Band", "Single", LENGTH),
    ];
    let there = [track("other", "Song", "Band", "Single", LENGTH)];
    let own = [heard("copy", AT + 1), imported("copy", AT + 600_000)];
    let backup = [
        heard("other", AT + 1),
        imported("other", AT + 600_000),
        heard("other", AT + 900_001),
    ];
    let all = [own.to_vec(), vec![backup[2].clone()]].concat();
    assert_eq!(all, merged(&here, &own, &there, &backup));
    // Nor in its imported form.
    let form = [imported("other", AT + 5_000)];
    assert_eq!(own[..1].to_vec(), merged(&here, &own[..1], &there, &form));
}

/// All of one song and close together, where pairing each with each would never end.
#[test]
fn many_listens_of_one_song_are_merged_in_one_pass() {
    const LISTENS: i64 = 100_000;
    let songs = vec![song("song")];
    let mut home = device(songs.clone());
    let own: Vec<Arc<ListenEvent>> = (0..LISTENS)
        .map(|i| Arc::new(heard("song", AT + i)))
        .collect();
    home.history().replace_shared(own).unwrap();
    let mut snapshot = empty_snapshot();
    snapshot.tracks = vec![reference(&songs[0])];
    snapshot.listening_history = (0..LISTENS)
        .map(|i| {
            // Half are the app's own.
            if i % 2 == 0 {
                backup_event(&heard("song", AT + LISTENS + i))
            } else {
                backup_event(&imported("song", AT + (i % 200) * 1_000))
            }
        })
        .collect();
    home.restore(&snapshot, RestoreMode::Merge, Sections::default())
        .unwrap();
    let events = home.events();
    assert_eq!(LISTENS + LISTENS / 2, events.len() as i64);
    assert!(events.iter().all(|e| !e.is_imported()));
}
