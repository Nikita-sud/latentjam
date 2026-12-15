// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `PersonalModelTest.kt`: one test per evidence and aggregation rule, each with
//! PLAN_PERSONAL v2 §5's frozen criterion.

mod personal_support;

use lj_history::types::{PickSurface, TrackId};
use lj_smart::personal::model::{utc_day, LIFT_FILTER};
use lj_smart::personal::{PersonalListen, PersonalModel, PersonalStart, PersonalTrack};
use personal_support::DAY;

const T0: i64 = 1_700_000_000_000;
const TOL: f32 = 0.01;

fn library_n(n: i32, duration_ms: i64) -> Vec<PersonalTrack> {
    (0..n)
        .map(|i| PersonalTrack {
            duration_ms: Some(duration_ms),
            ..PersonalTrack::new(
                format!("t{i}").as_str(),
                format!("song{i}"),
                vec![format!("artist{i}")],
            )
        })
        .collect()
}

fn library() -> Vec<PersonalTrack> {
    library_n(120, 200_000)
}

/// How one play is written (the Kotlin `Log.play` parameters).
#[derive(Clone, Copy)]
struct Play {
    skipped_after_ms: Option<i64>,
    smart: bool,
    for_you: bool,
    surface: Option<PickSurface>,
    gap_ms: i64,
    completed: bool,
}

const PLAIN: Play = Play {
    skipped_after_ms: None,
    smart: false,
    for_you: false,
    surface: None,
    gap_ms: 0,
    completed: true,
};

/// A listening log; [session] starts a new one an hour later.
struct Log {
    listens: Vec<PersonalListen>,
    clock: i64,
}

impl Log {
    fn new(t0: i64) -> Log {
        Log {
            listens: Vec::new(),
            clock: t0,
        }
    }

    fn play_with(&mut self, track: i32, start: PersonalStart, p: Play) -> &mut Log {
        self.clock += p.gap_ms;
        let heard = p.skipped_after_ms.unwrap_or(200_000);
        let mut l = personal_support::listen(
            &format!("t{track}"),
            self.clock,
            Some(heard),
            p.completed && p.skipped_after_ms.is_none(),
            p.skipped_after_ms.is_some(),
            start,
        );
        l.surface = p.surface;
        l.smart_sourced = p.smart || p.for_you;
        l.for_you = p.for_you;
        self.listens.push(l);
        self.clock += heard;
        self
    }

    fn play(&mut self, track: i32, start: PersonalStart) -> &mut Log {
        self.play_with(track, start, PLAIN)
    }

    fn session(&mut self) -> &mut Log {
        self.clock += 3_600_000;
        self
    }
}

fn model_of(log: &Log, lib: &[PersonalTrack]) -> PersonalModel {
    PersonalModel::build(&log.listens, lib, &utc_day, None)
}

fn model(log: &Log) -> PersonalModel {
    model_of(log, &library())
}

fn s(m: &PersonalModel, id: i32) -> i32 {
    m.song_of(&TrackId::new(format!("t{id}")))
}

fn pos(m: &PersonalModel, a: i32, b: i32) -> f32 {
    m.positive(s(m, a), s(m, b))
}

fn strength(m: &PersonalModel, a: i32, b: i32) -> f32 {
    m.strength(s(m, a), s(m, b))
}

/// The same A → B occurrence in two sessions, as [occurrence] writes B.
fn twice(occurrence: impl Fn(&mut Log)) -> PersonalModel {
    let mut log = Log::new(T0);
    for _ in 0..2 {
        log.session().play(0, PersonalStart::Pick);
        occurrence(&mut log);
    }
    model(&log)
}

