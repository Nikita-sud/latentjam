// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tags edited while their songs are queued: the queue, the order shuffle off returns to and the
//! saved file follow the library, and the music plays on. No sound device is opened.

mod common;

use std::path::Path;
use std::sync::Arc;

use common::*;
use lj_core::{TagInfo, Track};
use lj_player::{Command, PlayerState, ShuffleMode, TrackDescriptor};

/// The song `name` of `dir` with this title, as a scan finds it.
fn song(dir: &Path, name: &str, title: &str) -> Track {
    let path = dir.join(format!("{name}.wav"));
    if !path.exists() {
        write_wav(&path, RATE, &level(3277, 6.0, RATE));
    }
    let tags = TagInfo {
        title: Some(title.into()),
        duration_ms: 6_000,
        ..TagInfo::default()
    };
    Track::from_tags(path, tags, 0, 0)
}

fn library(dir: &Path, titles: [&str; 2]) -> Vec<Track> {
    vec![song(dir, "a", titles[0]), song(dir, "b", titles[1])]
}

fn state(rig: &mut Rig) -> PlayerState {
    rig.core.publish_now().clone()
}

fn titles(s: &PlayerState) -> Vec<&str> {
    s.queue.iter().filter_map(|t| t.title.as_deref()).collect()
}

#[test]
fn new_titles_reach_the_queue_while_it_plays_on() {
    let dir = temp_dir("edited-playing");
    let data = dir.join("data");
    let mut rig = Rig::new(config(Some(data.clone())));
    let first = library(&dir, ["a", "b"]);
    rig.send(Command::SetLibrary(first.clone().into()));
    rig.send(Command::PlayTracks {
        tracks: first.iter().map(TrackDescriptor::from).collect(),
        index: 0,
    });
    rig.run_ms(2_000);
    let before = state(&mut rig);
    // The same library again: nothing to tell.
    rig.send(Command::SetLibrary(first.into()));
    let same = state(&mut rig);
    assert_eq!(same.queue_version, before.queue_version);
    assert!(Arc::ptr_eq(&same.queue, &before.queue));

    rig.send(Command::SetLibrary(
        library(&dir, ["new a", "new b"]).into(),
    ));
    let after = state(&mut rig);
    assert_eq!(titles(&after), ["new a", "new b"]);
    let playing = after.track.as_ref().and_then(|t| t.title.as_deref());
    assert_eq!(playing, Some("new a"));
    assert!(after.playing && after.position_ms >= before.position_ms);
    let heard = rig.run_ms(1_000);
    assert!(heard.iter().all(|s| *s > 0.09), "the music was cut");
    rig.send(Command::Shutdown);
    drop(rig);

    // Kept over a restart, and edited again before anything plays.
    let mut rig = Rig::new(config(Some(data.clone())));
    let kept = state(&mut rig);
    assert_eq!(titles(&kept), ["new a", "new b"]);
    rig.send(Command::SetLibrary(
        library(&dir, ["newer a", "new b"]).into(),
    ));
    let s = state(&mut rig);
    assert_eq!(titles(&s), ["newer a", "new b"]);
    assert_eq!((s.queue_index, s.position_ms), (0, kept.position_ms));
    assert!(!s.playing);
    rig.send(Command::Shutdown);
    drop(rig);
    let mut rig = Rig::new(config(Some(data)));
    assert_eq!(titles(&state(&mut rig)), ["newer a", "new b"]);
}

/// A song that waits only in the order shuffle off returns to.
#[test]
fn new_titles_reach_the_order_shuffle_off_returns_to() {
    let dir = temp_dir("edited-source");
    let data = dir.join("data");
    let mut rig = Rig::new(config(Some(data.clone())));
    rig.send(Command::SetSmartAvailable(true));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    let first = library(&dir, ["a", "b"]);
    rig.send(Command::PlayTracks {
        tracks: first.iter().map(TrackDescriptor::from).collect(),
        index: 0,
    });
    rig.send(Command::SetLibrary(library(&dir, ["a", "new b"]).into()));
    assert_eq!(titles(&state(&mut rig)), ["a"]);
    // Ended without a word: what was saved at the edit is there.
    drop(rig);
    let mut rig = Rig::new(config(Some(data)));
    rig.send(Command::SetShuffleMode(ShuffleMode::Off));
    assert_eq!(titles(&state(&mut rig)), ["a", "new b"]);
}
