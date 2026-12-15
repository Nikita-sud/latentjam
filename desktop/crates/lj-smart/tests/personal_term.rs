// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The tests of `PersonalV6Test.kt` that need no chain (the jar, the term, the cluster guard's
//! rules) and `degenerate delta` of `PersonalChainTest.kt`. The term runs over the V6 test's
//! snapshot rows "0".."119" in order (the snapshot keeps its input order). The tests that plan
//! queues through `SmartChain` wait for the chain's port.

mod personal_support;

use std::sync::Arc;

use lj_history::types::TrackId;
use lj_playback::random::KotlinRandom;
use lj_smart::personal::model::{jar_fold, utc_day, JarStep, HALF_LIFE_MS, JAR_REJECT};
use lj_smart::personal::{
    PersonalInputs, PersonalListen, PersonalModel, PersonalStart, PersonalTerm, PersonalTrack,
};
use personal_support::{pow, sorted, KotlinRandomExt, DAY, HOUR};

const T0: i64 = 1_700_000_000_000;
/// 00:13 UTC: a day's worth of hourly sessions from here stays on one calendar day.
const DAWN: i64 = T0 + 2 * HOUR;

fn row_ids() -> Vec<TrackId> {
    (0..120).map(|i| TrackId::new(i.to_string())).collect()
}

fn library() -> Vec<PersonalTrack> {
    row_ids()
        .into_iter()
        .map(|id| PersonalTrack {
            duration_ms: Some(200_000),
            key: format!("song {}", id.as_str()),
            artists: vec![format!("artist {}", id.as_str())],
            ..PersonalTrack::new(id, "", Vec::new())
        })
        .collect()
}

fn own_listen(id: &str, at: i64) -> PersonalListen {
    personal_support::listen(id, at, Some(200_000), true, false, PersonalStart::Pick)
}

fn pick(a: i32, b: i32, at: i64) -> Vec<PersonalListen> {
    vec![
        own_listen(&a.to_string(), at),
        own_listen(&b.to_string(), at + 200_000),
    ]
}

/// A hard skip (5 s) of [b] offered right after [a].
fn skip(a: i32, b: i32, at: i64) -> Vec<PersonalListen> {
    let mut skipped = personal_support::listen(
        &b.to_string(),
        at + 200_000,
        Some(5_000),
        false,
        true,
        PersonalStart::Auto,
    );
    skipped.smart_sourced = true;
    vec![own_listen(&a.to_string(), at), skipped]
}

/// Background listening: random pairs among rows 1–60, three sessions a day.
fn background(days: i64, end: i64) -> Vec<PersonalListen> {
    let mut random = KotlinRandom::new(5);
    let mut out = Vec::new();
    for d in 0..days {
        for s in 0..3 {
            let at = end - (days - d) * DAY + s * 4 * HOUR + 4_380_000;
            out.push(own_listen(&(1 + random.next_int_below(60)).to_string(), at));
            out.push(own_listen(
                &(1 + random.next_int_below(60)).to_string(),
                at + 200_000,
            ));
        }
    }
    out
}

fn model(listens: &[PersonalListen]) -> PersonalModel {
    PersonalModel::build(&sorted(listens.to_vec()), &library(), &utc_day, None)
}

fn term(listens: &[PersonalListen]) -> PersonalTerm {
    let m = PersonalModel::build(listens, &library(), &utc_day, None);
    PersonalTerm::new(&row_ids(), PersonalInputs::new(Arc::new(m)))
}

fn jar_of(m: &PersonalModel, a: i32, b: i32) -> f32 {
    m.jar(
        m.song_of(&TrackId::new(a.to_string())),
        m.song_of(&TrackId::new(b.to_string())),
    )
}

fn saturate(n: i64, start: i64) -> Vec<PersonalListen> {
    (0..n).flat_map(|i| pick(0, 1, start + i * HOUR)).collect()
}

