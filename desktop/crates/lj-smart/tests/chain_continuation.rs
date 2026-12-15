// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `SmartChainContinuationTest.kt`: the continuation mode (neighbourhoods spent before leaving,
//! pool refills, walks carried between plans, rings, the style gate, the learned correction, the
//! sound floor and tracing).

use std::collections::HashSet;
use std::rc::Rc;

use lj_smart::chain::rerank::{self, FEATURES};
use lj_smart::chain::smart_chain::{
    EngineTuning, PickTrace, CANDIDATE_WIDTH, POOL_SIZE, WALK_WINDOW,
};
use lj_smart::chain::snapshot_space::ChainSnapshot;
use lj_smart::chain::{ChainResult, ChainSpace, ChainTuning, ChainWalk, SmartChain};
use lj_smart::snapshot::reanchor::{is_close_continuation, NICHE_COS};
use lj_smart::snapshot::{BuildOptions, SmartTrack, AUDIO_DIM};
use lj_smart::text::metadata::TrackMeta;

const NEIGHBOURS: std::ops::RangeInclusive<usize> = 1..=8;
const SATELLITES: std::ops::RangeInclusive<usize> = 9..=16;

fn unit_dim(parts: &[(usize, f32)], dim: usize) -> Vec<f32> {
    let mut v = vec![0f32; dim];
    for &(axis, value) in parts {
        v[axis] += value;
    }
    let norm = v.iter().map(|&x| f64::from(x * x)).sum::<f64>().sqrt() as f32;
    for x in &mut v {
        *x /= norm;
    }
    v
}

fn unit(parts: &[(usize, f32)]) -> Vec<f32> {
    unit_dim(parts, AUDIO_DIM)
}

/// Rows `i` = `audio[i]` (and `descriptors[i]`), `TrackMeta("Title i", "Artist i")`.
fn snapshot(audio: &[Vec<f32>], descriptors: Option<&[Vec<f32>]>) -> ChainSnapshot {
    let ids: Vec<String> = (0..audio.len()).map(|i| i.to_string()).collect();
    let rows: Vec<SmartTrack<'_>> = (0..audio.len())
        .map(|i| SmartTrack {
            descriptor: descriptors.map(|d| d[i].as_slice()),
            ..SmartTrack::new(&ids[i], &audio[i])
        })
        .collect();
    let meta = (0..audio.len())
        .map(|i| {
            TrackMeta::basic(
                Some(&format!("Title {i}")),
                Some(&format!("Artist {i}")),
                None,
                None,
                None,
            )
        })
        .collect();
    ChainSnapshot::build::<()>(&rows, meta, BuildOptions::default()).expect("usable rows")
}

fn soft() -> EngineTuning {
    ChainTuning {
        continue_after_exhaustion: true,
        ..ChainTuning::default()
    }
}

fn build(s: &ChainSnapshot, length: i32) -> ChainResult {
    SmartChain::new(s, None, 0.0, &[], soft()).build("0", length, &[], None, None)
}

fn continuing(s: &ChainSnapshot) -> SmartChain<'_> {
    SmartChain::new(s, None, 0.0, &[], soft())
}

fn close_at(s: &ChainSnapshot, a: usize, b: usize, threshold: f32) -> bool {
    is_close_continuation(
        s.centered_cosine(a, b),
        s.descriptor_cosine(a, b),
        0.5,
        threshold,
    )
}

fn close(s: &ChainSnapshot, a: usize, b: usize) -> bool {
    close_at(s, a, b, NICHE_COS)
}

fn ids(s: &ChainSnapshot, rows: &[usize]) -> Vec<String> {
    rows.iter()
        .map(|&r| s.id(r).unwrap_or_default().to_string())
        .collect()
}

/// `library(near, far)`: rows `0..=near` on +axis 0, the rest on -axis 0, each with its own
/// small axis.
fn library(near: usize, far: usize) -> ChainSnapshot {
    let audio: Vec<Vec<f32>> = (0..=near + far)
        .map(|row| {
            let mut v = vec![0f32; AUDIO_DIM];
            v[0] = if row <= near { 1.0 } else { -1.0 };
            v[row + 1] = 0.04;
            v
        })
        .collect();
    snapshot(&audio, None)
}

