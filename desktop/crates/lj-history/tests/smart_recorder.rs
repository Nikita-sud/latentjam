// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `SmartLogRecorder`: what a plan, the player's states and finished listens write to SMART's
//! impression log, the history switch, clearing and the export. Synthetic data in a temp folder.

use std::collections::HashSet;
use std::path::PathBuf;

use lj_history::smart_log::{parse, SmartLogLine, SmartOutcomeKind};
use lj_history::smart_recorder::{
    favourite_changes, SmartLogRecorder, SmartPlanRow, StartSeen, EXPORT_HEADER,
};
use lj_history::types::{ListenEvent, TrackId};

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("lj-history-recorder-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn row(id: &str) -> SmartPlanRow {
    SmartPlanRow {
        track_id: TrackId::new(id),
        track_key: format!("key-{id}"),
        score: f64::NAN,
        probability: 1.0,
        tie: false,
        source: "chain".into(),
    }
}

fn lines(dir: &std::path::Path) -> Vec<SmartLogLine> {
    let text = std::fs::read_to_string(dir.join("smart_impressions.log")).unwrap_or_default();
    text.lines().map(|l| parse(l).expect(l)).collect()
}

fn ids(list: &[&str]) -> HashSet<TrackId> {
    list.iter().map(TrackId::new).collect()
}

#[test]
fn a_plan_is_logged_and_its_played_row_gets_an_outcome() {
    let dir = Scratch::new("played");
    let log = SmartLogRecorder::in_directory(&dir.0);
    log.planned("abc.c.1", 0, 2, "chain", &[row("a"), row("b")], 1_000);
    let written = lines(&dir.0);
    assert_eq!(written.len(), 2);
    let SmartLogLine::Impression(first) = &written[0] else {
        panic!("{written:?}")
    };
    assert_eq!(
        (first.queue.as_str(), first.plan, first.hop, first.rank),
        ("abc.c.1", 0, 1, 3)
    );
    assert_eq!(
        (first.track.as_str(), first.model.as_str()),
        ("key-a", "chain")
    );
    log.served(&TrackId::new("a"));
    let queue = ids(&["a", "b"]);
    let start = StartSeen {
        sequence: 1,
        user_pick: false,
    };
    log.on_now_playing(Some(&TrackId::new("a")), Some(start), 2_000, || &queue);
    let heard = ListenEvent::new("a", 2_000, 170_000, Some(180_000), true, false);
    log.on_listen(&heard, false, 200_000);
    let written = lines(&dir.0);
    let SmartLogLine::Outcome(o) = written.last().unwrap() else {
        panic!("{written:?}")
    };
    assert_eq!(
        (o.track.as_str(), o.kind),
        ("key-a", SmartOutcomeKind::Played)
    );
    assert_eq!(o.elapsed_ms, Some(170_000));
}

#[test]
fn a_row_taken_out_of_the_queue_is_removed_and_a_pick_replaces_the_rest() {
    let dir = Scratch::new("removed");
    let log = SmartLogRecorder::in_directory(&dir.0);
    log.planned("q", 0, 0, "chain", &[row("a"), row("b"), row("c")], 1);
    log.served(&TrackId::new("a"));
    log.served(&TrackId::new("b"));
    let full = ids(&["a", "b", "c"]);
    log.on_now_playing(Some(&TrackId::new("a")), None, 2, || &full);
    let without_b = ids(&["a", "c"]);
    log.on_now_playing(Some(&TrackId::new("a")), None, 3, || &without_b);
    // The listener starts other music: what waits is replaced.
    let pick = StartSeen {
        sequence: 9,
        user_pick: true,
    };
    let other = ids(&["x"]);
    log.on_now_playing(Some(&TrackId::new("x")), Some(pick), 4, || &other);
    let kinds: Vec<(String, SmartOutcomeKind)> = lines(&dir.0)
        .into_iter()
        .filter_map(|l| match l {
            SmartLogLine::Outcome(o) => Some((o.track, o.kind)),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("key-b".to_string(), SmartOutcomeKind::Removed),
            ("key-c".to_string(), SmartOutcomeKind::Replaced),
        ]
    );
}

#[test]
fn with_the_history_off_nothing_is_logged_and_clearing_empties_the_log() {
    let dir = Scratch::new("off");
    let log = SmartLogRecorder::in_directory(&dir.0);
    log.set_enabled(false);
    log.planned("q", 0, 0, "chain", &[row("a")], 1);
    log.favourites_changed(&["key-a".into()], &[], 2);
    assert!(lines(&dir.0).is_empty());
    log.set_enabled(true);
    log.planned("q", 0, 0, "chain", &[row("a")], 3);
    log.favourites_changed(&["key-a".into()], &["key-b".into()], 4);
    assert_eq!(lines(&dir.0).len(), 3);
    let text = log.export_text().unwrap();
    assert!(text.starts_with(EXPORT_HEADER));
    assert_eq!(text.lines().count(), 4);
    log.forget_all().unwrap();
    assert!(lines(&dir.0).is_empty());
    assert_eq!(log.export_text().unwrap(), EXPORT_HEADER);
}

#[test]
fn favourite_changes_keep_the_lists_order() {
    let before: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
    let after: Vec<String> = ["c", "d", "a", "d"].map(String::from).to_vec();
    assert_eq!(
        favourite_changes(&before, &after),
        (vec!["d".to_string()], vec!["b".to_string()])
    );
}
