// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `EngineNextTrackChooserTest.kt`: plan caching, plan positions and queue edits, over a scripted
//! planner in place of the engine.

use std::sync::Arc;

use lj_smart::engine::chooser::{ChooserInputs, EngineNextTrackChooser, QueuePlanner, SmartChoice};
use lj_smart::engine::{QueueLabel, QueuePlan};
use lj_smart::personal::model::PersonalModel;
use lj_smart::personal::term::PersonalInputs;
use lj_smart::{SmartHistoryEvent, TrackDescriptor};

/// The engine's answers, in order, and what it was asked.
struct Planner {
    plans: Vec<Vec<String>>,
    calls: usize,
    methods: Vec<&'static str>,
    seeds: Vec<String>,
    preceding: Vec<Vec<String>>,
}

impl Planner {
    fn new(plans: Vec<Vec<&str>>) -> Planner {
        Planner {
            plans: plans
                .into_iter()
                .map(|p| p.into_iter().map(str::to_string).collect())
                .collect(),
            calls: 0,
            methods: Vec::new(),
            seeds: Vec::new(),
            preceding: Vec::new(),
        }
    }

    fn answer(&mut self) -> Vec<String> {
        let plan = self.plans.get(self.calls).cloned().unwrap_or_default();
        self.calls += 1;
        plan
    }

    /// `smartQueue`, as the UI calls the engine directly.
    fn smart_queue(&mut self, seed: &TrackDescriptor) -> Vec<String> {
        self.methods.push("smartQueue");
        self.seeds.push(seed.id.clone());
        self.answer()
    }
}

impl QueuePlanner for Planner {
    fn continue_smart_queue(
        &mut self,
        seed: &TrackDescriptor,
        _library: &[&TrackDescriptor],
        _length: i32,
        _history: &[SmartHistoryEvent],
        _companion_groups: &[Vec<String>],
        preceding_track_ids: &[String],
        _personal: Option<PersonalInputs>,
    ) -> QueuePlan {
        self.methods.push("continueSmartQueue");
        self.seeds.push(seed.id.clone());
        self.preceding.push(preceding_track_ids.to_vec());
        QueuePlan {
            ids: self.answer(),
            label: QueueLabel::AudioGeometry,
            engine_b: false,
            personal_changed: None,
            seed_embed_attempts: 0,
            audio_plan_empty: false,
        }
    }
}

/// The chooser's defaults: no groups, habits off, an empty history.
struct Defaults;

impl ChooserInputs for Defaults {
    fn companion_groups(&self) -> Vec<Vec<String>> {
        Vec::new()
    }
    fn learn_from_habits(&self) -> bool {
        false
    }
    fn library(&self) -> Arc<[TrackDescriptor]> {
        Arc::from(Vec::new())
    }
    fn personal_model(&mut self, _library: &[TrackDescriptor]) -> Option<Arc<PersonalModel>> {
        None
    }
    fn favourites(&self) -> Vec<String> {
        Vec::new()
    }
    fn use_favourites(&self) -> bool {
        true
    }
    fn personal_playlists(&self) -> Vec<Vec<String>> {
        Vec::new()
    }
    fn smart_history(&mut self, _current: &TrackDescriptor) -> Vec<SmartHistoryEvent> {
        Vec::new()
    }
}

fn track(id: &str) -> TrackDescriptor {
    TrackDescriptor {
        id: id.into(),
        title: Some(id.into()),
        artist: Some(id.into()),
        ..TrackDescriptor::default()
    }
}

fn ids(tracks: &[&TrackDescriptor]) -> Vec<String> {
    tracks.iter().map(|t| t.id.clone()).collect()
}

fn choose(
    chooser: &mut EngineNextTrackChooser,
    planner: &mut Planner,
    current: &TrackDescriptor,
    recent: &[&TrackDescriptor],
    candidates: &[&TrackDescriptor],
) -> Option<SmartChoice> {
    let candidates: Vec<TrackDescriptor> = candidates.iter().map(|t| (*t).clone()).collect();
    chooser.choose(planner, &mut Defaults, current, &ids(recent), &candidates)
}