/// A seed (row 0) with eight close neighbours, each with a satellite that sounds like that
/// neighbour but not like the seed, and ten fillers.
fn satellites() -> ChainSnapshot {
    let mut v = vec![unit(&[(0, 1.0)])];
    for i in NEIGHBOURS {
        v.push(unit(&[(0, 1.0), (10 + i, 0.8)]));
    }
    for i in NEIGHBOURS {
        v.push(unit(&[(10 + i, 1.0), (0, 0.3)]));
    }
    for j in 1..=10 {
        v.push(unit(&[(0, -1.0), (200 + j, 0.05)]));
    }
    snapshot(&v, None)
}

/// A pick (row 0), four close neighbours (1-4), an outer ring (5-8), an escape (9-12) and
/// fillers.
fn rings() -> ChainSnapshot {
    let mut v = vec![unit(&[(0, 1.0)])];
    for i in 1..=4 {
        v.push(unit(&[(0, 1.0), (10 + i, 0.8)]));
    }
    for j in 1..=4 {
        v.push(unit(&[(0, 0.3), (100 + j, 1.0)]));
    }
    for i in 1..=4 {
        v.push(unit(&[(10 + i, 1.0), (0, 0.2)]));
    }
    for k in 1..=6 {
        v.push(unit(&[(0, -1.0), (300 + k, 0.05)]));
    }
    snapshot(&v, None)
}

/// Row 1 sounds closest to the pick but is described as another style; row 2 sounds a little
/// further and shares the pick's style.
fn styles() -> ChainSnapshot {
    let mut audio = vec![
        unit(&[(0, 1.0)]),
        unit(&[(0, 1.0), (1, 0.2)]),
        unit(&[(0, 1.0), (2, 0.6)]),
    ];
    audio.extend((3..=8).map(|i| unit(&[(0, -1.0), (10 + i, 0.3)])));
    let mut desc = vec![
        unit_dim(&[(0, 1.0)], 8),
        unit_dim(&[(1, 1.0)], 8),
        unit_dim(&[(0, 1.0), (2, 0.2)], 8),
    ];
    desc.extend((3..=8).map(|i| unit_dim(&[(i % 6 + 2, 1.0), (0, -0.3)], 8)));
    let s = snapshot(&audio, Some(&desc));
    let other = s.descriptor_cosine(0, 1).expect("descriptor");
    let same = s.descriptor_cosine(0, 2).expect("descriptor");
    assert!(
        other < 0.1 && same > 0.3,
        "fixture styles: other {other}, same {same}"
    );
    assert!(
        s.centered_cosine(0, 1) > s.centered_cosine(0, 2),
        "row 1 must sound closer"
    );
    s
}

#[test]
fn every_eligible_close_track_is_spent_before_leaving_the_first_neighbourhood() {
    let s = library(9, 12);
    let near: HashSet<usize> = (1..s.size()).filter(|&r| close(&s, 0, r)).collect();
    assert_eq!(near.len(), 9);
    let q = build(&s, near.len() as i32 + 3);
    assert_eq!(
        q.rows[..near.len()].iter().copied().collect::<HashSet<_>>(),
        near
    );
    assert_eq!(q.rows.len(), near.len() + 3);
    assert_eq!(q.rows.iter().collect::<HashSet<_>>().len(), q.rows.len());
    assert!(q.rows.iter().all(|r| *r != 0 && q.pool.contains(r)));
}

#[test]
fn pool_refills_reach_suitable_tracks_beyond_the_first_hundred() {
    let s = library(125, 25);
    let q = build(&s, 120);
    assert_eq!(q.rows.len(), 120);
    assert_eq!(q.rows.iter().collect::<HashSet<_>>().len(), 120);
    assert!(q.rows.iter().all(|r| (1..=125).contains(r)));
    assert!(q.pool.len() > POOL_SIZE);
}