fn close(expected: f32, actual: f32, tolerance: f32) {
    assert!(
        (expected - actual).abs() <= tolerance,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn grades_per_occurrence_follow_the_frozen_table() {
    close(
        2.0 * 0.85,
        pos(
            &twice(|l| {
                l.play(1, PersonalStart::Pick);
            }),
            0,
            1,
        ),
        TOL,
    );
    close(
        2.0 * 1.0,
        pos(
            &twice(|l| {
                l.play_with(
                    1,
                    PersonalStart::Pick,
                    Play {
                        surface: Some(PickSurface::Search),
                        ..PLAIN
                    },
                );
            }),
            0,
            1,
        ),
        TOL,
    );
    close(
        2.0 * 0.7,
        pos(
            &twice(|l| {
                l.play_with(
                    1,
                    PersonalStart::Pick,
                    Play {
                        surface: Some(PickSurface::Queue),
                        ..PLAIN
                    },
                );
            }),
            0,
            1,
        ),
        TOL,
    );
    close(
        2.0 * 0.7,
        pos(
            &twice(|l| {
                l.play(1, PersonalStart::Queued);
            }),
            0,
            1,
        ),
        TOL,
    );
    close(
        2.0 * 0.25,
        pos(
            &twice(|l| {
                l.play(1, PersonalStart::Auto);
            }),
            0,
            1,
        ),
        TOL,
    );
    // An unfinished continuation is no acceptance.
    assert_eq!(
        0.0,
        pos(
            &twice(|l| {
                l.play_with(
                    1,
                    PersonalStart::Auto,
                    Play {
                        completed: false,
                        ..PLAIN
                    },
                );
            }),
            0,
            1
        )
    );
}

#[test]
fn a_link_smart_never_placed_is_not_shown_as_placed_by_smart() {
    let mut log = Log::new(T0);
    for _ in 0..3 {
        log.session()
            .play(0, PersonalStart::Pick)
            .play(1, PersonalStart::Pick);
    }
    for other in 2..=13 {
        log.session()
            .play(0, PersonalStart::Pick)
            .play(other, PersonalStart::Pick);
    }
    for other in 20..=28 {
        log.session()
            .play(other, PersonalStart::Pick)
            .play(1, PersonalStart::Pick);
    }
    for i in 0..170 {
        log.session()
            .play(30 + i % 80, PersonalStart::Pick)
            .play(110 + i % 85, PersonalStart::Pick);
    }
    for round in 0..12 {
        for i in 0..160 {
            log.session().play(30 + i, PersonalStart::Pick).play_with(
                30 + (i + 1 + round) % 160,
                PersonalStart::Auto,
                Play {
                    smart: true,
                    ..PLAIN
                },
            );
        }
    }
    for _ in 0..4 {
        log.session().play(14, PersonalStart::Pick).play_with(
            15,
            PersonalStart::Auto,
            Play {
                smart: true,
                ..PLAIN
            },
        );
    }
    let m = model_of(&log, &library_n(200, 200_000));
    assert_eq!(3, m.chosen_sessions(s(&m, 0), s(&m, 1)));
    assert!(
        m.lift(s(&m, 0), s(&m, 1)) < LIFT_FILTER,
        "the pair's own evidence does not pass"
    );
    let links = m.strong_links();
    assert!(
        links
            .iter()
            .filter(|l| l.from == s(&m, 0) && l.to == s(&m, 1))
            .all(|l| !l.smart_placed),
        "SMART never put 1 after 0"
    );
    let placed: Vec<_> = links
        .iter()
        .filter(|l| l.from == s(&m, 14) && l.to == s(&m, 15))
        .collect();
    assert_eq!(1, placed.len());
    assert!(
        placed[0].smart_placed,
        "a pair SMART did place keeps its mark"
    );
}

#[test]
fn smart_sourced_positives_count_at_most_a_quarter_of_the_listeners_own() {
    assert_eq!(
        0.0,
        pos(
            &twice(|l| {
                l.play_with(
                    1,
                    PersonalStart::Auto,
                    Play {
                        smart: true,
                        ..PLAIN
                    },
                );
            }),
            0,
            1
        )
    );
    assert_eq!(
        0.0,
        pos(
            &twice(|l| {
                l.play_with(
                    1,
                    PersonalStart::Pick,
                    Play {
                        for_you: true,
                        ..PLAIN
                    },
                );
            }),
            0,
            1
        )
    );
    let mut log = Log::new(T0);
    for _ in 0..2 {
        log.session()
            .play(0, PersonalStart::Pick)
            .play(1, PersonalStart::Pick);
    }
    for _ in 0..10 {
        log.session().play(0, PersonalStart::Pick).play_with(
            1,
            PersonalStart::Auto,
            Play {
                smart: true,
                ..PLAIN
            },
        );
    }
    let m = model(&log);
    close(1.7 + 0.25 * 1.7, pos(&m, 0, 1), TOL);
    assert_eq!(
        2,
        m.sessions(s(&m, 0), s(&m, 1)),
        "SMART's sessions are not the listener's own"
    );
}

#[test]
fn e6_and_album_order_discount_an_acceptance_and_for_you_picks_are_0_35() {
    let mut log = Log::new(T0);
    for _ in 0..2 {
        log.session()
            .play(0, PersonalStart::Pick)
            .play(1, PersonalStart::Pick);
    }
    for _ in 0..2 {
        log.session().play(0, PersonalStart::Pick).play_with(
            1,
            PersonalStart::Auto,
            Play {
                smart: true,
                ..PLAIN
            },
        );
    }
    close(1.7 + 0.25, pos(&model(&log), 0, 1), TOL);
    let mut for_you = Log::new(T0);
    for _ in 0..2 {
        for_you
            .session()
            .play(0, PersonalStart::Pick)
            .play(1, PersonalStart::Pick);
    }
    for _ in 0..2 {
        for_you.session().play(0, PersonalStart::Pick).play_with(
            1,
            PersonalStart::Pick,
            Play {
                for_you: true,
                ..PLAIN
            },
        );
    }
    close(1.7 + 0.25 * 1.7, pos(&model(&for_you), 0, 1), TOL);
    let lib: Vec<PersonalTrack> = (0..10)
        .map(|i| PersonalTrack {
            album: Some("rel".into()),
            track_number: Some(i + 1),
            duration_ms: Some(200_000),
            ..PersonalTrack::new(
                format!("t{i}").as_str(),
                format!("song{i}"),
                vec![format!("a{i}")],
            )
        })
        .collect();
    let mut album = Vec::new();
    for k in 0..2 {
        let at = T0 + k * DAY;
        let mut first =
            personal_support::listen("t0", at, Some(200_000), true, false, PersonalStart::Pick);
        first.album_parent = true;
        first.shuffle_off = true;
        let mut next = personal_support::listen(
            "t1",
            at + 200_000,
            Some(200_000),
            true,
            false,
            PersonalStart::Auto,
        );
        next.album_parent = true;
        next.shuffle_off = true;
        album.push(first);
        album.push(next);
    }
    let m = PersonalModel::build(&album, &lib, &utc_day, None);
    close(
        2.0 * 0.025,
        m.positive(
            m.song_of(&TrackId::new("t0")),
            m.song_of(&TrackId::new("t1")),
        ),
        0.002,
    );
}

#[test]
fn e3_attention_damping_and_duration() {
    let mut log = Log::new(T0);
    log.play(0, PersonalStart::Pick);
    for i in 1..=40 {
        log.play(i, PersonalStart::Auto);
    }
    log.session().play(0, PersonalStart::Pick);
    for i in 1..=40 {
        log.play(i, PersonalStart::Auto);
    }
    let m = model(&log);
    close(2.0 * 0.25, pos(&m, 1, 2), TOL);
    close(2.0 * 0.25 * 0.7, pos(&m, 5, 6), TOL);
    assert!(pos(&m, 30, 31) < 0.01);
    let mut short_log = Log::new(T0);
    for _ in 0..2 {
        short_log
            .session()
            .play(0, PersonalStart::Pick)
            .play(1, PersonalStart::Auto);
    }
    let short = model_of(&short_log, &library_n(120, 30_000));
    close(2.0 * 0.125, pos(&short, 0, 1), TOL);
    let mut long_log = Log::new(T0);
    for _ in 0..2 {
        long_log
            .session()
            .play(0, PersonalStart::Pick)
            .play(1, PersonalStart::Pick);
    }
    let long = model_of(&long_log, &library_n(120, 25 * 60_000));
    assert_eq!(0.0, pos(&long, 0, 1));
}

#[test]
fn e4_a_skip_run_is_one_rejection_and_a_sub_2_second_skip_is_ignored_and_smart_placement_does_not_matter(
) {
    let mut log = Log::new(T0 - 3 * 3_600_000);
    for _ in 0..2 {
        log.session()
            .play(0, PersonalStart::Pick)
            .play_with(
                1,
                PersonalStart::Auto,
                Play {
                    skipped_after_ms: Some(5_000),
                    smart: true,
                    ..PLAIN
                },
            )
            .play_with(
                2,
                PersonalStart::SkipNext,
                Play {
                    skipped_after_ms: Some(4_000),
                    ..PLAIN
                },
            )
            .play(3, PersonalStart::Pick);
    }
    let m = model(&log);
    close(1.0, m.rejection(s(&m, 0), s(&m, 1)), TOL);
    assert_eq!(
        0.0,
        m.rejection(s(&m, 0), s(&m, 2)),
        "the run is one rejection"
    );
    close(2.0 * 0.85, pos(&m, 0, 3), TOL);
    let mut late = Log::new(T0 - 3 * 3_600_000);
    for k in 0..2 {
        late.session()
            .play(0, PersonalStart::Pick)
            .play_with(
                1,
                PersonalStart::Auto,
                Play {
                    skipped_after_ms: Some(if k == 0 { 5_000 } else { 20_000 }),
                    ..PLAIN
                },
            )
            .play(3, PersonalStart::Pick);
    }
    let lm = model(&late);
    close(0.75, lm.rejection(s(&lm, 0), s(&lm, 1)), TOL);
    let mut accidental = Log::new(T0);
    for _ in 0..2 {
        accidental
            .session()
            .play(0, PersonalStart::Pick)
            .play_with(
                1,
                PersonalStart::Auto,
                Play {
                    skipped_after_ms: Some(1_500),
                    ..PLAIN
                },
            )
            .play(2, PersonalStart::Auto);
    }
    let am = model(&accidental);
    assert_eq!(0.0, am.rejection(s(&am, 0), s(&am, 1)));
    close(2.0 * 0.25, pos(&am, 0, 2), TOL);
    let mut once_log = Log::new(T0);
    once_log
        .play(0, PersonalStart::Pick)
        .play_with(
            1,
            PersonalStart::Auto,
            Play {
                skipped_after_ms: Some(5_000),
                ..PLAIN
            },
        )
        .play(3, PersonalStart::Pick);
    let once = model(&once_log);
    assert_eq!(0.0, once.rejection(s(&once, 0), s(&once, 1)));
}

#[test]
fn windows_a_transition_needs_15_minutes_end_to_start_and_a_session_30() {
    let mut apart = Log::new(T0);
    for _ in 0..2 {
        apart.session().play(0, PersonalStart::Pick).play_with(
            1,
            PersonalStart::Pick,
            Play {
                gap_ms: 20 * 60_000,
                ..PLAIN
            },
        );
    }
    assert_eq!(
        0.0,
        pos(&model(&apart), 0, 1),
        "20 minutes is no transition"
    );
    let mut near = Log::new(T0);
    for _ in 0..2 {
        near.session().play(0, PersonalStart::Pick).play_with(
            1,
            PersonalStart::Pick,
            Play {
                gap_ms: 14 * 60_000,
                ..PLAIN
            },
        );
    }
    close(2.0 * 0.85, pos(&model(&near), 0, 1), TOL);
    let pairs_apart = |gap_minutes: i64| {
        let mut log = Log::new(T0);
        for _ in 0..2 {
            log.play_with(
                0,
                PersonalStart::Pick,
                Play {
                    gap_ms: gap_minutes * 60_000,
                    ..PLAIN
                },
            )
            .play(1, PersonalStart::Pick);
        }
        model(&log)
    };
    assert_eq!(0.0, strength(&pairs_apart(20), 0, 1));
    let m = pairs_apart(40);
    assert_eq!(2, m.sessions(s(&m, 0), s(&m, 1)));
}

#[test]
fn strength_eight_pick_sessions_in_a_week_make_s_1_and_seven_do_not_and_one_is_chance() {
    let picks = |n: i32| {
        let mut log = Log::new(T0);
        for k in 0..n {
            log.play(10 + k, PersonalStart::Pick)
                .play(0, PersonalStart::Pick)
                .play(1, PersonalStart::Pick);
            log.clock += 18 * 3_600_000;
        }
        model(&log)
    };
    assert_eq!(1.0, strength(&picks(8), 0, 1));
    assert!(strength(&picks(7), 0, 1) < 1.0);
    assert_eq!(0.0, strength(&picks(1), 0, 1), "one session is chance");
    assert!(strength(&picks(2), 0, 1) > 0.0);
}

#[test]
fn lift_filter_blocks_a_song_played_after_everything() {
    let mut log = Log::new(T0);
    for a in 10..50 {
        for _ in 0..3 {
            log.session()
                .play(a, PersonalStart::Pick)
                .play(1, PersonalStart::Pick);
            log.session()
                .play(a, PersonalStart::Pick)
                .play(50 + a, PersonalStart::Pick);
        }
    }
    let m = model(&log);
    assert!(
        !m.strong(s(&m, 10), s(&m, 1)),
        "popular B: lift {}",
        m.lift(s(&m, 10), s(&m, 1))
    );
    let mut own = Log::new(T0);
    for _ in 0..4 {
        own.session()
            .play(0, PersonalStart::Pick)
            .play(1, PersonalStart::Pick);
    }
    for k in 0..30 {
        own.session()
            .play(20 + k % 40, PersonalStart::Pick)
            .play(60 + (k * 7) % 40, PersonalStart::Pick);
    }
    let om = model(&own);
    assert!(
        om.strong(s(&om, 0), s(&om, 1)),
        "own follower: lift {}",
        om.lift(s(&om, 0), s(&om, 1))
    );
}

fn imported(id: &str, at: i64) -> PersonalListen {
    personal_support::listen(id, at, None, true, false, PersonalStart::Imported)
}

#[test]
fn import_only_five_sessions_in_two_weeks_reach_s_0_307() {
    let mut listens = Vec::new();
    for k in 0..5 {
        let at = T0 + k * 3 * DAY;
        listens.push(imported(&format!("t{}", 10 + k), at));
        listens.push(imported("t0", at + 200_000));
        listens.push(imported("t1", at + 400_000));
    }
    let m = PersonalModel::build(&listens, &library(), &utc_day, None);
    let a = m.song_of(&TrackId::new("t0"));
    let b = m.song_of(&TrackId::new("t1"));
    assert!(m.positive(a, b) >= 1.84, "S_dec {}", m.positive(a, b));
    assert!(m.strength(a, b) >= 0.307, "s {}", m.strength(a, b));
    assert_eq!(5, m.sessions(a, b));
}

#[test]
fn a_replayed_import_sequence_is_one_session() {
    let mut listens = Vec::new();
    for k in 0..4 {
        let at = T0 + k * DAY;
        for (j, t) in [0, 1, 2].iter().enumerate() {
            listens.push(imported(&format!("t{t}"), at + j as i64 * 200_000));
        }
    }
    let m = PersonalModel::build(&listens, &library(), &utc_day, None);
    assert_eq!(
        0.0,
        m.strength(
            m.song_of(&TrackId::new("t0")),
            m.song_of(&TrackId::new("t1"))
        ),
        "one session however often replayed"
    );
    let mut varied = Vec::new();
    for k in 0..4 {
        let at = T0 + k * DAY;
        for (j, t) in [0, 1, 2 + k].iter().enumerate() {
            varied.push(imported(&format!("t{t}"), at + j as i64 * 200_000));
        }
    }
    let v = PersonalModel::build(&varied, &library(), &utc_day, None);
    assert_eq!(
        4,
        v.sessions(
            v.song_of(&TrackId::new("t0")),
            v.song_of(&TrackId::new("t1"))
        )
    );
}

#[test]
fn the_imported_strength_from_one_anchor_is_capped_at_12() {
    let mut listens = Vec::new();
    let mut at = T0;
    for k in 0..180 {
        listens.push(imported("t0", at));
        listens.push(imported(&format!("t{}", 1 + k % 60), at + 200_000));
        at += 3_600_000;
    }
    let m = PersonalModel::build(&listens, &library_n(400, 200_000), &utc_day, None);
    let a = m.song_of(&TrackId::new("t0"));
    let total: f32 = (0..400).fold(0.0f32, |t, b| t + m.positive(a, b));
    assert!(total <= 12.1, "imported from one anchor: {total}");
    let kept: Vec<f32> = (0..400)
        .map(|b| m.positive(a, b))
        .filter(|&p| p > 0.0)
        .collect();
    assert!(
        !kept.is_empty() && kept.iter().all(|p| (p - 0.2).abs() < TOL),
        "kept links {kept:?}"
    );
}

#[test]
fn an_untouched_habit_halves_in_730_calendar_days_and_imports_age_to_the_same_reference() {
    let mut log = Log::new(T0);
    for _ in 0..2 {
        log.session()
            .play(0, PersonalStart::Pick)
            .play(1, PersonalStart::Pick);
    }
    log.clock += 730 * DAY;
    log.play(30, PersonalStart::Pick);
    close(0.85, pos(&model(&log), 0, 1), TOL);
    let mut listens = Vec::new();
    for k in 0..2 {
        listens.push(imported("t0", T0 + k * 3_600_000));
        listens.push(imported("t1", T0 + k * 3_600_000 + 200_000));
    }
    listens.push(personal_support::listen(
        "t5",
        T0 + 730 * DAY,
        Some(200_000),
        true,
        false,
        PersonalStart::Pick,
    ));
    let m = PersonalModel::build(&listens, &library(), &utc_day, None);
    close(
        0.4,
        m.positive(
            m.song_of(&TrackId::new("t0")),
            m.song_of(&TrackId::new("t1")),
        ),
        TOL,
    );
}

#[test]
fn e7_is_0_1_per_early_skip_and_at_most_0_5() {
    let mut log = Log::new(T0);
    for _ in 0..3 {
        log.session().play(0, PersonalStart::Pick).play_with(
            1,
            PersonalStart::Auto,
            Play {
                skipped_after_ms: Some(5_000),
                ..PLAIN
            },
        );
    }
    let m = model(&log);
    close(0.3, m.skip_penalty(s(&m, 1)), TOL);
    let mut many = Log::new(T0);
    for _ in 0..12 {
        many.session().play(0, PersonalStart::Pick).play_with(
            1,
            PersonalStart::Auto,
            Play {
                skipped_after_ms: Some(5_000),
                ..PLAIN
            },
        );
    }
    let mm = model(&many);
    close(0.5, mm.skip_penalty(s(&mm, 1)), TOL);
}

#[test]
fn artist_pairs_need_two_own_sessions() {
    let lib = vec![
        PersonalTrack::new("a1", "a|1", vec!["A".into()]),
        PersonalTrack::new("a2", "a|2", vec!["A".into()]),
        PersonalTrack::new("b1", "b|1", vec!["B".into()]),
        PersonalTrack::new("b2", "b|2", vec!["B".into(), "C".into()]),
    ];
    let pick = |id: &str, at: i64| {
        personal_support::listen(id, at, Some(200_000), true, false, PersonalStart::Pick)
    };
    let listens = vec![
        pick("a1", T0),
        pick("b1", T0 + 200_000),
        pick("a2", T0 + DAY),
        pick("b2", T0 + DAY + 200_000),
    ];
    let m = PersonalModel::build(&listens, &lib, &utc_day, None);
    assert!(
        m.artist_strength_of(&TrackId::new("a1"), &TrackId::new("b2")) > 0.0,
        "A -> B in two sessions"
    );
    assert_eq!(
        0.0,
        m.artist_strength_of(&TrackId::new("a1"), &TrackId::new("a2")),
        "the same artist is no artist pair"
    );
    assert_eq!(
        0.0,
        m.strength(
            m.song_of(&TrackId::new("a1")),
            m.song_of(&TrackId::new("b1"))
        ),
        "each song pair once: chance"
    );
}

#[test]
fn versions_share_their_evidence() {
    let lib = vec![
        PersonalTrack::new("a", "x|song a", vec!["x".into()]),
        PersonalTrack::new("b", "y|song b", vec!["y".into()]),
        PersonalTrack::new("b-slowed", "y|song b", vec!["y".into()]),
    ];
    let pick = |id: &str, at: i64| {
        personal_support::listen(id, at, Some(200_000), true, false, PersonalStart::Pick)
    };
    let listens = vec![
        pick("a", T0),
        pick("b", T0 + 200_000),
        pick("a", T0 + DAY),
        pick("b-slowed", T0 + DAY + 200_000),
    ];
    let m = PersonalModel::build(&listens, &lib, &utc_day, None);
    assert_eq!(
        m.song_of(&TrackId::new("b")),
        m.song_of(&TrackId::new("b-slowed"))
    );
    assert_eq!(
        2,
        m.sessions(m.song_of(&TrackId::new("a")), m.song_of(&TrackId::new("b")))
    );
}

#[test]
fn repeats_and_going_back_are_no_transition() {
    let mut log = Log::new(T0);
    for _ in 0..2 {
        log.session()
            .play(0, PersonalStart::Pick)
            .play(0, PersonalStart::Repeat)
            .play(1, PersonalStart::Pick)
            .play(0, PersonalStart::SkipPrevious);
    }
    let m = model(&log);
    assert_eq!(0.0, pos(&m, 1, 0), "going back is no transition");
    close(2.0 * 0.85, pos(&m, 0, 1), TOL);
}

#[test]
fn track_affinity_repeats_and_returns_over_two_sessions_or_more() {
    let mut once_log = Log::new(T0);
    once_log
        .play(0, PersonalStart::Pick)
        .play(0, PersonalStart::Repeat);
    let once = model(&once_log);
    assert_eq!(0.0, once.affinity(s(&once, 0)), "one session is chance");
    let mut log = Log::new(T0);
    log.session()
        .play(0, PersonalStart::Pick)
        .play(0, PersonalStart::Repeat);
    log.session()
        .play(5, PersonalStart::Pick)
        .play(0, PersonalStart::Pick)
        .play(0, PersonalStart::Pick);
    log.session()
        .play(5, PersonalStart::Pick)
        .play(0, PersonalStart::SkipPrevious);
    let m = model(&log);
    close(1.0, m.affinity(s(&m, 0)), TOL);
    let mut two = Log::new(T0);
    for _ in 0..2 {
        two.session()
            .play(0, PersonalStart::Pick)
            .play(0, PersonalStart::Repeat);
    }
    let tm = model(&two);
    close(2.0 / 3.0, tm.affinity(s(&tm, 0)), TOL);
}

#[test]
fn the_own_strength_leaves_smarts_evidence_out() {
    let mut log = Log::new(T0);
    for _ in 0..2 {
        log.session()
            .play(0, PersonalStart::Pick)
            .play(1, PersonalStart::Pick);
    }
    for _ in 0..10 {
        log.session().play(0, PersonalStart::Pick).play_with(
            1,
            PersonalStart::Auto,
            Play {
                smart: true,
                ..PLAIN
            },
        );
    }
    let m = model(&log);
    close(1.7 / 6.0, m.own_strength(s(&m, 0), s(&m, 1)), TOL);
    close((1.7 + 0.425) / 6.0, strength(&m, 0, 1), TOL);
}

#[test]
fn no_history_is_empty() {
    assert!(PersonalModel::build(&[], &library(), &utc_day, None).is_empty);
    assert!(PersonalModel::empty().is_empty);
}