fn decay120(at: i64, reference: i64) -> f64 {
    pow(0.5, (reference - at).max(0) as f64 / (120.0 * DAY as f64))
}

fn close(expected: f32, actual: f32, tolerance: f32, what: &str) {
    assert!(
        (expected - actual).abs() <= tolerance,
        "{what}: expected {expected}, got {actual}"
    );
}

// ---- The jar ----

#[test]
fn jar_a_saturated_habit_walks_6_4_3_2_0_and_floors_at_minus_1_8_and_one_skip_changes_nothing() {
    let base = saturate(8, DAWN);
    close(6.0, jar_of(&model(&base), 0, 1), 1e-3, "saturated");
    for (skips, b) in [(1, 6.0), (2, 4.0), (3, 3.0), (4, 2.0), (6, 0.0), (8, -1.8)] {
        let mut listens = base.clone();
        for i in 0..skips {
            listens.extend(skip(0, 1, DAWN + (10 + i) * HOUR));
        }
        let m = model(&listens);
        close(b, jar_of(&m, 0, 1), 0.02, &format!("after {skips} skips"));
        assert_eq!(
            1,
            m.tier(m.song_of(&TrackId::new("0")), m.song_of(&TrackId::new("1"))),
            "one day: tier 1 after {skips} skips"
        );
    }
}

#[test]
fn jar_4_skips_then_4_picks_is_back_to_at_least_0_85() {
    let mut listens = saturate(8, DAWN);
    for i in 0..4 {
        listens.extend(skip(0, 1, DAWN + (10 + i) * HOUR));
    }
    for i in 0..4 {
        listens.extend(pick(0, 1, DAWN + (19 + i) * HOUR));
    }
    let b = jar_of(&model(&listens), 0, 1);
    assert!(b / 6.0 >= 0.85, "b/6 {}", b / 6.0);
}

#[test]
fn jar_a_pick_the_personal_term_made_adds_nothing_and_its_skip_counts_in_full() {
    let own = saturate(2, T0);
    let mut accepted = personal_support::listen(
        "1",
        T0 + 5 * HOUR + 200_000,
        Some(200_000),
        true,
        false,
        PersonalStart::Auto,
    );
    accepted.smart_sourced = true;
    accepted.personal_changed = true;
    let changed = vec![own_listen("0", T0 + 5 * HOUR), accepted];
    close(
        jar_of(&model(&own), 0, 1),
        jar_of(&model(&[own.clone(), changed].concat()), 0, 1),
        0.005,
        "an accepted personalChanged pick adds 0",
    );
    let skipped: Vec<PersonalListen> = (0..2)
        .flat_map(|k| {
            let mut s = personal_support::listen(
                "1",
                T0 + (6 + k) * HOUR + 200_000,
                Some(5_000),
                false,
                true,
                PersonalStart::Auto,
            );
            s.smart_sourced = true;
            s.personal_changed = true;
            vec![own_listen("0", T0 + (6 + k) * HOUR), s]
        })
        .collect();
    close(
        -0.3,
        jar_of(&model(&[own, skipped].concat()), 0, 1),
        0.01,
        "1.7 − 1 − 1",
    );
}

#[test]
fn jar_smart_positives_are_capped_causally_at_a_quarter_of_the_own_so_far() {
    let smart = |at: i64| {
        let mut b = personal_support::listen(
            "1",
            at + 200_000,
            Some(200_000),
            true,
            false,
            PersonalStart::Auto,
        );
        b.smart_sourced = true;
        vec![own_listen("0", at), b]
    };
    let mut listens = smart(T0);
    listens.extend(saturate(2, T0 + 2 * HOUR));
    for i in 0..6 {
        listens.extend(smart(T0 + (5 + i) * HOUR));
    }
    close(
        1.7 + 0.425,
        jar_of(&model(&listens), 0, 1),
        0.01,
        "causal cap",
    );
}

