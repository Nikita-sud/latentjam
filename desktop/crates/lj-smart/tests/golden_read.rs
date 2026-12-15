// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The golden outputs read whole and checked against the folder's README, each other and the
//! production configuration. Skips (passes with a note) when the folder is absent.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use lj_smart::chain::SmartEngineConfig;
use lj_smart::golden::inputs::{digest, read_run, read_sha256sums};
use lj_smart::golden::{CallKind, Golden, QueueLabel, ScenarioReplay};

fn golden() -> Option<Golden> {
    let g = Golden::locate();
    if g.is_none() {
        eprintln!("note: the SMART golden folder is absent (set LJ_SMART_GOLDEN); skipped");
    }
    g
}

fn all(g: &Golden) -> Vec<ScenarioReplay> {
    g.stream()
        .expect("stream opens")
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_else(|e| panic!("{e}"))
}

#[derive(Default, Debug, PartialEq)]
struct FamilyRow {
    scenarios: usize,
    min_rows: i64,
    max_rows: i64,
    calls: usize,
    queues: usize,
    traced_hops: usize,
    labels: BTreeMap<&'static str, usize>,
    engine_b: BTreeMap<&'static str, usize>,
    empty: usize,
}

fn row(
    scenarios: usize,
    rows: (i64, i64),
    calls: usize,
    queues: usize,
    traced_hops: usize,
    labels: &[(&'static str, usize)],
    engine_b: &[(&'static str, usize)],
) -> FamilyRow {
    FamilyRow {
        scenarios,
        min_rows: rows.0,
        max_rows: rows.1,
        calls,
        queues,
        traced_hops,
        labels: labels.iter().copied().collect(),
        engine_b: engine_b.iter().copied().collect(),
        empty: 0,
    }
}

#[test]
fn the_whole_golden_parses_and_its_counts_are_the_readmes() {
    let Some(g) = golden() else { return };
    let scenarios = all(&g);
    let mut families: BTreeMap<String, FamilyRow> = BTreeMap::new();
    let mut calls = 0;
    let mut embeds = 0;
    for s in &scenarios {
        let f = families.entry(s.scenario.family()).or_insert(FamilyRow {
            min_rows: i64::MAX,
            ..FamilyRow::default()
        });
        f.scenarios += 1;
        f.min_rows = f.min_rows.min(s.scenario.library_rows);
        f.max_rows = f.max_rows.max(s.scenario.library_rows);
        f.calls += s.calls.len();
        f.queues += s.queues.len();
        f.traced_hops += s.traces.len();
        for c in &s.calls {
            *f.labels.entry(c.call.out.label.name()).or_default() += 1;
            let b = match c.call.out.engine_b {
                Some(true) => "True",
                Some(false) => "False",
                None => "None",
            };
            *f.engine_b.entry(b).or_default() += 1;
            if c.call.out.ids.is_empty() {
                f.empty += 1;
            }
            embeds += c.call.seed_embed_attempts as i64;
        }
        calls += s.calls.len();
    }
    let ag = "audio-geometry";
    let expected: BTreeMap<String, FamilyRow> = [
        (
            "start/empty",
            row(
                16,
                (570, 3030),
                480,
                0,
                1120,
                &[(ag, 480)],
                &[("True", 480)],
            ),
        ),
        (
            "start/history",
            row(4, (570, 3030), 60, 0, 280, &[(ag, 60)], &[("True", 60)]),
        ),
        (
            "topup/empty",
            row(4, (570, 3030), 240, 60, 576, &[(ag, 240)], &[("True", 240)]),
        ),
        (
            "topup/history",
            row(
                8,
                (570, 3030),
                480,
                120,
                1152,
                &[(ag, 480)],
                &[("True", 480)],
            ),
        ),
        (
            "variety/start",
            row(10, (570, 2217), 50, 0, 200, &[(ag, 50)], &[("True", 50)]),
        ),
        (
            "variety/topup",
            row(5, (975, 975), 60, 15, 240, &[(ag, 60)], &[("True", 60)]),
        ),
        (
            "engineB-off/start",
            row(2, (570, 1040), 30, 0, 140, &[(ag, 30)], &[("False", 30)]),
        ),
        (
            "engineB-off/topup",
            row(2, (570, 1040), 24, 6, 96, &[(ag, 24)], &[("False", 24)]),
        ),
        (
            "metadata/start",
            row(
                1,
                (570, 570),
                15,
                0,
                0,
                &[("metadata", 15)],
                &[("None", 15)],
            ),
        ),
        (
            "metadata/topup",
            row(
                1,
                (570, 570),
                12,
                3,
                0,
                &[("metadata", 4), ("metadata-seed-unanalysed", 8)],
                &[("None", 12)],
            ),
        ),
        (
            "companion/start",
            row(1, (3030, 3030), 5, 0, 20, &[(ag, 5)], &[("True", 5)]),
        ),
        (
            "companion/topup",
            row(1, (3030, 3030), 12, 3, 48, &[(ag, 12)], &[("True", 12)]),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    assert_eq!(scenarios.len(), 55);
    assert_eq!(calls, 1468);
    assert_eq!(families, expected);

    let run = read_run(&g).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(run.engines, 55);
    assert_eq!(run.calls, 1468);
    assert_eq!(run.embed_calls, embeds);
    assert_eq!(run.classify_calls, 0);
    assert!(run.encoder_misses.is_empty());
    assert_eq!(run.trace_mode, "first");
}

#[test]
fn queues_and_traces_agree_with_the_calls() {
    let Some(g) = golden() else { return };
    let mut plans = 0;
    let mut traced_calls = 0;
    let mut flagged = 0;
    for s in all(&g) {
        let by_seq: HashMap<i64, &lj_smart::golden::Call> =
            s.calls.iter().map(|c| (c.call.seq, &c.call)).collect();
        // Every chooser queue serves its plans' picks in plan order.
        for q in &s.queues {
            assert_eq!(q.stopped, "hops");
            let mut at = 0;
            while at < q.picks.len() {
                let seq = q.picks[at].planned_by.expect("a plan starts with its seq");
                let call = by_seq[&seq];
                assert_eq!(call.kind, CallKind::ContinueSmartQueue);
                let mut n = 0;
                while at + n < q.picks.len() && (n == 0 || q.picks[at + n].planned_by.is_none()) {
                    let pick = &q.picks[at + n];
                    assert_eq!(pick.plan_position as usize, n + 1);
                    assert_eq!(
                        pick.id, call.out.ids[n],
                        "queue {} press {}",
                        q.seed, q.press
                    );
                    n += 1;
                }
                at += n;
                plans += 1;
            }
        }
        // Every traced call's picks are its returned ids, positions 0..length.
        let mut traced: BTreeMap<i64, Vec<(i32, &str)>> = BTreeMap::new();
        for t in &s.traces {
            let call = by_seq[&t.seq];
            assert!(call.traced);
            assert_eq!(t.seed, call.seed);
            traced.entry(t.seq).or_default().push((t.position, &t.pick));
        }
        for (seq, mut picks) in traced {
            let call = by_seq[&seq];
            picks.sort();
            let positions: Vec<i32> = picks.iter().map(|p| p.0).collect();
            assert_eq!(positions, (0..call.length).collect::<Vec<_>>());
            let ids: BTreeSet<&str> = picks.iter().map(|p| p.1).collect();
            let out: BTreeSet<&str> = call.out.ids.iter().map(String::as_str).collect();
            assert_eq!(ids, out, "call {seq}");
            traced_calls += 1;
        }
        flagged += s.calls.iter().filter(|c| c.call.traced).count();
    }
    assert_eq!(plans, 828);
    assert_eq!(traced_calls, 253);
    assert_eq!(flagged, 260);
    eprintln!("{plans} chooser plans match their calls; {traced_calls} of {flagged} traced calls have pick traces");
}

#[test]
fn every_referenced_id_exists_in_its_library() {
    let Some(g) = golden() else { return };
    let mut checked = 0usize;
    for s in all(&g) {
        let lib = &s.library;
        let mut check = |id: &str, what: &str| {
            assert!(
                lib.contains(id),
                "{}: {what} {id} is not in {}",
                s.scenario.scenario,
                lib.file
            );
            checked += 1;
        };
        for id in &s.scenario.favourites {
            check(id, "favourite");
        }
        for p in &s.scenario.playlists {
            p.track_ids
                .iter()
                .for_each(|id| check(id, "playlist track"));
        }
        for group in s
            .scenario
            .companion_groups
            .iter()
            .chain(&s.scenario.personal_playlists)
        {
            group.iter().for_each(|id| check(id, "group track"));
        }
        for c in &s.calls {
            let call = &c.call;
            check(&call.seed, "seed");
            call.library
                .excluded
                .iter()
                .for_each(|id| check(id, "excluded"));
            call.out.ids.iter().for_each(|id| check(id, "returned"));
            for id in call.preceding_track_ids.iter().flatten() {
                check(id, "preceding");
            }
            call.companion_groups
                .iter()
                .flatten()
                .for_each(|id| check(id, "companion"));
            for id in call.out.personal_changed.iter().flatten() {
                check(id, "personal change");
            }
            if let Some(p) = &call.personal {
                p.hearts.iter().for_each(|id| check(id, "heart"));
                p.playlists
                    .iter()
                    .flatten()
                    .for_each(|id| check(id, "personal playlist"));
            }
            for e in c.history_base.iter() {
                check(e.track_id.as_str(), "history event");
            }
        }
        for q in &s.queues {
            check(&q.seed, "queue seed");
            q.picks.iter().for_each(|p| check(&p.id, "queue pick"));
        }
        for t in &s.traces {
            check(&t.seed, "trace seed");
            check(&t.pick, "trace pick");
            t.candidates
                .iter()
                .for_each(|c| check(&c.id, "trace candidate"));
        }
    }
    eprintln!("{checked} id references found in their libraries");
    assert!(checked > 1_000_000);
}

#[test]
fn input_digests_equal_the_recorded_ones() {
    let Some(g) = golden() else { return };
    let mut recorded: BTreeMap<String, (String, i64)> = BTreeMap::new();
    for s in g.scenarios().unwrap_or_else(|e| panic!("{e}")) {
        for f in s.files.all() {
            let entry = recorded
                .entry(f.path.clone())
                .or_insert((f.sha256.clone(), f.bytes));
            assert_eq!(
                *entry,
                (f.sha256.clone(), f.bytes),
                "{} recorded twice differently",
                f.path
            );
        }
    }
    for (path, (sum, bytes)) in &recorded {
        let (actual, size) = digest(&g, path).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(&actual, sum, "{path}");
        assert_eq!(size as i64, *bytes, "{path}");
    }
    let sums = read_sha256sums(&g).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(sums.len(), 5);
    for (sum, path) in &sums {
        let (actual, _) = digest(&g, path).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(&actual, sum, "{path}");
    }
    eprintln!(
        "{} input files and {} outputs match their SHA-256",
        recorded.len(),
        sums.len()
    );
}

/// Every field of two configs that differs, floats by their bits.
fn differences(a: &SmartEngineConfig, b: &SmartEngineConfig) -> Vec<&'static str> {
    let bits = |v: &Option<Vec<f32>>| {
        v.as_ref()
            .map(|w| w.iter().map(|x| x.to_bits()).collect::<Vec<_>>())
    };
    let mut d = Vec::new();
    let mut check = |same: bool, name: &'static str| {
        if !same {
            d.push(name);
        }
    };
    check(a.embedding_dim == b.embedding_dim, "embeddingDim");
    check(a.model_locator == b.model_locator, "modelLocator");
    check(a.model_version == b.model_version, "modelVersion");
    check(
        a.typicality_weight.to_bits() == b.typicality_weight.to_bits(),
        "typicalityWeight",
    );
    check(
        a.continue_after_exhaustion == b.continue_after_exhaustion,
        "continueAfterExhaustion",
    );
    check(a.judged_scoring == b.judged_scoring, "judgedScoring");
    check(
        a.artist_run_penalty.to_bits() == b.artist_run_penalty.to_bits(),
        "artistRunPenalty",
    );
    check(
        a.queue_class_penalty.to_bits() == b.queue_class_penalty.to_bits(),
        "queueClassPenalty",
    );
    check(
        a.judged_correction == b.judged_correction,
        "judgedCorrection",
    );
    check(
        bits(&a.correction_weights) == bits(&b.correction_weights),
        "correctionWeights",
    );
    check(a.artist_sets == b.artist_sets, "artistSets");
    check(
        bits(&a.theme_weights) == bits(&b.theme_weights),
        "themeWeights",
    );
    check(a.theme_slots == b.theme_slots, "themeSlots");
    check(
        a.theme_bonus.to_bits() == b.theme_bonus.to_bits(),
        "themeBonus",
    );
    check(a.background_hub == b.background_hub, "backgroundHub");
    check(a.engine_b == b.engine_b, "engineB");
    d
}

#[test]
fn every_scenarios_engine_config_is_the_production_binding() {
    let Some(g) = golden() else { return };
    let scenarios = g.scenarios().unwrap_or_else(|e| panic!("{e}"));
    let mut levels = BTreeSet::new();
    for s in &scenarios {
        let level = s.settings.artist_variety_level;
        levels.insert(level);
        let production = SmartEngineConfig::production(level);
        let diff = differences(&production, &s.engine_config);
        assert!(diff.is_empty(), "{}: {diff:?}", s.scenario);
        assert_eq!(
            s.settings.artist_run_penalty_bits,
            production.artist_run_penalty.to_bits(),
            "{}",
            s.scenario
        );
    }
    eprintln!(
        "{} scenarios' engineConfig equal SmartEngineConfig::production at levels {levels:?}",
        scenarios.len()
    );
    assert_eq!(scenarios.len(), 55);
    assert!(levels.len() > 1);
}

#[test]
fn labels_and_engine_b_go_together() {
    let Some(g) = golden() else { return };
    for s in all(&g) {
        for c in &s.calls {
            let out = &c.call.out;
            match out.label {
                QueueLabel::AudioGeometry => assert!(out.engine_b.is_some()),
                _ => assert!(out.engine_b.is_none()),
            }
            assert_eq!(out.ids.len() as i32, c.call.length);
            assert_eq!(c.call.clock_ms, c.call.history.current.started_at_ms);
        }
    }
}
