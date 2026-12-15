// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `PersonalClockTest.kt` (with its `DayClockProbe`): the v6.1 weighted A-day clock. A
//! habit A → B fades on the days the listener plays A and goes elsewhere themselves, and only
//! slowly with the calendar. Song 0 is A, song 1 is B.

mod personal_support;

use lj_history::types::{PickSurface, TrackId};
use lj_smart::personal::model::utc_day;
use lj_smart::personal::{DayClock, PersonalListen, PersonalModel, PersonalStart, PersonalTrack};
use personal_support::{kotlin_test_pow_f32, kotlin_test_pow_f64, sorted, DAY, HOUR};

/// 2023-11-15 08:13 UTC.
const T0: i64 = 1_700_000_000_000 + 10 * HOUR;

fn library() -> Vec<PersonalTrack> {
    (0..40)
        .map(|i| {
            let in_album = (20..=29).contains(&i);
            PersonalTrack {
                album: in_album.then(|| "Album".to_string()),
                track_number: in_album.then_some(i - 19),
                duration_ms: Some(200_000),
                ..PersonalTrack::new(
                    format!("t{i}").as_str(),
                    format!("song {i}"),
                    vec![format!("artist {i}")],
                )
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
struct Opts {
    smart: bool,
    shuffle_off: bool,
    album_parent: bool,
    surface: Option<PickSurface>,
}

const DEFAULT: Opts = Opts {
    smart: false,
    shuffle_off: false,
    album_parent: false,
    surface: Some(PickSurface::Search),
};

fn listen_with(id: i32, at: i64, start: PersonalStart, o: Opts) -> PersonalListen {
    let mut l = personal_support::listen(&format!("t{id}"), at, Some(200_000), true, false, start);
    l.surface = o.surface;
    l.smart_sourced = o.smart;
    l.shuffle_off = o.shuffle_off;
    l.album_parent = o.album_parent;
    l
}

fn listen(id: i32, at: i64, start: PersonalStart) -> PersonalListen {
    listen_with(id, at, start, DEFAULT)
}

/// A → [b] picked by hand at [at].
fn pick(a: i32, b: i32, at: i64) -> Vec<PersonalListen> {
    vec![
        listen(a, at, PersonalStart::Pick),
        listen(b, at + 200_000, PersonalStart::Pick),
    ]
}

/// Eight own sessions 0 → 1 on eight days (b = 6), the last on day 7.
fn saturated() -> Vec<PersonalListen> {
    (0..8).flat_map(|i| pick(0, 1, T0 + i * DAY)).collect()
}

fn reference(at: i64) -> Vec<PersonalListen> {
    vec![listen(39, at, PersonalStart::Pick)]
}

fn cat(parts: &[Vec<PersonalListen>]) -> Vec<PersonalListen> {
    parts.iter().flatten().cloned().collect()
}

fn jar_with(listens: Vec<PersonalListen>, a: i32, b: i32, local_day: &dyn Fn(i64) -> i64) -> f32 {
    let m = PersonalModel::build(&sorted(listens), &library(), local_day, None);
    m.jar(
        m.song_of(&TrackId::new(format!("t{a}"))),
        m.song_of(&TrackId::new(format!("t{b}"))),
    )
}

fn jar(listens: Vec<PersonalListen>) -> f32 {
    jar_with(listens, 0, 1, &utc_day)
}

/// `DayClockProbe.factor`: the clock's raw factor (no half precision) for anchor 0's followers.
fn probe(
    local_day: &dyn Fn(i64) -> i64,
    ref_ms: i64,
    follows: &[(i64, i32, f64)],
    b: i32,
    at_ms: i64,
) -> f64 {
    let mut clock = DayClock::new(local_day, ref_ms);
    for &(at, song, weight) in follows {
        clock.follow(0, at, song, weight);
    }
    clock.finish();
    clock.factor(0, b, at_ms)
}

fn assert_close_f32(expected: f32, actual: f32, tolerance: f32, what: &str) {
    assert!(
        (expected - actual).abs() <= tolerance,
        "{what}: expected {expected}, got {actual}"
    );
}

#[test]
fn b_and_c_half_and_half_both_stay_at_least_5() {
    let listens: Vec<PersonalListen> = (0..60)
        .flat_map(|d| pick(0, if d % 2 == 0 { 1 } else { 2 }, T0 + d * DAY))
        .collect();
    let b = jar_with(listens.clone(), 0, 1, &utc_day);
    let c = jar_with(listens, 0, 2, &utc_day);
    assert!(b >= 5.0 && c >= 5.0, "B {b} C {c}");
}

#[test]
fn dormant_180_days_keeps_at_least_4() {
    let b = jar(cat(&[saturated(), reference(T0 + 7 * DAY + 180 * DAY)]));
    assert!(b >= 4.0, "b {b}");
    assert_close_f32(
        6.0 * kotlin_test_pow_f32(0.5, 180.0 / 730.0),
        b,
        0.02,
        "dormant",
    );
}

#[test]
fn no_smart_hop_shuffle_or_for_you_follower_lowers_b() {
    let end = T0 + 60 * DAY;
    let followers: Vec<PersonalListen> = (0..30)
        .flat_map(|d| {
            let at = T0 + (10 + d) * DAY;
            vec![
                listen(0, at, PersonalStart::Pick),
                listen_with(
                    5 + (d % 3) as i32,
                    at + 200_000,
                    PersonalStart::Auto,
                    Opts {
                        smart: true,
                        ..DEFAULT
                    },
                ),
                listen(0, at + 2 * HOUR, PersonalStart::Pick),
                listen_with(
                    9,
                    at + 2 * HOUR + 200_000,
                    PersonalStart::Auto,
                    Opts {
                        shuffle_off: false,
                        ..DEFAULT
                    },
                ),
                listen(0, at + 4 * HOUR, PersonalStart::Pick),
                listen_with(
                    11,
                    at + 4 * HOUR + 200_000,
                    PersonalStart::Pick,
                    Opts {
                        surface: Some(PickSurface::ForYou),
                        ..DEFAULT
                    },
                ),
            ]
        })
        .collect();
    assert_eq!(
        jar(cat(&[saturated(), reference(end)])),
        jar(cat(&[saturated(), followers, reference(end)]))
    );
}

#[test]
fn genre_only_days_never_change_b() {
    let end = T0 + 60 * DAY;
    let genre: Vec<PersonalListen> = (0..30)
        .flat_map(|d| {
            pick(
                10 + (d % 5) as i32,
                15 + (d % 5) as i32,
                T0 + (10 + d) * DAY,
            )
        })
        .collect();
    assert_eq!(
        jar(cat(&[saturated(), reference(end)])),
        jar(cat(&[saturated(), genre, reference(end)]))
    );
}

#[test]
fn stop_only_a_days_change_only_the_calendar_term() {
    let end = T0 + 60 * DAY;
    let stops: Vec<PersonalListen> = (0..30)
        .map(|d| listen(0, T0 + (10 + d) * DAY, PersonalStart::Pick))
        .collect();
    let b = jar(cat(&[saturated(), stops, reference(end)]));
    assert_eq!(jar(cat(&[saturated(), reference(end)])), b);
    assert_close_f32(
        6.0 * kotlin_test_pow_f32(0.5, (end - (T0 + 7 * DAY)) as f32 / (730.0 * DAY as f32)),
        b,
        0.02,
        "calendar",
    );
}

#[test]
fn twenty_album_order_a_days_keep_at_least_4_9() {
    let habit: Vec<PersonalListen> = (0..8).flat_map(|i| pick(22, 1, T0 + i * DAY)).collect();
    let album: Vec<PersonalListen> = (0..20)
        .flat_map(|d| {
            let at = T0 + (10 + d) * DAY;
            let o = Opts {
                shuffle_off: true,
                album_parent: true,
                ..DEFAULT
            };
            vec![
                listen_with(22, at, PersonalStart::Pick, o),
                listen_with(23, at + 200_000, PersonalStart::Auto, o),
            ]
        })
        .collect();
    let b = jar_with(cat(&[habit, album]), 22, 1, &utc_day);
    assert!(b >= 4.9, "b {b}");
}

#[test]
fn one_a_day_elsewhere_lowers_b_by_at_most_3_5_percent() {
    let last = T0 + 7 * DAY;
    let factor = probe(&utc_day, last + DAY, &[(last + DAY, 2, 1.0)], 1, last);
    assert!(1.0 - factor <= 0.035, "lowered by {}", 1.0 - factor);
    let before = jar(saturated());
    let after = jar(cat(&[saturated(), pick(0, 2, last + DAY)]));
    assert_close_f32(before * factor as f32, after, 4.0 / 1024.0, "in the store");
}

#[test]
fn a_day_of_b_itself_is_no_day_elsewhere_for_a_to_b_and_the_days_strongest_other_follower_counts_once(
) {
    let reference = T0 + 30 * DAY;
    let at = T0 + 5 * DAY;
    let calendar = kotlin_test_pow_f64(0.5, (reference - at) as f64 / (730.0 * DAY as f64));
    let d = T0 + 10 * DAY;
    let f = |follows: &[(i64, i32, f64)], b: i32| probe(&utc_day, reference, follows, b, at);
    let close = |expected: f64, actual: f64, what: &str| {
        assert!(
            (expected - actual).abs() <= 1e-12,
            "{what}: {expected} vs {actual}"
        );
    };
    close(calendar, f(&[(d, 1, 1.0)], 1), "B's own day");
    close(
        calendar * kotlin_test_pow_f64(0.5, 1.0 / 20.0),
        f(&[(d, 1, 1.0)], 2),
        "elsewhere for C",
    );
    let day = [
        (d, 1, 1.0),
        (d + HOUR, 2, 1.0),
        (d + 2 * HOUR, 2, 1.0),
        (d + 3 * HOUR, 3, 0.25),
    ];
    close(
        calendar * kotlin_test_pow_f64(0.5, 1.0 / 20.0),
        f(&day, 1),
        "one day",
    );
    close(
        calendar * kotlin_test_pow_f64(0.5, 0.25 / 20.0),
        f(&[(d, 3, 0.25)], 1),
        "a continuation",
    );
}

/// A zone at UTC+1 that moves to UTC+2 at [SWITCH] (a DST change), in local calendar days.
const SWITCH: i64 = T0 + 12 * DAY;

fn dst_day(ms: i64) -> i64 {
    let offset = if ms < SWITCH { HOUR } else { 2 * HOUR };
    let local = ms + offset;
    if local >= 0 {
        local / DAY
    } else {
        -((-local + DAY - 1) / DAY)
    }
}

#[test]
fn local_days_with_a_dst_change_and_the_golden() {
    let late = T0 + 14 * HOUR + 17 * 60_000; // 22:30 UTC
    let elsewhere = cat(&[
        pick(0, 2, late + 10 * DAY),
        pick(0, 3, late + 13 * DAY),
        pick(0, 4, late + 13 * DAY + 2 * HOUR),
    ]);
    let listens = cat(&[saturated(), elsewhere, reference(T0 + 40 * DAY)]);
    let utc = jar(listens.clone());
    let dst = jar_with(listens, 0, 1, &dst_day);
    assert!(
        dst > utc,
        "under the zone the two late picks of day 13 share one local day"
    );
    let got = [
        f64::from(utc),
        f64::from(dst),
        probe(
            &dst_day,
            T0 + 40 * DAY,
            &[(late + 10 * DAY, 2, 1.0), (late + 13 * DAY, 3, 1.0)],
            1,
            T0 + 7 * DAY,
        ),
    ];
    // The Kotlin test allows 1e-9 + 1e-6 relative; these are the JVM's values to the bit.
    for (i, (g, e)) in got.iter().zip(GOLDEN).enumerate() {
        assert!(lj_smart::kt::same_bits_f64(*g, e), "value {i}: {g} vs {e}");
    }
}

const GOLDEN: [f64; 3] = [5.2421875, 5.42578125, 0.9042505782372094];
