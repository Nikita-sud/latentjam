// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! SMART's queue in the player, with a planner the test answers by hand: the phone's rules for
//! the shuffle modes, the top-up, its guards, the labels, the history's SMART origins and the
//! saved state (PlaybackController.ios.kt; ForYouPlayback.kt for the curated start). No sound
//! device is opened.

mod common;

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use common::*;
use lj_player::{
    Command, PlayerState, QueueRow, QueueSource, QueueSourceKind, ShuffleMode, SmartAnswer,
    SmartPlanner, SmartRequest, TrackDescriptor, TrackId,
};

/// The planner: keeps every request for the test to answer.
#[derive(Clone, Default)]
struct Requests(Arc<Mutex<Vec<SmartRequest>>>);

impl SmartPlanner for Requests {
    fn plan(&mut self, request: SmartRequest) {
        self.0.lock().unwrap().push(request);
    }
}

impl Requests {
    fn take(&self) -> Vec<SmartRequest> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }

    fn only(&self) -> SmartRequest {
        let mut all = self.take();
        assert_eq!(all.len(), 1, "one request at a time: {all:#?}");
        all.remove(0)
    }
}

const L1: i16 = 3277;

/// `n` tracks of `seconds` each, ids "id:t0".."id:t{n-1}".
fn tracks(dir: &std::path::Path, n: usize, seconds: f64) -> Vec<TrackDescriptor> {
    (0..n)
        .map(|i| {
            let path = dir.join(format!("t{i}.flac"));
            write_flac(&path, RATE, &level(L1, seconds, RATE));
            track(&path, &format!("t{i}"), (seconds * 1000.0) as i64)
        })
        .collect()
}

fn smart_rig(data: Option<std::path::PathBuf>) -> (Rig, Requests) {
    let mut rig = Rig::new(config(data));
    let requests = Requests::default();
    rig.core.set_smart_planner(Box::new(requests.clone()));
    rig.send(Command::SetSmartAvailable(true));
    (rig, requests)
}

fn state(rig: &mut Rig) -> PlayerState {
    rig.core.publish_now().clone()
}

fn ids(s: &PlayerState) -> Vec<String> {
    s.queue.iter().map(|t| t.id.0.clone()).collect()
}

fn id(name: &str) -> TrackId {
    TrackId(format!("id:{name}"))
}

fn answer(request: &SmartRequest, track: &TrackDescriptor, position: i32) -> Command {
    Command::SmartAnswer(SmartAnswer {
        token: request.token,
        track: Some(track.clone()),
        plan_position: Some(position),
        personal_changed: None,
        continuation: false,
    })
}