#[test]
fn jar_the_fold_over_decayed_values_is_the_natural_fold_at_1e_9() {
    let mut random = KotlinRandom::new(20261029);
    let half = HALF_LIFE_MS as f64;
    for _ in 0..200 {
        let reference = T0 + 400 * DAY;
        let count = 1 + random.next_int_below(25);
        let mut times: Vec<i64> = (0..count)
            .map(|_| reference - random.next_long_until(300 * DAY))
            .collect();
        times.sort_unstable();
        let kinds: Vec<i32> = times.iter().map(|_| random.next_int_below(3)).collect();
        let grades: Vec<f64> = kinds
            .iter()
            .map(|&k| {
                if k == JAR_REJECT {
                    [1.0, 0.5][random.next_int_below(2) as usize]
                } else {
                    [1.0, 0.85, 0.7, 0.35, 0.25][random.next_int_below(5) as usize]
                }
            })
            .collect();
        let steps: Vec<JarStep> = (0..times.len())
            .map(|i| JarStep {
                at_ms: times[i],
                value: grades[i] * decay120(times[i], reference),
                kind: kinds[i],
            })
            .collect();
        let (mut b, mut own, mut smart, mut held) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let mut rejections = 0;
        let mut last = times[0];
        for i in 0..times.len() {
            let d = pow(2.0, -(times[i] - last) as f64 / half);
            b *= d;
            own *= d;
            smart *= d;
            held *= d;
            last = times[i];
            match kinds[i] {
                0 => {
                    own += grades[i];
                    b += grades[i];
                }
                1 => {
                    let add = grades[i].min((0.25 * own - smart).max(0.0));
                    smart += add;
                    b += add;
                }
                _ => {
                    rejections += 1;
                    if rejections < 2 {
                        held += grades[i];
                        continue;
                    }
                    b -= held + grades[i];
                    held = 0.0;
                }
            }
            b = b.clamp(-1.8, 6.0);
        }
        b *= pow(2.0, -(reference - last) as f64 / half);
        let folded = jar_fold(&steps, &|t| decay120(t, reference));
        assert!((b - folded).abs() <= 1e-9, "{b} vs {folded}");
    }
}

#[test]
fn jar_golden_pinned_on_the_jvm() {
    let reference = T0 + 400 * DAY;
    let mut random = KotlinRandom::new(7);
    let got: Vec<f64> = (0..20)
        .map(|_| {
            let steps: Vec<JarStep> = (0..12)
                .map(|_| {
                    let at = reference - random.next_long_until(200 * DAY);
                    let kind = random.next_int_below(3);
                    JarStep {
                        at_ms: at,
                        value: (if kind == JAR_REJECT { 1.0 } else { 0.85 })
                            * decay120(at, reference),
                        kind,
                    }
                })
                .collect();
            jar_fold(&steps, &|t| decay120(t, reference))
        })
        .collect();
    // The Kotlin test allows 1e-9; these are the JVM's values to the bit.
    for (i, (g, e)) in got.iter().zip(GOLDEN_JAR).enumerate() {
        assert_eq!(g.to_bits(), e.to_bits(), "value {i}: {g} vs {e}");
    }
}

// ---- The term ----

fn with_background(planted: &[PersonalListen], end: i64) -> Vec<PersonalListen> {
    sorted([background(30, end - 40 * DAY), planted.to_vec()].concat())
}

fn addition(listens: &[PersonalListen], guard: bool, recency_loss: f32) -> f32 {
    term(listens).addition(0, 1, 1.0, recency_loss, false, true, &mut || guard)
}