fn choice(track: &TrackDescriptor, plan_position: usize) -> Option<SmartChoice> {
    Some(SmartChoice {
        track: track.clone(),
        plan_position,
    })
}

/// A served track the queue did not take is served again; one that moved elsewhere is planned
/// anew.
#[test]
fn a_declined_track_is_the_next_one_again() {
    let all: Vec<TrackDescriptor> = (0..8).map(|i| track(&format!("p{i}"))).collect();
    let plan: Vec<&str> = all.iter().map(|t| t.id.as_str()).collect();
    let (before, seed, other) = (track("before"), track("seed"), track("other"));
    let mut planner = Planner::new(vec![plan, vec!["p6"]]);
    let mut chooser = EngineNextTrackChooser::new();
    let mut queue = vec![&before, &seed];
    let mut serve = |chooser: &mut EngineNextTrackChooser, queue: &[&TrackDescriptor]| {
        let (current, recent) = queue.split_last().expect("a queue");
        let left: Vec<&TrackDescriptor> = all
            .iter()
            .filter(|t| queue.iter().all(|q| q.id != t.id))
            .collect();
        let choice = choose(chooser, &mut planner, current, recent, &left);
        (choice, planner.calls)
    };
    // The plan's first track, declined.
    assert_eq!(serve(&mut chooser, &queue), (choice(&all[0], 1), 1));
    chooser.declined("p0");
    for (i, next) in all.iter().enumerate().take(4) {
        assert_eq!(serve(&mut chooser, &queue), (choice(next, i + 1), 1));
        queue.push(next);
    }
    assert_eq!(serve(&mut chooser, &queue), (choice(&all[4], 5), 1));
    // Not the one served last: nothing changes.
    chooser.declined("p3");
    chooser.declined("p4");
    // Once is enough.
    chooser.declined("p4");
    assert_eq!(serve(&mut chooser, &queue), (choice(&all[4], 5), 1));
    queue.push(&all[4]);
    assert_eq!(serve(&mut chooser, &queue), (choice(&all[5], 6), 1));
    // Declined because the listener queued another track: the plan is of another place.
    chooser.declined("p5");
    queue.push(&other);
    assert_eq!(serve(&mut chooser, &queue), (choice(&all[6], 1), 2));
}

#[test]
fn an_excluded_cached_plan_is_rebuilt_in_the_same_call() {
    let (seed, a, b, other) = (track("seed"), track("a"), track("b"), track("other"));
    let mut planner = Planner::new(vec![vec!["a", "b"], vec!["other"]]);
    let mut chooser = EngineNextTrackChooser::new();
    let got = choose(&mut chooser, &mut planner, &seed, &[], &[&a, &b, &other]);
    assert_eq!(got.map(|c| c.track), Some(a.clone()));
    let got = choose(&mut chooser, &mut planner, &a, &[&seed], &[&other]);
    assert_eq!(got.map(|c| c.track), Some(other));
    assert_eq!(planner.calls, 2);
}

#[test]
fn usable_cached_entries_keep_the_original_plan() {
    let (seed, a, removed, b) = (track("seed"), track("a"), track("removed"), track("b"));
    let mut planner = Planner::new(vec![vec!["a", "removed", "b"]]);
    let mut chooser = EngineNextTrackChooser::new();
    let got = choose(&mut chooser, &mut planner, &seed, &[], &[&a, &removed, &b]);
    assert_eq!(got.map(|c| c.track), Some(a.clone()));
    let got = choose(&mut chooser, &mut planner, &a, &[&seed], &[&b]);
    assert_eq!(got.map(|c| c.track), Some(b));
    assert_eq!(planner.calls, 1);
}

