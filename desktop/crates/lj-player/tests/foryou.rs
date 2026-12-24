// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The player's side of a For You start (ForYouPlayback.kt, ForYouPlaybackTest.kt): a start that
//! planned its queue first, and SMART's continuation appended behind a row. No sound device is
//! opened.

mod common;

use std::collections::HashMap;

use common::*;
use lj_player::{
    Command, PlayerState, QueueRow, QueueSource, QueueSourceKind, RepeatMode, TrackDescriptor,
    TrackId,
};

const L1: i16 = 3277;

fn tracks(dir: &std::path::Path, n: usize, seconds: f64) -> Vec<TrackDescriptor> {
    (0..n)
        .map(|i| {
            let path = dir.join(format!("t{i}.flac"));
            write_flac(&path, RATE, &level(L1, seconds, RATE));
            track(&path, &format!("t{i}"), (seconds * 1000.0) as i64)
        })
        .collect()
}

fn state(rig: &mut Rig) -> PlayerState {
    rig.core.publish_now().clone()
}

fn ids(s: &PlayerState) -> Vec<String> {
    s.queue.iter().map(|t| t.id.0.clone()).collect()
}

/// `smartPlanPositions(plan)`: each planned row's 1-based place.
fn positions(plan: &[TrackDescriptor]) -> HashMap<TrackId, i32> {
    plan.iter()
        .enumerate()
        .map(|(i, t)| (t.id.clone(), i as i32 + 1))
        .collect()
}

fn planned(
    all: &[TrackDescriptor],
    resume_at_ms: Option<i64>,
    unless_started_since: Option<u64>,
) -> Command {
    Command::PlayPlanned {
        tracks: vec![all[0].clone(), all[1].clone(), all[2].clone()],
        index: 0,
        positions: positions(&all[1..3]),
        resume_at_ms,
        unless_started_since,
        smart_mode: false,
    }
}