#[test]
fn marked_groups_keep_their_quota_behaviour() {
    let s = library(9, 12);
    let groups = vec![vec!["0".to_string(), "15".into(), "16".into()]];
    let current = SmartChain::new(&s, None, 0.0, &groups, ChainTuning::default()).build(
        "0",
        12,
        &[],
        None,
        None,
    );
    let experimental =
        SmartChain::new(&s, None, 0.0, &groups, soft()).build("0", 12, &[], None, None);
    assert_eq!(current, experimental);
}

#[test]
fn artist_semantics_without_acoustic_support_do_not_hold_the_queue() {
    assert!(!is_close_continuation(0.1, Some(1.0), 0.5, NICHE_COS));
    assert!(!is_close_continuation(0.39, None, 0.5, NICHE_COS));
    assert!(is_close_continuation(0.5, None, 0.5, NICHE_COS));
    assert!(is_close_continuation(0.3, Some(0.7), 0.5, NICHE_COS));
    assert!(!is_close_continuation(0.3, Some(0.7), 0.2, NICHE_COS));
    assert!(is_close_continuation(0.25, Some(0.6), 0.8, NICHE_COS));
    assert!(!is_close_continuation(0.1, Some(1.0), 0.9, NICHE_COS));
}

#[test]
fn a_resumed_plan_keeps_to_the_walk_neighbourhood_the_queue_tail_would_leave() {
    let s = satellites();
    for row in NEIGHBOURS {
        assert!(close(&s, 0, row), "row {row} must neighbour the seed");
    }
    for row in SATELLITES {
        assert!(!close(&s, 0, row), "row {row} must be far from the seed");
    }
    let first = continuing(&s).build("0", 3, &[], None, None);
    assert!(first.rows.iter().all(|r| NEIGHBOURS.contains(r)));
    let walk = first.walk.clone().expect("walk");
    assert_eq!(walk.intent, "0");
    assert_eq!(walk.picks, ids(&s, &first.rows));

    let mut queued: HashSet<usize> = first.rows.iter().copied().collect();
    queued.insert(0);
    let eligible: Vec<bool> = (0..s.size()).map(|r| !queued.contains(&r)).collect();
    let tail = s
        .id(*first.rows.last().expect("rows"))
        .expect("id")
        .to_string();
    let chain = SmartChain::new(&s, Some(eligible), 0.0, &[], soft());
    let fresh = chain.build(&tail, 3, &[], None, None);
    assert!(
        fresh.rows.iter().any(|r| SATELLITES.contains(r)),
        "the fixture must reproduce the departure"
    );
    let resumed = chain.build(&tail, 3, &[], Some(&walk), None);
    assert_eq!(resumed.rows.len(), 3);
    assert!(
        resumed
            .rows
            .iter()
            .all(|r| NEIGHBOURS.contains(r) && !queued.contains(r)),
        "left early: {:?}",
        resumed.rows
    );
    assert_eq!(resumed.walk.map(|w| w.intent).as_deref(), Some("0"));
}

#[test]
fn plans_chained_through_their_walks_spend_the_whole_neighbourhood_before_leaving_it() {
    let s = satellites();
    let mut queued: HashSet<usize> = HashSet::from([0]);
    let mut played: Vec<usize> = Vec::new();
    let mut seed = "0".to_string();
    let mut walk: Option<ChainWalk> = None;
    for _ in 0..4 {
        let eligible: Vec<bool> = (0..s.size()).map(|r| !queued.contains(&r)).collect();
        let plan = SmartChain::new(&s, Some(eligible), 0.0, &[], soft()).build(
            &seed,
            3,
            &[],
            walk.as_ref(),
            None,
        );
        played.extend(&plan.rows);
        queued.extend(&plan.rows);
        seed = s
            .id(*plan.rows.last().expect("rows"))
            .expect("id")
            .to_string();
        walk = plan.walk;
    }
    let first: HashSet<usize> = played[..8].iter().copied().collect();
    assert_eq!(first, NEIGHBOURS.collect::<HashSet<_>>());
    assert_eq!(walk.map(|w| w.picks), Some(ids(&s, &played)));
}

#[test]
fn a_walk_keeps_the_latest_picks_of_the_longest_queue_the_app_plans() {
    let s = library(125, 25);
    let q = build(&s, 50);
    let walk = q.walk.clone().expect("walk");
    let start = q.rows.len() - WALK_WINDOW;
    assert_eq!(walk.picks, ids(&s, &q.rows[start..]));
    assert!(walk.picks_under_intent <= walk.picks.len());
}