#[test]
fn an_unusable_new_plan_is_asked_for_once_and_an_empty_pool_never_calls_the_engine() {
    for plan in [vec![], vec!["unavailable"]] {
        let mut planner = Planner::new(vec![plan]);
        let mut chooser = EngineNextTrackChooser::new();
        assert_eq!(
            choose(&mut chooser, &mut planner, &track("seed"), &[], &[]),
            None
        );
        assert_eq!(planner.calls, 0);
        let available = track("available");
        assert_eq!(
            choose(
                &mut chooser,
                &mut planner,
                &track("seed"),
                &[],
                &[&available]
            ),
            None
        );
        assert_eq!(planner.calls, 1);
    }
}

#[test]
fn each_pick_carries_its_slot_in_the_plan_it_came_from() {
    let (seed, a, removed, b, c) = (
        track("seed"),
        track("a"),
        track("removed"),
        track("b"),
        track("c"),
    );
    let mut planner = Planner::new(vec![vec!["a", "removed", "b"], vec!["c"]]);
    let mut chooser = EngineNextTrackChooser::new();
    assert_eq!(
        choose(
            &mut chooser,
            &mut planner,
            &seed,
            &[],
            &[&a, &removed, &b, &c]
        ),
        choice(&a, 1)
    );
    assert_eq!(
        choose(&mut chooser, &mut planner, &a, &[&seed], &[&b, &c]),
        choice(&b, 3)
    );
    assert_eq!(
        choose(&mut chooser, &mut planner, &b, &[&seed, &a], &[&c]),
        choice(&c, 1)
    );
}

#[test]
fn restarting_from_the_expected_track_drops_its_unserved_cached_plan() {
    let (seed, expected, stale, fresh) = (
        track("seed"),
        track("expected"),
        track("stale"),
        track("fresh"),
    );
    let different = track("different-queue");
    for preceding in [vec![], vec![&different]] {
        let mut planner = Planner::new(vec![vec!["expected", "stale"], vec!["fresh"]]);
        let mut chooser = EngineNextTrackChooser::new();
        let got = choose(
            &mut chooser,
            &mut planner,
            &seed,
            &[],
            &[&expected, &stale, &fresh],
        );
        assert_eq!(got.map(|c| c.track), Some(expected.clone()));
        let got = choose(
            &mut chooser,
            &mut planner,
            &expected,
            &preceding,
            &[&stale, &fresh],
        );
        assert_eq!(got.map(|c| c.track), Some(fresh.clone()));
        assert_eq!(planner.calls, 2);
        assert_eq!(planner.preceding.last(), Some(&ids(&preceding)));
    }
}

#[test]
fn automatic_top_ups_continue_the_preceding_engine_plan() {
    let (seed, a, b) = (track("seed"), track("a"), track("b"));
    let mut planner = Planner::new(vec![vec!["a"], vec!["b"]]);
    let mut chooser = EngineNextTrackChooser::new();
    let got = choose(&mut chooser, &mut planner, &seed, &[], &[&a, &b]);
    assert_eq!(got.map(|c| c.track), Some(a.clone()));
    let got = choose(&mut chooser, &mut planner, &a, &[&seed], &[&b]);
    assert_eq!(got.map(|c| c.track), Some(b));
    assert_eq!(
        planner.methods,
        ["continueSmartQueue", "continueSmartQueue"]
    );
    assert_eq!(planner.preceding, vec![vec![], vec!["seed".to_string()]]);
}