/// A tapped track in SMART plays alone; SMART is asked for the track after it with the queue's
/// tail, the window before it, everything queued, and the started list as the pool while no
/// eligible library was supplied. Each answer joins the queue and the next pass asks again,
/// until the queue holds its length ahead.
#[test]
fn smart_plays_the_tapped_track_and_tops_up_one_track_at_a_time() {
    let dir = temp_dir("smart-topup");
    let all = tracks(&dir, 6, 2.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetSmartQueueLength(2));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 2,
    });
    let s = state(&mut rig);
    assert_eq!(ids(&s), vec!["id:t2"]);
    assert_eq!(s.shuffle_mode, ShuffleMode::Smart);
    assert!(s.smart_planning, "nothing after the playing track yet");
    let first = requests.only();
    assert_eq!(first.seed.id, id("t2"));
    assert!(first.recent_ids.is_empty());
    assert_eq!(first.queued, HashSet::from([id("t2")]));
    assert_eq!(first.pool.as_ref().map(|p| p.len()), Some(6));
    assert!(first.may_continue);

    rig.send(answer(&first, &all[4], 1));
    let second = requests.only();
    assert_eq!(second.seed.id, id("t4"));
    assert_eq!(second.recent_ids, vec![id("t2")]);
    assert_eq!((first.taken, second.taken), (None, Some(first.token)));
    assert!(
        !state(&mut rig).smart_planning,
        "a track is queued after the playing one"
    );
    rig.send(answer(&second, &all[0], 2));
    assert!(requests.take().is_empty(), "two ahead: full");
    assert_eq!(ids(&state(&mut rig)), vec!["id:t2", "id:t4", "id:t0"]);

    // Playing on to the next row makes room for one more.
    rig.send(Command::Next);
    let third = requests.only();
    assert_eq!(third.seed.id, id("t0"));
    assert_eq!(third.recent_ids, vec![id("t2"), id("t4")]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// An answer for a queue that changed meanwhile is dropped (`canCommitSmartAppend`), and so is
/// one with a stale token; a chosen track already queued is never appended.
#[test]
fn an_answer_for_a_queue_that_changed_is_dropped() {
    let dir = temp_dir("smart-guard");
    let all = tracks(&dir, 5, 2.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 0,
    });
    let first = requests.only();
    // The listener adds a track by hand while SMART chooses.
    rig.send(Command::AddToQueue(vec![all[3].clone()]));
    rig.send(answer(&first, &all[1], 1));
    assert_eq!(ids(&state(&mut rig)), vec!["id:t0", "id:t3"]);
    // The pass after it plans from the new tail.
    let second = requests.only();
    assert_eq!(second.seed.id, id("t3"));
    assert_eq!(second.taken, None, "SMART learns that it was not taken");
    // An old token changes nothing; a track already queued is not appended.
    rig.send(answer(&first, &all[2], 1));
    assert_eq!(ids(&state(&mut rig)), vec!["id:t0", "id:t3"]);
    rig.send(answer(&second, &all[0], 1));
    assert_eq!(ids(&state(&mut rig)), vec!["id:t0", "id:t3"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// SMART with nothing to add is not asked again for the same tail until something changes.
#[test]
fn nothing_to_add_is_not_asked_again_until_the_queue_changes() {
    let dir = temp_dir("smart-stall");
    let all = tracks(&dir, 4, 2.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 0,
    });
    let first = requests.only();
    rig.send(Command::SmartAnswer(SmartAnswer::nothing(first.token)));
    rig.run_ms(300);
    assert!(requests.take().is_empty());
    // A new eligible library is a reason to ask again.
    let eligible: HashSet<TrackId> = all.iter().map(|t| t.id.clone()).collect();
    rig.send(Command::SetSmartLibrary(Arc::new(eligible)));
    let again = requests.only();
    assert_eq!(again.seed.id, id("t0"));
    assert!(
        again.pool.is_none(),
        "the eligible library is SMART's pool now"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// SMART that abstains for a while (the analysis has only begun) keeps the music going with songs of
/// the library, three at a time: it is asked again as the songs play on, and at the end.
#[test]
fn smart_that_had_nothing_is_asked_again_at_the_next_song_and_at_the_end() {
    let dir = temp_dir("smart-again");
    let all = tracks(&dir, 6, 0.5);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 0,
    });
    for next in &all[1..4] {
        let asked = requests.only();
        assert!(asked.may_continue);
        rig.send(Command::SmartAnswer(SmartAnswer {
            token: asked.token,
            track: Some(next.clone()),
            plan_position: None,
            personal_changed: None,
            continuation: true,
        }));
    }
    let full = requests.only();
    assert!(!full.may_continue, "three are enough for now");
    rig.send(Command::SmartAnswer(SmartAnswer::nothing(full.token)));
    assert!(requests.take().is_empty());

    for left in [2, 1, 0] {
        rig.send(Command::Next);
        let again = requests.only();
        assert_eq!(again.seed.id, id("t3"));
        assert!(again.may_continue, "{left} ahead");
        rig.send(Command::SmartAnswer(SmartAnswer::nothing(again.token)));
        assert!(requests.take().is_empty(), "once for each song");
    }
    // The last song plays to its end; by now SMART knows what comes next.
    rig.run_ms(1_500);
    let last = requests.only();
    rig.send(answer(&last, &all[4], 1));
    let s = state(&mut rig);
    assert!(s.playing);
    assert_eq!(s.queue_index, 4);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The mode button: off → shuffle → SMART → off, SMART left out while it is not available; a
/// SMART queue whose SMART is switched off goes on in plain order with what it holds.
#[test]
fn the_mode_button_cycles_through_smart_only_while_it_is_available() {
    let dir = temp_dir("smart-cycle");
    let all = tracks(&dir, 4, 2.0);
    let mut rig = Rig::new(config(None));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 1,
    });
    rig.send(Command::ToggleShuffle);
    assert_eq!(state(&mut rig).shuffle_mode, ShuffleMode::On);
    rig.send(Command::ToggleShuffle);
    assert_eq!(state(&mut rig).shuffle_mode, ShuffleMode::Off);
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    assert_eq!(
        state(&mut rig).shuffle_mode,
        ShuffleMode::Off,
        "not available"
    );

    rig.send(Command::SetSmartAvailable(true));
    rig.send(Command::ToggleShuffle);
    rig.send(Command::ToggleShuffle);
    let s = state(&mut rig);
    assert_eq!(s.shuffle_mode, ShuffleMode::Smart);
    assert!(s.smart_available);
    rig.send(Command::SetSmartAvailable(false));
    let s = state(&mut rig);
    assert_eq!(s.shuffle_mode, ShuffleMode::Off);
    assert_eq!(
        s.track.as_ref().unwrap().id,
        id("t1"),
        "the current track goes on"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Entering SMART keeps of the queue only the playing row and up to ten before it; the rows
/// ahead go, and SMART plans on from the playing track.
#[test]
fn entering_smart_keeps_the_last_ten_rows_and_drops_the_rows_ahead() {
    let dir = temp_dir("smart-enter");
    let all = tracks(&dir, 16, 1.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 13,
    });
    assert!(requests.take().is_empty(), "plain order asks nothing");
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    let s = state(&mut rig);
    let expected: Vec<String> = (2..=13).map(|i| format!("id:t{i}")).collect();
    assert_eq!(ids(&s), expected[1..].to_vec());
    assert_eq!(s.queue_index, 10);
    let request = requests.only();
    assert_eq!(request.seed.id, id("t13"));
    assert_eq!(request.recent_ids.len(), 10);
    // Back to plain order: the started list around the playing track.
    rig.send(Command::SetShuffleMode(ShuffleMode::Off));
    let s = state(&mut rig);
    assert_eq!(s.queue.len(), 16);
    assert_eq!(s.queue_index, 13);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A curated start (`playInOrder`) keeps its rows in SMART and SMART continues after the last;
/// a policy change keeps the rest of it and the rows queued by hand, and drops SMART's own rows
/// (`invalidateSmartFuture`).
#[test]
fn a_curated_start_keeps_its_rows_and_a_policy_change_drops_only_smart_rows() {
    let dir = temp_dir("smart-curated");
    let all = tracks(&dir, 8, 2.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetSmartQueueLength(4));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayInOrder {
        tracks: all[..3].to_vec(),
        index: 0,
    });
    let first = requests.only();
    assert_eq!(
        first.seed.id,
        id("t2"),
        "SMART continues after the last row"
    );
    rig.send(answer(&first, &all[5], 1));
    let second = requests.only();
    rig.send(Command::AddToQueue(vec![all[7].clone()]));
    rig.send(answer(&second, &all[6], 2));
    let _ = requests.take();
    assert_eq!(
        ids(&state(&mut rig)),
        vec!["id:t0", "id:t1", "id:t2", "id:t5", "id:t7"]
    );
    rig.send(Command::InvalidateSmartFuture);
    assert_eq!(
        ids(&state(&mut rig)),
        vec!["id:t0", "id:t1", "id:t2", "id:t7"],
        "the curated rows and the row queued by hand stay"
    );
    assert_eq!(requests.only().seed.id, id("t7"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A new eligible library drops SMART's rows ahead that left it; rows the listener chose stay.
#[test]
fn smart_rows_that_left_the_eligible_library_go() {
    let dir = temp_dir("smart-eligible");
    let all = tracks(&dir, 6, 2.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetSmartQueueLength(3));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 0,
    });
    for pick in [1, 2] {
        let r = requests.only();
        rig.send(answer(&r, &all[pick], pick as i32));
    }
    rig.send(Command::AddToQueue(vec![all[5].clone()]));
    let _ = requests.take();
    // t1 is excluded now; t5 too, but the listener queued it.
    let eligible: HashSet<TrackId> = [0, 2, 3, 4].iter().map(|i| all[*i].id.clone()).collect();
    rig.send(Command::SetSmartLibrary(Arc::new(eligible)));
    assert_eq!(
        ids(&state(&mut rig)),
        vec!["id:t0", "id:t2", "id:t5"],
        "{:?}",
        requests.take()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A removed track stays out of this queue's top-ups; queueing it by hand takes that back.
#[test]
fn a_removed_track_stays_out_until_it_is_queued_by_hand() {
    let dir = temp_dir("smart-removed");
    let all = tracks(&dir, 5, 2.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetSmartQueueLength(2));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 0,
    });
    let r = requests.only();
    rig.send(answer(&r, &all[1], 1));
    let r = requests.only();
    rig.send(Command::RemoveQueueItem(QueueRow::now(1)));
    rig.send(answer(&r, &all[2], 2));
    let r = requests.only();
    assert!(r.removed.contains(&id("t1")), "{r:?}");
    // Queued by hand while SMART chooses: the answer is for another queue, and the next request,
    // made at once, no longer holds the track out.
    rig.send(Command::AddToQueue(vec![all[1].clone()]));
    let next = requests.only();
    assert_eq!(next.seed.id, id("t1"));
    assert!(next.removed.is_empty(), "{next:?}");
    let before = ids(&state(&mut rig));
    rig.send(answer(&r, &all[3], 3));
    assert_eq!(ids(&state(&mut rig)), before);
    assert!(requests.take().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A SMART queue that ran out while playing starts the track SMART adds at once; Next pressed at
/// the end moves on as soon as SMART adds one.
#[test]
fn a_queue_that_ran_out_resumes_with_the_track_smart_adds() {
    let dir = temp_dir("smart-resume");
    let all = tracks(&dir, 4, 0.5);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetSmartQueueLength(1));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 0,
    });
    let r = requests.only();
    rig.run_ms(1_500);
    let s = state(&mut rig);
    assert!(!s.playing, "the queue ran out");
    rig.send(answer(&r, &all[2], 1));
    let s = state(&mut rig);
    assert_eq!(s.track.as_ref().unwrap().id, id("t2"));
    assert!(s.playing);

    // Next at the end waits for SMART.
    let r = requests.only();
    rig.send(Command::Next);
    assert_eq!(state(&mut rig).track.as_ref().unwrap().id, id("t2"));
    rig.send(answer(&r, &all[3], 1));
    let s = state(&mut rig);
    assert_eq!(s.track.as_ref().unwrap().id, id("t3"));
    // A paused queue that ran out stays where it is.
    let r = requests.only();
    rig.send(Command::Pause);
    rig.run_ms(1_000);
    rig.send(answer(&r, &all[1], 1));
    let s = state(&mut rig);
    assert_eq!(s.track.as_ref().unwrap().id, id("t3"));
    assert!(!s.playing);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The queue ran out while SMART was still choosing. Next asks for the song to come, and it plays;
/// Pause wants the silence.
#[test]
fn next_after_a_queue_ran_out_plays_what_smart_adds() {
    let dir = temp_dir("smart-next-after-end");
    let all = tracks(&dir, 4, 0.5);
    for (command, plays) in [(Command::Next, true), (Command::Pause, false)] {
        let (mut rig, requests) = smart_rig(None);
        rig.send(Command::SetSmartQueueLength(1));
        rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
        rig.send(Command::PlayTracks {
            tracks: all.clone(),
            index: 0,
        });
        let r = requests.only();
        rig.run_ms(1_500);
        assert!(!state(&mut rig).playing, "the queue ran out");
        rig.send(command);
        rig.send(answer(&r, &all[2], 1));
        let s = state(&mut rig);
        assert_eq!(ids(&s), ["id:t0", "id:t2"]);
        assert_eq!((s.playing, s.queue_index), (plays, i32::from(plays)));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The whole library is SMART's again, as after a scan: it is asked once more.
fn scanned(rig: &mut Rig, requests: &Requests, all: &[TrackDescriptor]) {
    // SMART is asked once more at the end of the queue, and has nothing still.
    for r in requests.take() {
        rig.send(Command::SmartAnswer(SmartAnswer::nothing(r.token)));
    }
    assert!(
        requests.take().is_empty(),
        "not asked again before the scan"
    );
    let eligible: HashSet<TrackId> = all.iter().map(|t| t.id.clone()).collect();
    rig.send(Command::SetSmartLibrary(Arc::new(eligible)));
}

/// Next at the end while SMART has nothing to add does nothing: a track it adds much later
/// waits its turn, and the song playing then is not cut off.
#[test]
fn next_with_nothing_to_come_does_not_skip_later() {
    let dir = temp_dir("smart-late-next");
    let all = tracks(&dir, 4, 8.0);
    for asked_before in [true, false] {
        let (mut rig, requests) = smart_rig(None);
        rig.send(Command::SetSmartQueueLength(1));
        rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
        rig.send(Command::PlayTracks {
            tracks: all.clone(),
            index: 0,
        });
        let r = requests.only();
        let nothing = Command::SmartAnswer(SmartAnswer::nothing(r.token));
        // The answer "nothing" comes before Next, or after it.
        if asked_before {
            rig.send(nothing);
            rig.send(Command::Next);
        } else {
            rig.send(Command::Next);
            rig.send(nothing);
        }
        rig.run_ms(1_000);
        scanned(&mut rig, &requests, &all);
        let r = requests.only();
        rig.send(answer(&r, &all[2], 1));
        rig.run_ms(500);
        let s = state(&mut rig);
        assert_eq!(ids(&s), ["id:t0", "id:t2"], "{asked_before}");
        assert_eq!((s.playing, s.queue_index), (true, 0), "{asked_before}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The queue ran out and SMART had nothing to go on with: a track it adds after a later scan
/// does not start music in a room that has been silent since.
#[test]
fn a_queue_that_ended_for_good_stays_silent() {
    let dir = temp_dir("smart-ended");
    let all = tracks(&dir, 4, 0.5);
    for answered_before in [true, false] {
        let (mut rig, requests) = smart_rig(None);
        rig.send(Command::SetSmartQueueLength(1));
        rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
        rig.send(Command::PlayTracks {
            tracks: all.clone(),
            index: 0,
        });
        let r = requests.only();
        let nothing = Command::SmartAnswer(SmartAnswer::nothing(r.token));
        // SMART says so while the song still plays, or after its end.
        if answered_before {
            rig.send(nothing);
            rig.run_ms(1_500);
        } else {
            rig.run_ms(1_500);
            rig.send(nothing);
        }
        assert!(!state(&mut rig).playing, "the queue ran out");
        rig.run_ms(5_000);
        scanned(&mut rig, &requests, &all);
        let r = requests.only();
        rig.send(answer(&r, &all[2], 1));
        rig.run_ms(500);
        let s = state(&mut rig);
        assert_eq!(ids(&s), ["id:t0", "id:t2"], "{answered_before}");
        assert_eq!((s.playing, s.queue_index), (false, 0), "{answered_before}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The queue ran out a moment ago, and the first to hear of it is a command, not a tick.
#[test]
fn a_queue_that_ran_out_as_a_file_was_written_anew_resumes_too() {
    let dir = temp_dir("smart-resume-reread");
    let all = tracks(&dir, 4, 0.5);
    for fit in [false, true] {
        let (mut rig, requests) = smart_rig(None);
        rig.send(Command::SetSmartQueueLength(1));
        rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
        rig.send(Command::PlayTracks {
            tracks: all.clone(),
            index: 0,
        });
        let r = requests.only();
        let mut second = vec![0f32; RATE as usize * 2];
        rig.device.callback.lock().unwrap().as_mut().unwrap()(&mut second);
        rig.send(if fit {
            Command::TransitionFit {
                outgoing: id("t0"),
                incoming: id("t1"),
                fit: None,
            }
        } else {
            Command::Reread(Vec::new())
        });
        rig.send(answer(&r, &all[2], 1));
        let s = state(&mut rig);
        assert_eq!(s.track.as_ref().unwrap().id, id("t2"), "fit {fit}");
        assert!(s.playing, "fit {fit}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file opened from outside the library is a queue of its own in SMART: SMART does not plan on
/// from it.
#[test]
fn smart_does_not_plan_from_a_file_opened_from_outside() {
    let dir = temp_dir("smart-outside");
    let outside = dir.join("outside.flac");
    write_flac(&outside, RATE, &level(L1, 1.0, RATE));
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::OpenFiles(vec![outside]));
    assert!(state(&mut rig).track.unwrap().id.0.starts_with("ext:"));
    assert!(requests.take().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Nor does it learn from one: a library track queued after an opened file is planned from, and
/// the file is not among what was heard before it (PlaybackController.android.kt:1481).
#[test]
fn an_opened_file_is_not_among_smarts_recent_tracks() {
    let dir = temp_dir("smart-outside-recent");
    let outside = dir.join("outside.flac");
    write_flac(&outside, RATE, &level(L1, 1.0, RATE));
    let all = tracks(&dir, 2, 1.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::OpenFiles(vec![outside]));
    rig.send(Command::AddToQueue(vec![all[0].clone()]));
    rig.send(Command::AddToQueue(vec![all[1].clone()]));
    rig.run_ms(300);
    let r = requests
        .take()
        .pop()
        .expect("the last library track is planned from");
    // A request made between the two adds is answered first.
    let r = if r.seed.id == id("t1") {
        r
    } else {
        rig.send(Command::SmartAnswer(SmartAnswer::nothing(r.token)));
        requests.only()
    };
    assert_eq!(r.seed.id, id("t1"));
    assert_eq!(r.recent_ids, [id("t0")]);
    assert_eq!(r.queued.len(), 3, "it is still in the queue");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A continuation is labelled; listens record SMART's mode and the plan position of a
/// recommendation (the phone's v4 history origin); the mode and the labels survive a restart,
/// and a saved SMART mode turns to plain order when SMART is not available after it.
#[test]
fn labels_history_origins_and_the_saved_mode_follow_smart() {
    let dir = temp_dir("smart-history");
    let data = dir.join("data");
    let all = tracks(&dir, 4, 1.0);
    {
        let (mut rig, requests) = smart_rig(Some(data.clone()));
        rig.send(Command::SetSmartQueueLength(2));
        rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
        rig.send(Command::PlayTracks {
            tracks: all.clone(),
            index: 0,
        });
        let r = requests.only();
        rig.send(answer(&r, &all[1], 3));
        let r = requests.only();
        rig.send(Command::SmartAnswer(SmartAnswer {
            token: r.token,
            track: Some(all[2].clone()),
            plan_position: None,
            personal_changed: None,
            continuation: true,
        }));
        let s = state(&mut rig);
        assert_eq!(s.smart_continuations.to_vec(), vec![id("t2")]);
        // t0 and t1 play through; t2 is left playing.
        rig.run_ms(2_300);
        rig.send(Command::Pause);
        rig.run_ms(1_200);
        let events = rig.core.history().unwrap().history().all_events().unwrap();
        let lines: Vec<(String, Option<String>, Option<i32>)> = events
            .iter()
            .map(|e| {
                (
                    e.track_id.as_str().to_string(),
                    e.shuffle_mode.as_deref().map(str::to_string),
                    e.origin.as_ref().and_then(|o| o.smart_plan_position),
                )
            })
            .collect();
        assert_eq!(
            lines[..2].to_vec(),
            vec![
                ("id:t0".to_string(), Some("SMART".to_string()), None),
                ("id:t1".to_string(), Some("SMART".to_string()), Some(3)),
            ],
            "{events:#?}"
        );
        rig.send(Command::Shutdown);
    }
    let mut rig = Rig::new(config(Some(data.clone())));
    let s = state(&mut rig);
    assert_eq!(
        s.shuffle_mode,
        ShuffleMode::Smart,
        "waits for word of SMART"
    );
    assert_eq!(s.smart_continuations.to_vec(), vec![id("t2")]);
    rig.send(Command::SetSmartAvailable(false));
    assert_eq!(state(&mut rig).shuffle_mode, ShuffleMode::Off);
    let _ = std::fs::remove_dir_all(&dir);
}

/// "SMART from here" on a Map region (`PlayPlanned` with `smart_mode`): the player is in SMART
/// mode once it plays, as after the track menu's "SMART from here", and the plan stays the
/// queue, each row with its place in it; SMART tops up after the plan's last row. A start that
/// stands down for music the listener picked meanwhile leaves the mode as it was.
#[test]
fn smart_from_a_map_region_plays_in_smart_mode_and_keeps_its_plan() {
    let dir = temp_dir("smart-map-start");
    let all = tracks(&dir, 6, 2.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetSmartQueueLength(3));
    assert_eq!(state(&mut rig).shuffle_mode, ShuffleMode::Off);
    let planned = |seen: u64| Command::PlayPlanned {
        tracks: all[..3].to_vec(),
        index: 0,
        positions: [(id("t1"), 1), (id("t2"), 2)].into_iter().collect(),
        resume_at_ms: None,
        unless_started_since: Some(seen),
        smart_mode: true,
    };

    // Stood down: the listener started other music while SMART planned.
    let seen = state(&mut rig).user_starts;
    rig.send(Command::PlayTracks {
        tracks: all[5..].to_vec(),
        index: 0,
    });
    rig.send(planned(seen));
    let s = state(&mut rig);
    assert_eq!(s.shuffle_mode, ShuffleMode::Off, "the mode is the start's");
    assert_eq!(ids(&s), vec!["id:t5"]);

    let seen = s.user_starts;
    rig.send(planned(seen));
    let s = state(&mut rig);
    assert_eq!(s.shuffle_mode, ShuffleMode::Smart);
    assert_eq!(
        ids(&s),
        vec!["id:t0", "id:t1", "id:t2"],
        "the plan is the queue"
    );
    assert_eq!(s.queue_index, 0);
    let next = requests.only();
    assert_eq!(
        next.seed.id,
        id("t2"),
        "SMART goes on after the plan's last row"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// SMART may wait for a song's analysis: a start after it is asked for at once, and the answer to
/// the one before changes nothing.
#[test]
fn a_new_start_does_not_wait_for_the_answer_to_the_one_before() {
    let dir = temp_dir("smart-newer");
    let all = tracks(&dir, 5, 2.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    let play = |rig: &mut Rig, index| {
        rig.send(Command::PlayTracks {
            tracks: all.clone(),
            index,
        });
    };
    play(&mut rig, 0);
    let first = requests.only();
    assert!(state(&mut rig).playing, "the song does not wait");
    play(&mut rig, 1);
    let second = requests.only();
    assert_eq!(second.seed.id, id("t1"));
    rig.send(answer(&first, &all[4], 1));
    assert_eq!(ids(&state(&mut rig)), vec!["id:t1"]);
    rig.send(answer(&second, &all[3], 1));
    assert_eq!(ids(&state(&mut rig)), vec!["id:t1", "id:t3"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sound of the song SMART planned from became known: the rows ahead are planned again while
/// that song plays, those queued by hand stay, and nothing changes once another song plays.
#[test]
fn rows_planned_without_the_seeds_sound_are_planned_again_only_while_it_plays() {
    let dir = temp_dir("smart-replan-from");
    let all = tracks(&dir, 8, 2.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetSmartQueueLength(2));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 0,
    });
    for pick in [1, 2] {
        let r = requests.only();
        rig.send(answer(&r, &all[pick], pick as i32));
    }
    rig.send(Command::AddToQueue(vec![all[5].clone()]));
    rig.send(Command::ReplanSmartFrom(id("t1")));
    assert_eq!(
        ids(&state(&mut rig)),
        vec!["id:t0", "id:t1", "id:t2", "id:t5"],
        "not the song that plays"
    );
    rig.send(Command::ReplanSmartFrom(id("t0")));
    assert_eq!(ids(&state(&mut rig)), vec!["id:t0", "id:t5"]);
    let r = requests.only();
    rig.send(answer(&r, &all[6], 1));
    let _ = requests.take();
    rig.send(Command::Next);
    let _ = requests.take();
    let before = ids(&state(&mut rig));
    rig.send(Command::ReplanSmartFrom(id("t0")));
    assert_eq!(ids(&state(&mut rig)), before, "it was played already");

    // The last song of a curated start is what SMART goes on from.
    rig.send(Command::SetSmartQueueLength(3));
    let _ = requests.take();
    rig.send(Command::PlayInOrder {
        tracks: all[..3].to_vec(),
        index: 0,
    });
    let r = requests.only();
    rig.send(answer(&r, &all[6], 1));
    let _ = requests.take();
    rig.send(Command::ReplanSmartFrom(id("t2")));
    assert_eq!(ids(&state(&mut rig)), vec!["id:t0", "id:t1", "id:t2"]);
    assert_eq!(requests.only().seed.id, id("t2"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The library's track of `t`, its title edited.
fn retitled(t: &TrackDescriptor, title: &str) -> lj_core::Track {
    let path = std::path::PathBuf::from(t.audio_uri.clone().unwrap());
    let tags = lj_core::TagInfo {
        title: Some(title.into()),
        duration_ms: 2_000,
        ..Default::default()
    };
    lj_core::Track {
        id: t.id.clone(),
        ..lj_core::Track::from_tags(path, tags, 0, 0)
    }
}

/// Tags edited while SMART chooses: what it chooses joins the queue all the same, both songs under
/// their new titles.
#[test]
fn edited_tags_do_not_lose_the_track_smart_is_choosing() {
    let dir = temp_dir("smart-edited");
    let all = tracks(&dir, 3, 2.0);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 0,
    });
    let first = requests.only();
    rig.send(Command::SetLibrary(Arc::from(vec![
        retitled(&all[0], "new t0"),
        retitled(&all[1], "new t1"),
    ])));
    assert!(requests.take().is_empty(), "it is choosing already");
    rig.send(answer(&first, &all[1], 1));
    let s = state(&mut rig);
    let titles: Vec<_> = s.queue.iter().filter_map(|t| t.title.as_deref()).collect();
    assert_eq!(titles, ["new t0", "new t1"]);
    let second = requests.only();
    assert_eq!(second.seed.title.as_deref(), Some("new t1"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// After a restart nobody remembers which rows were queued by hand or belong to a For You row: a
/// changed SMART setting still takes only SMART's own.
#[test]
fn a_policy_change_after_a_restart_drops_only_smart_rows() {
    let dir = temp_dir("smart-curated-restart");
    let data = dir.join("data");
    let all = tracks(&dir, 8, 2.0);
    {
        let (mut rig, requests) = smart_rig(Some(data.clone()));
        rig.send(Command::SetSmartQueueLength(4));
        rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
        rig.send(Command::PlayInOrder {
            tracks: all[..3].to_vec(),
            index: 0,
        });
        let first = requests.only();
        rig.send(answer(&first, &all[5], 1));
        rig.send(Command::AddToQueue(vec![all[7].clone()]));
        rig.send(Command::Shutdown);
    }
    let (mut rig, _requests) = smart_rig(Some(data));
    let before = ["id:t0", "id:t1", "id:t2", "id:t5", "id:t7"];
    assert_eq!(ids(&state(&mut rig)), before);
    rig.send(Command::InvalidateSmartFuture);
    assert_eq!(ids(&state(&mut rig)), ["id:t0", "id:t1", "id:t2", "id:t7"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The song ended while SMART was choosing the next, and the listener presses shuffle: the music
/// goes on with the next row of the new order. Not once they have paused.
#[test]
fn a_mode_change_at_the_end_of_a_song_smart_had_no_next_for_yet_plays_on() {
    let dir = temp_dir("smart-ended-mode");
    let all = tracks(&dir, 4, 0.5);
    for mode in [ShuffleMode::Off, ShuffleMode::On] {
        for paused in [false, true] {
            let (mut rig, requests) = smart_rig(None);
            rig.send(Command::SetSmartQueueLength(1));
            rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
            rig.send(Command::PlayTracks {
                tracks: all.clone(),
                index: 0,
            });
            let _ = requests.only();
            rig.run_ms(1_500);
            assert!(!state(&mut rig).playing, "the queue ran out");
            if paused {
                rig.send(Command::Pause);
            }
            rig.send(Command::SetShuffleMode(mode));
            let s = state(&mut rig);
            assert_eq!(s.queue.len(), 4);
            assert_eq!(s.playing, !paused, "{mode:?}");
            assert_eq!(s.queue_index, i32::from(!paused), "{mode:?}");
            if !paused {
                let heard = rig.run_ms(200);
                assert!(heard.iter().any(|s| *s > 0.05), "{mode:?}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The song that ended was the last of its album: with SMART off nothing follows it, and the mode
/// after that one brings the next.
#[test]
fn a_song_that_ended_goes_on_after_a_second_mode_change() {
    let dir = temp_dir("smart-ended-two-modes");
    let all = tracks(&dir, 5, 0.5);
    for second in [ShuffleMode::On, ShuffleMode::Smart] {
        let (mut rig, requests) = smart_rig(None);
        rig.send(Command::SetSmartQueueLength(1));
        rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
        rig.send(Command::PlayTracks {
            tracks: all[..4].to_vec(),
            index: 3,
        });
        let _ = requests.only();
        rig.run_ms(1_500);
        rig.send(Command::SetShuffleMode(ShuffleMode::Off));
        assert!(!state(&mut rig).playing, "nothing follows it");
        rig.send(Command::SetShuffleMode(second));
        if second == ShuffleMode::Smart {
            let r = requests.only();
            rig.send(answer(&r, &all[4], 1));
        }
        assert!(state(&mut rig).playing, "{second:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A song queued while SMART still looks for the next one of a queue that ran out is that next
/// one, whatever SMART finds; so it is for a Next pressed at the queue's end.
#[test]
fn a_song_queued_at_the_end_plays_before_what_smart_adds() {
    let dir = temp_dir("smart-ended-queued");
    let all = tracks(&dir, 4, 0.5);
    for ended in [true, false] {
        for smart_adds in [true, false] {
            let (mut rig, requests) = smart_rig(None);
            rig.send(Command::SetSmartQueueLength(2));
            rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
            rig.send(Command::PlayTracks {
                tracks: all.clone(),
                index: 0,
            });
            let _ = requests.only();
            if ended {
                rig.run_ms(1_500);
            } else {
                rig.run_ms(100);
                rig.send(Command::Next);
            }
            rig.send(Command::AddToQueue(vec![all[3].clone()]));
            let r = requests.only();
            rig.send(if smart_adds {
                answer(&r, &all[2], 1)
            } else {
                Command::SmartAnswer(SmartAnswer::nothing(r.token))
            });
            let s = state(&mut rig);
            assert_eq!(
                (s.playing, s.queue_index),
                (true, 1),
                "ended: {ended}, SMART adds: {smart_adds}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// As above with an earlier row dragged below the song that ended.
#[test]
fn a_row_moved_after_the_song_that_ended_plays() {
    let dir = temp_dir("smart-ended-moved");
    let all = tracks(&dir, 4, 0.5);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetSmartQueueLength(1));
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 0,
    });
    let r = requests.only();
    rig.send(answer(&r, &all[1], 1));
    rig.send(Command::Next);
    rig.run_ms(1_500);
    assert!(!state(&mut rig).playing, "the queue ran out");
    rig.send(Command::MoveQueueItem {
        from: QueueRow::now(0),
        to: 1,
    });
    let s = state(&mut rig);
    assert_eq!(ids(&s), ["id:t1", "id:t0"]);
    assert_eq!((s.playing, s.queue_index), (true, 1));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The sleep timer stopped the music at the end of the song: what SMART adds then does not start.
#[test]
fn a_track_smart_adds_after_the_sleep_timer_ended_the_music_stays_silent() {
    let dir = temp_dir("smart-asleep");
    let all = tracks(&dir, 3, 0.5);
    let (mut rig, requests) = smart_rig(None);
    rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
    rig.send(Command::PlayTracks {
        tracks: all.clone(),
        index: 0,
    });
    let r = requests.only();
    rig.send(Command::SleepTimer(lj_player::SleepRequest::EndOfTrack));
    rig.run_ms(1_500);
    rig.send(answer(&r, &all[1], 1));
    let s = state(&mut rig);
    assert_eq!(s.queue.len(), 2);
    assert_eq!((s.playing, s.queue_index), (false, 0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Started from more songs than are saved, a SMART queue still goes back to all of them after a
/// restart, once the library is there; whether SMART is switched off by hand then or was not to
/// be had at all.
#[test]
fn a_smart_queue_of_a_big_library_finds_its_way_back_after_a_restart() {
    let dir = temp_dir("smart-big-source");
    let real = tracks(&dir, 2, 2.0);
    let songs: Vec<lj_core::Track> = (0..10_001)
        .map(|i| {
            let tags = lj_core::TagInfo {
                title: Some(format!("t{i}")),
                ..lj_core::TagInfo::default()
            };
            let mut song = lj_core::Track::from_tags(dir.join(format!("t{i}.flac")), tags, 0, 0);
            song.id = id(&format!("t{i}"));
            song
        })
        .collect();
    let mut all: Vec<TrackDescriptor> = songs.iter().map(TrackDescriptor::from).collect();
    all[..2].clone_from_slice(&real);
    for smart in [true, false] {
        let data = dir.join(format!("data-{smart}"));
        let (mut rig, requests) = smart_rig(Some(data.clone()));
        rig.send(Command::SetSmartQueueLength(1));
        rig.send(Command::SetShuffleMode(ShuffleMode::Smart));
        rig.send(Command::NextStartFrom {
            source: Some(QueueSource::of(QueueSourceKind::Tracks)),
            surface: None,
        });
        rig.send(Command::PlayTracks {
            tracks: all.clone(),
            index: 0,
        });
        rig.send(answer(&requests.only(), &all[1], 1));
        assert_eq!(state(&mut rig).queue.len(), 2);
        rig.send(Command::Shutdown);
        drop(rig);

        // Once more without a library in between: what was left out is not forgotten.
        let mut rig = Rig::new(config(Some(data.clone())));
        rig.send(Command::SetSmartAvailable(true));
        rig.send(Command::SetVolume(0.5));
        assert_eq!(state(&mut rig).queue.len(), 2);
        rig.send(Command::Shutdown);
        drop(rig);

        let mut rig = Rig::new(config(Some(data)));
        rig.send(Command::SetSmartAvailable(smart));
        rig.send(Command::SetLibrary(songs.clone().into()));
        rig.send(Command::SetShuffleMode(ShuffleMode::Off));
        let s = state(&mut rig);
        assert_eq!(s.queue.len(), 10_001, "SMART to be had: {smart}");
        assert_eq!(s.queue[s.queue_index as usize].id, id("t0"));
        rig.send(Command::Shutdown);
    }
}