#[test]
fn a_soft_neighbourhood_lets_a_strongly_preferred_outsider_in_and_keeps_the_rest_first() {
    let s = satellites();
    let outsider = *SATELLITES.start();
    let plan = |bonus: f32| {
        let tuning = ChainTuning {
            continue_after_exhaustion: true,
            neighbourhood_bonus: bonus,
            personal_affinity: Some(Rc::new(
                move |row: usize| {
                    if row == outsider {
                        1.0
                    } else {
                        0.0
                    }
                },
            )),
            personal_weight: 6.0,
            ..ChainTuning::default()
        };
        SmartChain::new(&s, None, 0.0, &[], tuning)
            .build("0", 3, &[], None, None)
            .rows
    };
    assert!(
        !plan(f32::INFINITY).contains(&outsider),
        "the hard neighbourhood admits no outsider"
    );
    assert!(plan(0.5).contains(&outsider), "a small bonus lets it in");
    assert!(
        plan(10.0).iter().all(|r| NEIGHBOURS.contains(r)),
        "a large bonus keeps the neighbourhood first"
    );
}

#[test]
fn rings_around_the_pick_keep_the_walk_near_it_after_its_closest_tracks_run_out() {
    let s = rings();
    let inner: HashSet<usize> = (1..=4).collect();
    let outer = 5..=8;
    let escape = 9..=12;
    for row in 1..=4 {
        assert!(
            close_at(&s, 0, row, NICHE_COS),
            "row {row} must neighbour the pick"
        );
    }
    for row in outer.clone() {
        assert!(
            !close_at(&s, 0, row, NICHE_COS),
            "row {row} outside the first ring"
        );
        assert!(close_at(&s, 0, row, 0.25), "row {row} inside a wider ring");
    }
    for row in escape.clone() {
        assert!(!close_at(&s, 0, row, 0.20), "row {row} beyond every ring");
    }
    let plan = |step: f32, seed_pull: Option<f32>| {
        let mut tuning = ChainTuning {
            continue_after_exhaustion: true,
            ring_step: step,
            ring_floor: 0.20,
            ..ChainTuning::default()
        };
        if let Some(p) = seed_pull {
            tuning.ring_seed_pull = p;
        }
        SmartChain::new(&s, None, 0.0, &[], tuning).build("0", 6, &[], None, None)
    };
    let plain = plan(0.0, None);
    let ringed = plan(0.05, None);
    assert_eq!(
        plain.rows[..4].iter().copied().collect::<HashSet<_>>(),
        inner
    );
    assert_eq!(
        ringed.rows[..4].iter().copied().collect::<HashSet<_>>(),
        inner
    );
    assert!(
        escape.contains(&plain.rows[4]),
        "without rings the walk follows its last track out: {:?}",
        plain.rows
    );
    assert!(
        ringed.rows[4..].iter().all(|r| outer.contains(r)),
        "with rings it widens around the pick: {:?}",
        ringed.rows
    );
    let walk = ringed.walk.expect("walk");
    assert_eq!(walk.intent, "0");
    assert!(walk.ring < NICHE_COS, "the widened ring carries over");
    let previous_decides = plan(0.05, Some(0.0)).rows;
    assert!(
        previous_decides[4..].iter().all(|r| outer.contains(r)),
        "rings still bound the walk: {previous_decides:?}"
    );
}

#[test]
fn the_style_gate_skips_a_track_of_another_style_while_one_of_the_same_style_remains() {
    let s = styles();
    let first = |gate: f32| {
        let tuning = ChainTuning {
            style_gate: gate,
            ..ChainTuning::default()
        };
        SmartChain::new(&s, None, 0.0, &[], tuning)
            .build("0", 1, &[], None, None)
            .rows
    };
    assert_eq!(first(f32::NEG_INFINITY), vec![1]);
    assert_eq!(first(0.2), vec![2]);
}