#[test]
fn an_unexpected_seed_drops_the_cached_plan_and_passes_its_queue_on() {
    let (seed, a, elsewhere, unserved, b) = (
        track("seed"),
        track("a"),
        track("elsewhere"),
        track("unserved"),
        track("b"),
    );
    let mut planner = Planner::new(vec![vec!["a", "unserved"], vec!["b"]]);
    let mut chooser = EngineNextTrackChooser::new();
    let got = choose(&mut chooser, &mut planner, &seed, &[], &[&a, &unserved, &b]);
    assert_eq!(got.map(|c| c.track), Some(a));
    let got = choose(
        &mut chooser,
        &mut planner,
        &elsewhere,
        &[],
        &[&unserved, &b],
    );
    assert_eq!(got.map(|c| c.track), Some(b));
    assert_eq!(
        planner.methods,
        ["continueSmartQueue", "continueSmartQueue"]
    );
    assert_eq!(planner.preceding, vec![Vec::<String>::new(), vec![]]);
}

#[test]
fn a_plan_the_ui_started_is_continued_after_the_choosers_queue_was_replaced() {
    let (old_seed, old_first, old_unserved) =
        (track("old-seed"), track("old-first"), track("old-unserved"));
    let (seed, first, tail, next) = (
        track("new-seed"),
        track("new-first"),
        track("new-tail"),
        track("next"),
    );
    let mut planner = Planner::new(vec![
        vec!["old-first", "old-unserved"],
        vec!["new-first", "new-tail"],
        vec!["next"],
    ]);
    let mut chooser = EngineNextTrackChooser::new();
    let got = choose(
        &mut chooser,
        &mut planner,
        &old_seed,
        &[],
        &[&old_first, &old_unserved],
    );
    assert_eq!(got.map(|c| c.track), Some(old_first));
    assert_eq!(planner.smart_queue(&seed), ids(&[&first, &tail]));
    let got = choose(
        &mut chooser,
        &mut planner,
        &tail,
        &[&seed, &first],
        &[&old_unserved, &next],
    );
    assert_eq!(got.map(|c| c.track), Some(next));
    assert_eq!(
        planner.methods,
        ["continueSmartQueue", "smartQueue", "continueSmartQueue"]
    );
    assert_eq!(planner.preceding.last(), Some(&ids(&[&seed, &first])));
}

/// A SMART queue topped up as both playback controllers do: seeded with the last row, the ten
/// rows before it as the recent window, everything queued kept out of the candidates.
struct SmartQueue {
    chooser: EngineNextTrackChooser,
    planner: Planner,
    library: Vec<TrackDescriptor>,
    rows: Vec<TrackDescriptor>,
}

impl SmartQueue {
    /// Started from a seed and topped up to `upcoming` tracks; the engine answers twelve planned
    /// tracks twice, then one replanned track.
    fn new(upcoming: usize) -> SmartQueue {
        let planned = planned();
        let mut plans: Vec<Vec<&str>> = vec![
            planned[..12].iter().map(|t| t.id.as_str()).collect(),
            planned[12..].iter().map(|t| t.id.as_str()).collect(),
        ];
        plans.push(vec!["replanned"]);
        let mut library = planned.clone();
        library.push(track("replanned"));
        let mut q = SmartQueue {
            chooser: EngineNextTrackChooser::new(),
            planner: Planner::new(plans),
            library,
            rows: vec![track("seed")],
        };
        for _ in 0..upcoming {
            q.top_up();
        }
        q
    }

    fn top_up(&mut self) -> Option<SmartChoice> {
        let queued: Vec<&str> = self.rows.iter().map(|t| t.id.as_str()).collect();
        let candidates: Vec<TrackDescriptor> = self
            .library
            .iter()
            .filter(|t| !queued.contains(&t.id.as_str()))
            .cloned()
            .collect();
        let before = self.rows.len() - 1;
        let recent: Vec<String> = self.rows[before.saturating_sub(10)..before]
            .iter()
            .map(|t| t.id.clone())
            .collect();
        let current = self.rows[before].clone();
        let got = self.chooser.choose(
            &mut self.planner,
            &mut Defaults,
            &current,
            &recent,
            &candidates,
        );
        if let Some(c) = &got {
            self.rows.push(c.track.clone());
        }
        got
    }