#[test]
fn n_100_then_6_hard_skips_leaves_t_at_most_0_and_no_relief() {
    let end = T0 + 400 * DAY;
    let strong: Vec<PersonalListen> = (0..100)
        .flat_map(|i| pick(0, 1, end - 200 * DAY + i * DAY))
        .collect();
    let before = with_background(&strong, end);
    let m = model(&before);
    assert!(
        m.strong(m.song_of(&TrackId::new("0")), m.song_of(&TrackId::new("1"))),
        "D1-strong before the skips"
    );
    assert!(
        addition(&before, true, 1.0) > 1.0,
        "tier 2 with relief: {}",
        addition(&before, true, 1.0)
    );
    let skips: Vec<PersonalListen> = (0..6)
        .flat_map(|i| skip(0, 1, end - 50 * DAY + i * DAY))
        .collect();
    let after = with_background(&[strong, skips].concat(), end);
    let t = addition(&after, true, 0.0);
    let with_recency = addition(&after, true, 1.0);
    assert!(t <= 0.0, "t {t}");
    close(t, with_recency, 1e-6, "relief 0");
}

#[test]
fn d1_an_imported_habit_then_6_hard_device_skips_leaves_t_at_most_0_and_no_relief() {
    let end = T0 + 400 * DAY;
    let imported: Vec<PersonalListen> = (0..15)
        .flat_map(|k| {
            vec![
                personal_support::listen(
                    "0",
                    end - 200 * DAY + k * DAY,
                    None,
                    true,
                    false,
                    PersonalStart::Imported,
                ),
                personal_support::listen(
                    "1",
                    end - 200 * DAY + k * DAY + 200_000,
                    None,
                    true,
                    false,
                    PersonalStart::Imported,
                ),
            ]
        })
        .collect();
    let before = with_background(&imported, end);
    assert!(
        addition(&before, true, 1.0) > 1.0,
        "tier 2 before the skips: {}",
        addition(&before, true, 1.0)
    );
    let skips: Vec<PersonalListen> = (0..6)
        .flat_map(|i| skip(0, 1, end - 50 * DAY + i * DAY))
        .collect();
    let after = with_background(&[imported, skips].concat(), end);
    let t = addition(&after, true, 0.0);
    assert!(t <= 0.0, "t {t}");
    close(t, addition(&after, true, 1.0), 1e-6, "relief 0");
}

#[test]
fn one_skip_leaves_the_habit_term_unchanged_and_e7_alone_moves_t() {
    let end = T0 + 400 * DAY;
    let mut habit: Vec<PersonalListen> = (0..4)
        .flat_map(|i| pick(0, 1, end - 30 * DAY + i * DAY))
        .collect();
    habit.push(own_listen("59", end - 5 * DAY));
    let before = with_background(&habit, end);
    let after = with_background(&[habit, skip(0, 1, end - 10 * DAY)].concat(), end);
    let mb = model(&before);
    let ma = model(&after);
    close(jar_of(&mb, 0, 1), jar_of(&ma, 0, 1), 1e-6, "b unchanged");
    let e7 = ma.skip_penalty(ma.song_of(&TrackId::new("1")));
    close(
        addition(&before, false, 1.0) - e7,
        addition(&after, false, 1.0),
        1e-5,
        "only E7",
    );
    close(
        addition(&before, true, 1.0) - e7,
        addition(&after, true, 1.0),
        1e-5,
        "tier 2: only E7",
    );
}

#[test]
fn no_t_jump_at_decay_and_the_tier_2_step_is_reported() {
    let end = T0 + 400 * DAY;
    let habit: Vec<PersonalListen> = (0..6)
        .flat_map(|i| pick(0, 1, end - 300 * DAY + i * DAY))
        .collect();
    let mut previous = f32::NAN;
    let mut worst = 0.0f32;
    let mut daily: Vec<PersonalListen> = Vec::new();
    for d in 0..300 {
        daily.push(own_listen(
            &(2 + d % 50).to_string(),
            end - 290 * DAY + d * DAY,
        ));
        let listens = sorted([habit.clone(), daily.clone()].concat());
        let t = term(&listens).addition(0, 1, 1.0, 0.0, false, true, &mut || true);
        if !previous.is_nan() {
            worst = worst.max((t - previous).abs());
        }
        previous = t;
    }
    assert!(worst <= 0.02, "a jump of {worst}");
    let two: Vec<PersonalListen> = (0..2)
        .flat_map(|i| pick(0, 1, end - 10 * DAY + i * HOUR))
        .collect();
    let three = [two.clone(), pick(0, 1, end - 9 * DAY)].concat();
    let t2 = term(&two).addition(0, 1, 1.0, 0.0, false, true, &mut || true);
    let t3 = term(&three).addition(0, 1, 1.0, 0.0, false, true, &mut || true);
    assert!(t3 >= t2, "{t2} -> {t3}");
}

