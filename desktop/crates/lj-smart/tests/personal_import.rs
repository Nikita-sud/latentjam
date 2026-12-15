// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `PersonalImportTest.kt`: imported evidence obeys v6 / v6.1 like the device's own, with
//! one jar per pair, one A-day clock per anchor and one reference. Song 0 is A, song 1 is B.

mod personal_support;

use lj_history::types::{PickSurface, TrackId};
use lj_smart::personal::model::{utc_day, FULL_AFFINITY, FULL_STRENGTH, IMPORT, IMPORT_ANCHOR_CAP};
use lj_smart::personal::{PersonalListen, PersonalModel, PersonalStart, PersonalTrack};
use personal_support::{pow, sorted, DAY, HOUR};

/// 2023-11-15 08:13 UTC.
const T0: i64 = 1_700_000_000_000 + 10 * HOUR;

fn library() -> Vec<PersonalTrack> {
    (0..60)
        .map(|i| PersonalTrack {
            duration_ms: Some(200_000),
            ..PersonalTrack::new(
                format!("t{i}").as_str(),
                format!("song {i}"),
                vec![format!("artist {}", i / 10)],
            )
        })
        .collect()
}

fn imported(id: i32, at: i64) -> PersonalListen {
    personal_support::listen(
        &format!("t{id}"),
        at,
        None,
        true,
        false,
        PersonalStart::Imported,
    )
}

fn own(id: i32, at: i64) -> PersonalListen {
    let mut l = personal_support::listen(
        &format!("t{id}"),
        at,
        Some(200_000),
        true,
        false,
        PersonalStart::Pick,
    );
    l.surface = Some(PickSurface::Search);
    l
}

fn imported_habit(n: i64, start: i64) -> Vec<PersonalListen> {
    (0..n)
        .flat_map(|i| {
            vec![
                imported(0, start + i * DAY),
                imported(1, start + i * DAY + 200_000),
            ]
        })
        .collect()
}

fn model_with(
    listens: Vec<PersonalListen>,
    now_ms: Option<i64>,
    local_day: &dyn Fn(i64) -> i64,
) -> PersonalModel {
    PersonalModel::build(&sorted(listens), &library(), local_day, now_ms)
}

fn model(listens: Vec<PersonalListen>, now_ms: Option<i64>) -> PersonalModel {
    model_with(listens, now_ms, &utc_day)
}

fn jar_of(m: &PersonalModel) -> f32 {
    m.jar(
        m.song_of(&TrackId::new("t0")),
        m.song_of(&TrackId::new("t1")),
    )
}

#[test]
fn d2_the_listeners_own_a_days_elsewhere_age_an_imported_habit_like_a_device_one() {
    let habit = imported_habit(12, T0);
    let end = T0 + 365 * DAY;
    let before = jar_of(&model(habit.clone(), Some(end)));
    let elsewhere: Vec<PersonalListen> = (0..40)
        .flat_map(|d| {
            vec![
                own(0, T0 + (20 + d * 8) * DAY),
                own(2 + (d % 5) as i32, T0 + (20 + d * 8) * DAY + 200_000),
            ]
        })
        .collect();
    let after = jar_of(&model([habit, elsewhere].concat(), Some(end)));
    assert!((before * 0.25 - after).abs() <= 0.02, "{before} -> {after}");
}

#[test]
fn d3_an_export_keeps_aging_and_a_3_year_old_one_weighs_2_to_the_minus_1095_over_730_of_a_fresh_one(
) {
    let now = T0 + 2000 * DAY;
    let fresh = jar_of(&model(imported_habit(12, now - 20 * DAY), Some(now)));
    let old = jar_of(&model(
        imported_habit(12, now - 20 * DAY - 1095 * DAY),
        Some(now),
    ));
    assert!(fresh >= 4.5, "a fresh import still teaches: {fresh}");
    assert!((pow(0.5, 1095.0 / 730.0) as f32 - old / fresh).abs() <= 0.01);
    let unanchored = jar_of(&model(imported_habit(12, now - 20 * DAY), None));
    assert!((fresh / pow(0.5, 9.0 / 730.0) as f32 - unanchored).abs() <= 0.02);
}

#[test]
fn r1_tier_days_are_local_days() {
    let base = T0 + 14 * HOUR + 17 * 60_000;
    let listens: Vec<PersonalListen> = (0..3)
        .flat_map(|k| vec![own(0, base + k * HOUR), own(1, base + k * HOUR + 200_000)])
        .collect();
    let utc = model(listens.clone(), None);
    let zoned = model_with(listens, None, &|ms: i64| {
        let l = ms + 2 * HOUR;
        if l >= 0 {
            l / DAY
        } else {
            -((-l + DAY - 1) / DAY)
        }
    });
    let a = utc.song_of(&TrackId::new("t0"));
    let b = utc.song_of(&TrackId::new("t1"));
    assert_eq!(2, utc.days(a, b));
    assert_eq!(1, zoned.days(a, b));
    assert_eq!(2, utc.tier(a, b));
    assert_eq!(1, zoned.tier(a, b));
}

#[test]
fn r2_imported_artist_pair_evidence_is_under_the_per_anchor_cap() {
    let listens: Vec<PersonalListen> = (0..20)
        .flat_map(|j: i64| {
            let a = (j % 10) as i32;
            let b = 10 + (j * 2) as i32;
            (0..2).flat_map(move |k| {
                vec![
                    imported(a, T0 + (j * 2 + k) * DAY),
                    imported(b, T0 + (j * 2 + k) * DAY + 200_000),
                ]
            })
        })
        .collect();
    let m = model(listens, Some(T0 + 41 * DAY));
    let mut total = 0.0f32;
    for y in 1..=5 {
        total += m.artist_strength_of(&TrackId::new("t0"), &TrackId::new(format!("t{}", y * 10)))
            * FULL_STRENGTH;
    }
    assert!(total <= IMPORT_ANCHOR_CAP + 0.05, "uncapped: {total}");
}

#[test]
fn r3_imported_repeats_give_track_affinity() {
    let listens: Vec<PersonalListen> = (0..3)
        .flat_map(|k| {
            vec![
                imported(5, T0 + k * DAY),
                imported(5, T0 + k * DAY + 200_000),
            ]
        })
        .collect();
    let m = model(listens, None);
    let affinity = m.affinity(m.song_of(&TrackId::new("t5")));
    assert!(
        (3.0 * IMPORT / FULL_AFFINITY - affinity).abs() <= 0.02,
        "{affinity}"
    );
}