/// `aPlannedStartPlaysItsSeedAndThePlanWhenNothingIntervenes`: the seed and the plan, the plan's
/// rows remembered by their place in it, on from where the unfinished seed stopped.
#[test]
fn a_planned_start_plays_its_seed_and_the_plan_from_where_it_stopped() {
    let dir = temp_dir("foryou-planned");
    let data = dir.join("data");
    let all = tracks(&dir, 3, 2.0);
    let mut rig = Rig::new(config(Some(data)));
    let seen = state(&mut rig).user_starts;
    rig.send(planned(&all, Some(1_500), Some(seen)));
    let s = state(&mut rig);
    assert_eq!(ids(&s), vec!["id:t0", "id:t1", "id:t2"]);
    assert_eq!(s.queue_index, 0);
    assert!(s.position_ms >= 1_500, "{}", s.position_ms);
    assert_eq!(s.user_starts, seen + 1);
    // The seed's last half second, then the first planned row through.
    rig.run_ms(2_700);
    rig.send(Command::Pause);
    rig.run_ms(1_200);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    let t1 = events
        .iter()
        .find(|e| e.track_id.as_str() == "id:t1")
        .expect("t1 listened");
    assert_eq!(
        t1.origin.as_ref().and_then(|o| o.smart_plan_position),
        Some(1)
    );
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `aPickMadeWhileAStartPlansIsNotReplaced`, `aStartTheListenerMadeElsewhereWhileItPlansIsNotReplacedEither`
/// and `aTrackThatFollowedByItselfWhileAStartPlansDoesNotStopIt`.
#[test]
fn a_start_made_while_a_planned_one_plans_wins_and_a_track_that_followed_does_not() {
    let dir = temp_dir("foryou-later");
    let all = tracks(&dir, 6, 1.0);
    let mut rig = Rig::new(config(None));
    // A track that follows by itself is no start of the listener's.
    rig.send(Command::PlayTracks {
        tracks: all[3..5].to_vec(),
        index: 0,
    });
    let seen = state(&mut rig).user_starts;
    rig.run_ms(1_300);
    assert_eq!(state(&mut rig).queue_index, 1, "t4 followed t3");
    rig.send(planned(&all, None, Some(seen)));
    assert_eq!(ids(&state(&mut rig)), vec!["id:t0", "id:t1", "id:t2"]);
    // The listener picks a song while the next plan works: the plan arrives and stands down.
    let seen = state(&mut rig).user_starts;
    rig.send(Command::PlayTracks {
        tracks: all[5..].to_vec(),
        index: 0,
    });
    rig.send(planned(&all, Some(500), Some(seen)));
    let s = state(&mut rig);
    assert_eq!(ids(&s), vec!["id:t5"]);
    assert!(s.position_ms < 500, "no seek either: {}", s.position_ms);
    // A queue row tapped counts as such a start too.
    let seen = state(&mut rig).user_starts;
    rig.send(Command::PlayAt(QueueRow::now(0)));
    rig.send(planned(&all, None, Some(seen)));
    assert_eq!(ids(&state(&mut rig)), vec!["id:t5"]);
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// `aRowGetsItsContinuationAfterIt`, `repeatAllLoopsTheRowWithoutAContinuation` and the queue
/// guard of `twoQuickTapsOnTheSameRowAppendOneContinuation`.
#[test]
fn a_row_gets_its_continuation_only_while_the_queue_is_still_the_row_and_repeat_is_not_all() {
    let dir = temp_dir("foryou-append");
    let data = dir.join("data");
    let all = tracks(&dir, 5, 1.0);
    let row: Vec<TrackDescriptor> = all[..3].to_vec();
    let row_ids: Vec<TrackId> = row.iter().map(|t| t.id.clone()).collect();
    let plan: Vec<TrackDescriptor> = all[3..].to_vec();
    let append = || Command::AppendSmartPlan {
        tracks: plan.clone(),
        positions: positions(&plan),
        row: row_ids.clone(),
    };
    let mut rig = Rig::new(config(Some(data)));

    // Repeat all: the row itself loops.
    rig.send(Command::SetRepeat(RepeatMode::All));
    rig.send(Command::PlayTracks {
        tracks: row.clone(),
        index: 1,
    });
    rig.send(append());
    assert_eq!(ids(&state(&mut rig)), vec!["id:t0", "id:t1", "id:t2"]);

    // The queue changed since the row started (a track queued by hand): nothing appended.
    rig.send(Command::SetRepeat(RepeatMode::Off));
    rig.send(Command::AddToQueue(vec![all[4].clone()]));
    rig.send(append());
    assert_eq!(
        ids(&state(&mut rig)),
        vec!["id:t0", "id:t1", "id:t2", "id:t4"]
    );

    // The row as it started: the continuation follows it, the playing row keeps playing.
    rig.send(Command::PlayTracks {
        tracks: row.clone(),
        index: 1,
    });
    rig.send(append());
    let s = state(&mut rig);
    assert_eq!(ids(&s), vec!["id:t0", "id:t1", "id:t2", "id:t3", "id:t4"]);
    assert_eq!(s.queue_index, 1);
    // A second continuation for the same row finds the queue no longer the row's.
    rig.send(append());
    assert_eq!(state(&mut rig).queue.len(), 5);

    // The appended rows play as SMART's plan: t3 is remembered as the plan's first row.
    rig.run_ms(2_300);
    rig.send(Command::Pause);
    rig.run_ms(1_200);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    let t3 = events
        .iter()
        .find(|e| e.track_id.as_str() == "id:t3")
        .expect("t3 listened");
    assert_eq!(
        t3.origin.as_ref().and_then(|o| o.smart_plan_position),
        Some(1)
    );
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A start from For You logs "foryou" as its listens' parent (`parentCollectionId`); a start
/// without one logs none, and a planned start that stands down leaves no parent for the next.
#[test]
fn listens_of_a_for_you_start_log_it_as_their_parent() {
    let dir = temp_dir("foryou-parent");
    let data = dir.join("data");
    let all = tracks(&dir, 4, 1.0);
    let mut rig = Rig::new(config(Some(data)));
    rig.send(Command::NextStartFrom {
        source: Some(QueueSource::of(QueueSourceKind::ForYou)),
        surface: None,
    });
    rig.send(Command::PlayTracks {
        tracks: all[..2].to_vec(),
        index: 0,
    });
    rig.run_ms(1_300);
    // A planned start that stood down: its parent is not the next start's.
    let seen = state(&mut rig).user_starts;
    rig.send(Command::PlayAt(QueueRow::now(1)));
    rig.send(Command::NextStartFrom {
        source: Some(QueueSource::of(QueueSourceKind::ForYou)),
        surface: None,
    });
    rig.send(planned(&all, None, Some(seen)));
    rig.send(Command::PlayTracks {
        tracks: all[3..].to_vec(),
        index: 0,
    });
    rig.run_ms(1_300);
    rig.send(Command::Pause);
    rig.run_ms(1_200);
    let events = rig.core.history().unwrap().history().all_events().unwrap();
    let parents: Vec<(String, Option<String>)> = events
        .iter()
        .map(|e| {
            (
                e.track_id.as_str().to_string(),
                e.origin
                    .as_ref()
                    .and_then(|o| o.parent_id.as_deref())
                    .map(str::to_string),
            )
        })
        .collect();
    assert_eq!(
        parents[0],
        ("id:t0".to_string(), Some("foryou".to_string()))
    );
    assert_eq!(
        parents.last().unwrap(),
        &("id:t3".to_string(), None),
        "{parents:#?}"
    );
    rig.send(Command::Shutdown);
    let _ = std::fs::remove_dir_all(&dir);
}