    fn remove(&mut self, t: &TrackDescriptor) {
        self.rows.retain(|r| r.id != t.id);
    }

    fn position(&self, t: &TrackDescriptor) -> usize {
        self.rows.iter().position(|r| r.id == t.id).unwrap_or(0)
    }
}

/// The engine's answers to the first two top-ups, twelve tracks each.
fn planned() -> Vec<TrackDescriptor> {
    (1..=24).map(|i| track(&format!("planned-{i}"))).collect()
}

#[test]
fn removing_an_upcoming_track_keeps_serving_the_plan() {
    let p = planned();
    let mut q = SmartQueue::new(20);
    q.remove(&p[13]);
    assert_eq!(q.top_up(), choice(&p[20], 9));
    assert_eq!(q.planner.calls, 2);
}

#[test]
fn moving_an_upcoming_track_keeps_serving_the_plan() {
    let p = planned();
    let mut q = SmartQueue::new(20);
    q.remove(&p[12]);
    let at = q.position(&p[18]);
    q.rows.insert(at, p[12].clone());
    assert_eq!(q.top_up(), choice(&p[20], 9));
    assert_eq!(q.planner.calls, 2);
}

#[test]
fn play_next_in_a_queue_of_ten_keeps_serving_the_plan() {
    let p = planned();
    let mut q = SmartQueue::new(10);
    q.rows.insert(1, track("picked"));
    assert_eq!(q.top_up(), choice(&p[10], 11));
    assert_eq!(q.planner.calls, 1);
}

#[test]
fn a_planned_track_queued_by_hand_is_skipped_and_the_plan_goes_on() {
    let p = planned();
    let mut q = SmartQueue::new(10);
    q.rows.insert(1, p[10].clone());
    assert_eq!(q.top_up(), choice(&p[11], 12));
    assert_eq!(q.planner.calls, 1);
}

#[test]
fn removing_the_row_served_last_keeps_serving_the_rest_of_the_plan() {
    let p = planned();
    let mut q = SmartQueue::new(5);
    q.remove(&p[4]);
    assert_eq!(q.top_up(), choice(&p[5], 6));
    assert_eq!(q.planner.calls, 1);
}

#[test]
fn moving_the_row_served_last_up_keeps_serving_the_rest_of_the_plan() {
    let p = planned();
    let mut q = SmartQueue::new(5);
    q.remove(&p[4]);
    q.rows.insert(1, p[4].clone());
    assert_eq!(q.top_up(), choice(&p[5], 6));
    assert_eq!(q.planner.calls, 1);
}

#[test]
fn removing_the_plans_last_track_asks_the_engine_to_go_on_from_the_row_before_it() {
    let p = planned();
    let mut q = SmartQueue::new(12);
    q.remove(&p[11]);
    assert_eq!(q.top_up(), choice(&p[12], 1));
    assert_eq!(q.planner.seeds.last(), Some(&p[10].id));
    let want: Vec<String> = p[..10].iter().map(|t| t.id.clone()).collect();
    assert_eq!(q.planner.preceding.last(), Some(&want));
}

#[test]
fn starting_smart_on_the_track_served_before_the_expected_one_plans_afresh() {
    let p = planned();
    let mut q = SmartQueue::new(5);
    q.rows.retain(|r| r.id == p[3].id);
    assert_eq!(q.top_up(), choice(&p[12], 1));
    assert_eq!(q.planner.calls, 2);
    assert_eq!(q.planner.preceding.last(), Some(&Vec::new()));
}

#[test]
fn starting_smart_on_the_expected_track_plans_afresh() {
    let p = planned();
    let mut q = SmartQueue::new(10);
    q.rows.retain(|r| r.id == p[9].id);
    assert_eq!(q.top_up(), choice(&p[12], 1));
    assert_eq!(q.planner.calls, 2);
    assert_eq!(q.planner.preceding.last(), Some(&Vec::new()));
}
