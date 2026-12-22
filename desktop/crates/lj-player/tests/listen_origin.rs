// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What a listen's line says of where it came from, by real play: the collection the queue was
//! started from. No sound device is opened.

mod common;

use std::path::Path;

use common::*;
use lj_player::{
    Command, QueueSource, QueueSourceKind, RepeatMode, ShuffleMode, SmartAnswer, SmartPlanner,
    SmartRequest, TrackDescriptor,
};

fn tracks(dir: &Path, n: usize) -> Vec<TrackDescriptor> {
    (0..n)
        .map(|i| {
            let path = dir.join(format!("t{i}.flac"));
            write_flac(&path, RATE, &level(3277, 1.0, RATE));
            track(&path, &format!("t{i}"), 1_000)
        })
        .collect()
}

/// Answers every request with the next of its tracks.
struct Next(Vec<TrackDescriptor>, std::sync::mpsc::Sender<SmartAnswer>);

impl SmartPlanner for Next {
    fn plan(&mut self, request: SmartRequest) {
        let answer = match self.0.is_empty() {
            true => SmartAnswer::nothing(request.token),
            false => SmartAnswer {
                track: Some(self.0.remove(0)),
                plan_position: Some(1),
                ..SmartAnswer::nothing(request.token)
            },
        };
        self.1.send(answer).unwrap();
    }
}

fn playlist() -> Option<QueueSource> {
    Some(QueueSource::playlist("p-7", "Evening"))
}

fn start(rig: &mut Rig, source: Option<QueueSource>, tracks: &[TrackDescriptor]) {
    rig.send(Command::NextStartFrom(source));
    rig.send(Command::PlayTracks {
        tracks: tracks.to_vec(),
        index: 0,
    });
}

/// Ends the listen in progress; each listen of the log as (track, parent).
fn listens(rig: &mut Rig) -> Vec<(String, Option<String>)> {
    rig.send(Command::Pause);
    rig.run_ms(1_200);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    events
        .iter()
        .map(|e| {
            let parent = e.origin.as_ref().and_then(|o| o.parent_id.as_deref());
            (
                e.track_id.as_str().trim_start_matches("id:").to_string(),
                parent.map(str::to_string),
            )
        })
        .collect()
}

fn of(parent: Option<&str>, tracks: &[&str]) -> Vec<(String, Option<String>)> {
    tracks
        .iter()
        .map(|t| (t.to_string(), parent.map(str::to_string)))
        .collect()
}

/// As on the phone the parent is the queue's, whatever comes into it later: a track put in with
/// Play next, SMART's own, the next round under repeat, a blend from one track into the next. A
/// start that names no place, and a queue built by hand from nothing, have none.
#[test]
fn every_listen_of_a_queue_names_the_collection_it_was_started_from() {
    let dir = temp_dir("origin-parent");
    let all = tracks(&dir, 6);
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    start(&mut rig, playlist(), &all[..2]);
    rig.send(Command::PlayNext(all[2].clone()));
    rig.send(Command::SetRepeat(RepeatMode::All));
    rig.run_ms(3_500);
    let mut want = of(Some("playlist:p-7"), &["t0", "t2", "t1", "t0"]);
    assert_eq!(listens(&mut rig), want);

    rig.send(Command::SetRepeat(RepeatMode::Off));
    rig.send(Command::SetCrossfadeSeconds(1));
    let album = QueueSource::album("a|b", "B");
    start(&mut rig, Some(album), &all[3..5]);
    rig.run_ms(1_700);
    want.extend(of(Some("album:a|b"), &["t3", "t4"]));
    assert_eq!(listens(&mut rig), want);
    rig.send(Command::SetCrossfadeSeconds(0));

    let library = QueueSource::of(QueueSourceKind::Tracks);
    start(&mut rig, Some(library), &all[5..]);
    rig.run_ms(500);
    want.extend(of(None, &["t5"]));
    assert_eq!(listens(&mut rig), want);

    start(&mut rig, playlist(), &all[..1]);
    rig.send(Command::RemoveQueueItem(0));
    rig.send(Command::AddToQueue(all[1].clone()));
    rig.send(Command::Play);
    rig.run_ms(500);
    want = listens(&mut rig);
    assert_eq!(want.last(), of(None, &["t1"]).last());
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn smarts_own_tracks_keep_the_collection_the_queue_was_started_from() {
    let dir = temp_dir("origin-smart");
    let all = tracks(&dir, 3);
    let mut rig = Rig::new(config(Some(dir.join("data"))));
    let (tx, answers) = std::sync::mpsc::channel();
    (rig.core).set_smart_planner(Box::new(Next(all[1..].to_vec(), tx)));
    rig.send(Command::SetSmartAvailable(true));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    start(&mut rig, playlist(), &all);
    while let Ok(answer) = answers.try_recv() {
        rig.send(Command::SmartAnswer(answer));
    }
    rig.run_ms(2_500);
    assert_eq!(
        listens(&mut rig),
        of(Some("playlist:p-7"), &["t0", "t1", "t2"])
    );
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}