#[test]
fn a_learned_correction_can_prefer_the_picks_style_over_the_closest_sound() {
    let s = styles();
    let first = |weights: Option<Vec<f32>>| {
        let tuning = ChainTuning {
            rerank_weights: weights,
            ..soft()
        };
        SmartChain::new(&s, None, 0.0, &[], tuning)
            .build("0", 1, &[], None, None)
            .rows
    };
    assert_eq!(first(None), vec![1]);
    assert_eq!(first(Some(vec![0.0; FEATURES])), vec![1]);
    let mut style = vec![0.0; FEATURES];
    style[rerank::STYLE_SEED] = 10.0;
    assert_eq!(first(Some(style)), vec![2]);
}

#[test]
fn the_sound_floor_passes_over_a_track_that_sounds_far_from_the_previous_pick() {
    let s = styles();
    let mut style_first = vec![0.0; FEATURES];
    style_first[rerank::STYLE_SEED] = 10.0;
    let between = (s.centered_cosine(0, 1) + s.centered_cosine(0, 2)) / 2.0;
    let first = |floor: f32| {
        let tuning = ChainTuning {
            rerank_weights: Some(style_first.clone()),
            sound_floor: floor,
            ..soft()
        };
        SmartChain::new(&s, None, 0.0, &[], tuning)
            .build("0", 1, &[], None, None)
            .rows
    };
    assert_eq!(first(f32::NEG_INFINITY), vec![2]);
    assert_eq!(first(between), vec![1]);
    assert_eq!(first(2.0), vec![2]);
}

#[test]
fn the_learned_corrections_features_are_the_chains_own_numbers() {
    let s = styles();
    let mut out = vec![0f32; FEATURES];
    rerank::features(&s, &mut out, 2, 0, 0, 0, 0.5, 0.25, 0.75, false, true);
    assert_eq!(out[rerank::AUDIO_PREVIOUS], 0.5);
    assert_eq!(out[rerank::AUDIO_REFERENCE], 0.25);
    assert_eq!(out[rerank::AUDIO_SEED], s.centered_cosine(0, 2));
    assert_eq!(Some(out[rerank::STYLE_SEED]), s.descriptor_cosine(0, 2));
    assert_eq!(out[rerank::STYLE_SEED], out[rerank::STYLE_PREVIOUS]);
    assert_eq!(out[rerank::TEXT_SEED], 0.0);
    assert_eq!(out[rerank::SCORER], 0.75);
    assert_eq!(out[rerank::STYLE_KNOWN], 1.0);
    assert_eq!(out[rerank::IN_NEIGHBOURHOOD], 1.0);
}

#[test]
fn tracing_explains_every_pick_and_changes_none() {
    let s = satellites();
    for tuning in [ChainTuning::default(), soft()] {
        let mut traces: Vec<PickTrace> = Vec::new();
        let chain = SmartChain::new(&s, None, 0.0, &[], tuning);
        let mut sink = |t: PickTrace| traces.push(t);
        let traced = chain.build("0", 10, &[], None, Some(&mut sink));
        assert_eq!(chain.build("0", 10, &[], None, None), traced);
        assert_eq!(
            traced.rows,
            traces.iter().map(|t| t.row).collect::<Vec<_>>()
        );
        assert_eq!(
            traces.iter().map(|t| t.position).collect::<Vec<_>>(),
            (0..10).collect::<Vec<_>>()
        );
        assert!(traces.iter().all(|t| {
            ["audio", "state", "text", "descriptor"].contains(&t.channel) && t.terms.len() == 8
        }));
        assert!(traces.iter().all(|t| {
            t.candidates.len() % CANDIDATE_WIDTH == 0
                && t.candidates
                    .chunks(CANDIDATE_WIDTH)
                    .any(|c| c[0] as usize == t.row)
        }));
    }
}

#[test]
fn without_the_continuation_mode_a_walk_changes_nothing() {
    let s = satellites();
    let walk = ChainWalk::new("0".into(), vec!["1".into()], 1);
    let chain = SmartChain::new(&s, None, 0.0, &[], ChainTuning::default());
    let plain = chain.build("1", 5, &[], None, None);
    assert_eq!(plain, chain.build("1", 5, &[], Some(&walk), None));
    assert!(plain.walk.is_none());
}