fn set(families: &[&str]) -> Vec<String> {
    families.iter().map(|f| f.to_string()).collect()
}

#[test]
fn cluster_guard_rules() {
    let guard = PersonalTerm::cluster_guard;
    assert!(
        guard(&set(&["rock", "pop"]), &set(&["rock"]), Some(0.0)),
        "primary in B"
    );
    assert!(
        !guard(
            &set(&["pop", "rock"]),
            &set(&["rock", "metal", "punk"]),
            Some(2.0)
        ),
        "primary out, Jaccard 1/4"
    );
    assert!(
        !guard(&set(&["pop", "rock"]), &set(&["rock", "folk"]), Some(0.5)),
        "primary out, Jaccard 1/3"
    );
    assert!(
        guard(
            &set(&["pop", "rock"]),
            &set(&["rock", "pop", "folk"]),
            Some(0.0)
        ),
        "primary in"
    );
    assert!(
        !guard(&set(&["pop", "rock"]), &set(&["folk", "rock"]), Some(0.0))
            && guard(
                &set(&["folk", "rock"]),
                &set(&["rock", "folk", "jazz"]),
                Some(0.0)
            ),
        "Jaccard 2/3 passes"
    );
    assert!(
        !guard(&set(&["rock"]), &set(&["rock"]), Some(-0.01)),
        "theme z below 0"
    );
    assert!(
        !guard(&[], &set(&["rock"]), Some(0.99)),
        "no families: z ≥ 1"
    );
    assert!(guard(&[], &[], Some(1.0)), "no families: z ≥ 1");
    assert!(!guard(&[], &set(&["rock"]), None), "no families, no theme");
    assert!(
        guard(&set(&["rock"]), &set(&["rock"]), None),
        "no theme: families alone"
    );
}

#[test]
fn degenerate_delta() {
    assert_eq!(
        0.0,
        PersonalTerm::delta(&[1.5; 10], &[true; 10]),
        "equal scores"
    );
    assert_eq!(0.0, PersonalTerm::delta(&[1.0], &[true]), "one candidate");
    let nine: Vec<f32> = (0..9).map(|i| i as f32).collect();
    close(
        0.5 * 4.0,
        PersonalTerm::delta(&nine, &[true; 9]),
        1e-6,
        "nine",
    );
    let many: Vec<f32> = (0..200).map(|i| i as f32).collect();
    close(
        0.5 * (186.75 - 162.25),
        PersonalTerm::delta(&many, &[true; 200]),
        1e-4,
        "top 50",
    );
    let partly: Vec<f32> = (0..12)
        .map(|i| if i < 9 { i as f32 } else { 1000.0 })
        .collect();
    let scored: Vec<bool> = (0..12).map(|i| i < 9).collect();
    close(
        0.5 * 4.0,
        PersonalTerm::delta(&partly, &scored),
        1e-6,
        "unscored rows",
    );
}

#[rustfmt::skip]
const GOLDEN_JAR: [f64; 20] = [
    1.0876130559674673, -0.03228220789354208, 0.09694320192894446, 1.0057575107131649, -1.6216513476802974,
    1.1502126396256962, 0.5799878869729357, -1.3315343571597489, 0.034150783348119274, -0.5185723854547576,
    2.5083118084414973, -1.4921476176724675, -1.758290869777107, 0.020174099170831128, -0.7375609556425172,
    0.5169443298633153, 3.005422894614239, 2.305988978094338, 1.253477937876755, 1.6859701418913646,
];
