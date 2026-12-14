// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `ListeningOverviewTest.kt`.

use std::cell::Cell;
use std::sync::Arc;

use lj_history::overview::{
    summarize, summarize_with, ArtistListening, DailyListening, ListeningOverview,
    ListeningPeriodTotals, OverviewOptions, TrackListening,
};
use lj_history::time::{utc_time_point, LocalTimePoint};
use lj_history::types::{Cancelled, ListenEvent, TrackId};

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;

/// UTC calendar, so every expectation below is a plain division.
fn utc(epoch_ms: i64) -> LocalTimePoint {
    utc_time_point(epoch_ms)
}

/// The Kotlin helper's defaults: 60 s played, completed, not skipped, no mode, no listened time.
fn event(track: &str, started_at_ms: i64) -> ListenEvent {
    ListenEvent::new(track, started_at_ms, 60_000, Some(180_000), true, false)
}

fn arcs(events: Vec<ListenEvent>) -> Vec<Arc<ListenEvent>> {
    events.into_iter().map(Arc::new).collect()
}

fn run(
    events: Vec<ListenEvent>,
    artist_of: &dyn Fn(&TrackId) -> Option<String>,
    since_ms: Option<i64>,
    now_ms: i64,
    options: &OverviewOptions<'_>,
) -> ListeningOverview {
    summarize(&arcs(events), artist_of, since_ms, now_ms, options)
}

fn no_artist(_: &TrackId) -> Option<String> {
    None
}

#[test]
fn a_skipped_start_is_not_a_play() {
    // Issue #20: a playlist started often and skipped through must not make its opener the
    // top track. Starts skipped within 30 seconds still count as listening time and as starts
    // for the completion and skip rates.
    let mut events: Vec<ListenEvent> = (0..5)
        .map(|it| ListenEvent {
            played_ms: 4_000,
            completed: false,
            skipped: true,
            listened_ms: Some(4_000),
            ..event("opener", 10 * DAY + it * HOUR)
        })
        .collect();
    events.push(event("loved", 10 * DAY + 6 * HOUR));
    events.push(event("loved", 10 * DAY + 7 * HOUR));
    let mut options = OverviewOptions::new(&utc);
    options.chart_days = 1;
    let overview = run(
        events,
        &|it| {
            Some(
                if it.as_str() == "opener" {
                    "Opener"
                } else {
                    "Loved"
                }
                .to_owned(),
            )
        },
        Some(10 * DAY),
        10 * DAY + 23 * HOUR,
        &options,
    );

    assert_eq!(2, overview.plays);
    assert_eq!(
        vec![TrackId::new("loved")],
        overview
            .top_tracks
            .iter()
            .map(|t| t.track_id.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        vec!["Loved"],
        overview
            .top_artists
            .iter()
            .map(|a| a.artist.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(1, overview.repeat_plays);
    assert_eq!(1, overview.daily_listening.len());
    assert_eq!(2, overview.daily_listening[0].plays);
    assert_eq!(0, overview.plays_by_hour[0]);
    assert_eq!(2, overview.distinct_tracks);
    assert_eq!(2f32 / 7f32, overview.completion_rate);
    assert_eq!(5f32 / 7f32, overview.skip_rate);
    assert_eq!(5 * 4_000i64 + 2 * 60_000i64, overview.played_ms);
}

#[test]
fn only_skipped_starts_leave_no_repeats_and_no_rankings() {
    let overview = run(
        vec![ListenEvent {
            completed: false,
            skipped: true,
            ..event("a", 10 * DAY)
        }],
        &|_| Some("A".to_owned()),
        None,
        10 * DAY + HOUR,
        &OverviewOptions::new(&utc),
    );

    assert_eq!(0, overview.plays);
    assert_eq!(0, overview.repeat_plays);
    assert!(overview.top_tracks.is_empty());
    assert!(overview.top_artists.is_empty());
    assert_eq!(1f32, overview.skip_rate);
}

#[test]
fn period_filter_keeps_aggregates_inside_the_window() {
    let overview = run(
        vec![
            ListenEvent {
                played_ms: 999_999,
                ..event("old", DAY)
            },
            ListenEvent {
                played_ms: 120_000,
                ..event("a", 10 * DAY + 8 * HOUR)
            },
            ListenEvent {
                played_ms: 60_000,
                ..event("a", 10 * DAY + 8 * HOUR + 1)
            },
            ListenEvent {
                skipped: true,
                completed: false,
                ..event("b", 10 * DAY + 22 * HOUR)
            },
        ],
        &|it| (it.as_str() == "a").then(|| "Artist A".to_owned()),
        Some(10 * DAY),
        10 * DAY + 23 * HOUR,
        &OverviewOptions::new(&utc),
    );

    // "b" was skipped: a start (rates, time, distinct tracks) but not a play.
    assert_eq!(2, overview.plays);
    assert_eq!(240_000, overview.played_ms);
    assert_eq!(2, overview.distinct_tracks);
    assert_eq!(2f32 / 3f32, overview.completion_rate);
    assert_eq!(1f32 / 3f32, overview.skip_rate);
    assert_eq!(2, overview.plays_by_hour[8]);
    assert_eq!(0, overview.plays_by_hour[22]);
    assert_eq!(
        vec![TrackListening {
            track_id: TrackId::new("a"),
            plays: 2,
            played_ms: 180_000
        }],
        overview.top_tracks[..1].to_vec(),
    );
    // Track "b" has no artist and cannot dilute the artist chart.
    assert_eq!(
        vec![ArtistListening {
            artist: "Artist A".to_owned(),
            plays: 2,
            played_ms: 180_000
        }],
        overview.top_artists,
    );
}

#[test]
fn streaks_judge_the_whole_log_not_the_period() {
    let overview = run(
        vec![
            event("a", 3 * DAY), // 3-day run start
            event("a", 4 * DAY),
            event("a", 5 * DAY),
            event("a", 8 * DAY),
            event("a", 9 * DAY),
        ],
        &no_artist,
        Some(9 * DAY), // window shows one day only
        9 * DAY + 5 * HOUR,
        &OverviewOptions::new(&utc),
    );

    assert_eq!(2, overview.current_streak_days);
    assert_eq!(3, overview.longest_streak_days);
}

#[test]
fn a_quiet_today_keeps_yesterdays_streak_alive() {
    let overview = run(
        vec![event("a", 6 * DAY), event("a", 7 * DAY)],
        &no_artist,
        None,
        8 * DAY + 9 * HOUR, // today has no listening yet
        &OverviewOptions::new(&utc),
    );
    assert_eq!(2, overview.current_streak_days);
}

#[test]
fn a_real_gap_ends_the_current_streak_but_not_the_record() {
    let overview = run(
        vec![event("a", DAY), event("a", 2 * DAY), event("a", 3 * DAY)],
        &no_artist,
        None,
        9 * DAY,
        &OverviewOptions::new(&utc),
    );
    assert_eq!(0, overview.current_streak_days);
    assert_eq!(3, overview.longest_streak_days);
}

#[test]
fn empty_log_yields_zeroes_without_dividing_by_them() {
    let overview = run(
        Vec::new(),
        &no_artist,
        None,
        5 * DAY,
        &OverviewOptions::new(&utc),
    );
    assert_eq!(0, overview.plays);
    assert_eq!(0f32, overview.completion_rate);
    assert_eq!(0f32, overview.skip_rate);
    assert_eq!(0, overview.current_streak_days);
    assert_eq!(0, overview.longest_streak_days);
    assert_eq!(vec![0; 24], overview.plays_by_hour);
    assert_eq!(0, overview.active_days);
    assert_eq!(0, overview.distinct_artists);
    assert_eq!(0, overview.new_tracks);
    assert_eq!(0, overview.repeat_plays);
    assert_eq!(0, overview.library_tracks_heard);
    assert_eq!(0, overview.smart_plays);
    assert_eq!(None, overview.previous_period);
    assert_eq!(30, overview.daily_listening.len());
    assert!(overview
        .daily_listening
        .iter()
        .all(|it| it.plays == 0 && it.played_ms == 0));
}

#[test]
fn future_clock_skew_does_not_count_or_break_the_current_streak() {
    let overview = run(
        vec![event("today", 8 * DAY), event("future", 20 * DAY)],
        &no_artist,
        None,
        8 * DAY + HOUR,
        &OverviewOptions::new(&utc),
    );

    assert_eq!(1, overview.plays);
    assert_eq!(1, overview.current_streak_days);
    assert_eq!(1, overview.longest_streak_days);
}

#[test]
fn played_durations_saturate_instead_of_overflowing() {
    let overview = run(
        vec![
            ListenEvent {
                played_ms: i64::MAX,
                ..event("a", DAY)
            },
            ListenEvent {
                played_ms: 1,
                ..event("a", DAY + 1)
            },
        ],
        &|_| Some("Artist".to_owned()),
        None,
        2 * DAY,
        &OverviewOptions::new(&utc),
    );

    assert_eq!(i64::MAX, overview.played_ms);
    assert_eq!(1, overview.top_tracks.len());
    assert_eq!(i64::MAX, overview.top_tracks[0].played_ms);
    assert_eq!(1, overview.top_artists.len());
    assert_eq!(i64::MAX, overview.top_artists[0].played_ms);
    let day_one: Vec<&DailyListening> = overview
        .daily_listening
        .iter()
        .filter(|it| it.epoch_day == 1)
        .collect();
    assert_eq!(1, day_one.len());
    assert_eq!(i64::MAX, day_one[0].played_ms);
}

#[test]
fn top_track_limit_is_applied_after_unavailable_tracks_are_excluded() {
    let events: Vec<ListenEvent> = (0..=10)
        .flat_map(|index| (0..20 - index).map(move |it| event(&format!("track-{index}"), DAY + it)))
        .collect();
    let mut options = OverviewOptions::new(&utc);
    options.include_track = &|it| it.as_str() == "track-10";
    let overview = run(events, &no_artist, None, 2 * DAY, &options);

    assert_eq!(
        vec![TrackId::new("track-10")],
        overview
            .top_tracks
            .iter()
            .map(|t| t.track_id.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn calendar_conversion_runs_once_per_event_plus_the_current_clock() {
    let events: Vec<ListenEvent> = (0..50).map(|index| event("a", DAY + index)).collect();
    let count = events.len();
    let conversions = Cell::new(0usize);
    let counting = |timestamp: i64| {
        conversions.set(conversions.get() + 1);
        utc(timestamp)
    };

    run(
        events,
        &no_artist,
        Some(DAY + 25),
        2 * DAY,
        &OverviewOptions::new(&counting),
    );

    assert_eq!(count + 1, conversions.get());
}

#[test]
fn discovery_variety_and_smart_listening_describe_the_selected_period() {
    let mut options = OverviewOptions::new(&utc);
    options.include_track = &|it| it.as_str() == "familiar" || it.as_str() == "new";
    let overview = run(
        vec![
            event("familiar", DAY),
            event("familiar", 10 * DAY).with_shuffle_mode("SMART"),
            event("familiar", 10 * DAY + HOUR).with_shuffle_mode("ON"),
            event("new", 11 * DAY).with_shuffle_mode("SMART"),
            event("removed", 11 * DAY + HOUR),
            event("unknown", 11 * DAY + 2 * HOUR),
        ],
        &|it| {
            Some(
                match it.as_str() {
                    "familiar" | "new" => "Shared artist",
                    "removed" => "Former artist",
                    _ => "  ",
                }
                .to_owned(),
            )
        },
        Some(10 * DAY),
        12 * DAY,
        &options,
    );

    assert_eq!(5, overview.plays);
    assert_eq!(4, overview.distinct_tracks);
    assert_eq!(2, overview.active_days);
    assert_eq!(2, overview.distinct_artists);
    assert_eq!(3, overview.new_tracks);
    assert_eq!(1, overview.repeat_plays);
    assert_eq!(2, overview.smart_plays);
    assert_eq!(2, overview.library_tracks_heard);
    assert_eq!(
        vec!["familiar", "new"],
        overview
            .top_tracks
            .iter()
            .map(|t| t.track_id.as_str())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        vec![ArtistListening {
            artist: "Shared artist".to_owned(),
            plays: 3,
            played_ms: 180_000
        }],
        overview.top_artists,
    );
}

#[test]
fn new_tracks_use_the_first_recorded_listen_regardless_of_log_order() {
    let overview = run(
        vec![
            event("familiar", 10 * DAY),
            event("new", 10 * DAY + HOUR),
            event("new", 10 * DAY + 2 * HOUR),
            event("familiar", DAY),
            event("new", -1),
            event("future", 30 * DAY),
        ],
        &no_artist,
        Some(10 * DAY),
        11 * DAY,
        &OverviewOptions::new(&utc),
    );

    assert_eq!(3, overview.plays);
    assert_eq!(1, overview.new_tracks);
    assert_eq!(1, overview.repeat_plays);
}

#[test]
fn previous_window_has_equal_duration_and_does_not_double_count_its_end() {
    let overview = run(
        vec![
            event("too-old", 3 * DAY - 1),
            event("previous-start", 3 * DAY).with_listened_ms(20_000),
            event("previous-end", 10 * DAY - 1).with_listened_ms(30_000),
            event("current-start", 10 * DAY).with_listened_ms(40_000),
            event("now", 17 * DAY).with_listened_ms(50_000),
            event("future", 17 * DAY + 1),
        ],
        &no_artist,
        Some(10 * DAY),
        17 * DAY,
        &OverviewOptions::new(&utc),
    );

    assert_eq!(
        Some(ListeningPeriodTotals {
            plays: 2,
            played_ms: 50_000
        }),
        overview.previous_period
    );
    assert_eq!(2, overview.plays);
    assert_eq!(90_000, overview.played_ms);
    assert_eq!(
        90_000i64,
        overview
            .daily_listening
            .iter()
            .map(|it| it.played_ms)
            .sum::<i64>()
    );
    assert_eq!(
        90_000i64,
        overview
            .top_tracks
            .iter()
            .map(|it| it.played_ms)
            .sum::<i64>()
    );
}

#[test]
fn long_clock_and_pre_epoch_comparison_bounds_cannot_overflow() {
    let since = i64::MAX / 2;
    let overview = run(
        vec![
            event("negative", -1),
            ListenEvent {
                played_ms: i64::MAX,
                ..event("epoch", 0)
            },
            ListenEvent {
                played_ms: 1,
                ..event("previous", since - 1)
            },
            event("current", since),
            event("now", i64::MAX),
        ],
        &no_artist,
        Some(since),
        i64::MAX,
        &OverviewOptions::new(&utc),
    );

    assert_eq!(
        Some(ListeningPeriodTotals {
            plays: 2,
            played_ms: i64::MAX
        }),
        overview.previous_period
    );
    assert_eq!(2, overview.plays);
    assert_eq!(30, overview.daily_listening.len());
    assert_eq!(1, overview.daily_listening.last().unwrap().plays);
}

#[test]
fn future_period_starts_and_negative_current_clocks_yield_empty_totals() {
    let events = vec![event("a", 0), event("b", DAY)];
    for (since, now) in [(2 * DAY, DAY), (0i64, -1i64)] {
        let overview = run(
            events.clone(),
            &no_artist,
            Some(since),
            now,
            &OverviewOptions::new(&utc),
        );

        assert_eq!(0, overview.plays);
        assert_eq!(0, overview.new_tracks);
        assert_eq!(
            Some(ListeningPeriodTotals {
                plays: 0,
                played_ms: 0
            }),
            overview.previous_period
        );
    }
}

#[test]
fn calendar_chart_is_zero_filled_and_distinct_from_rolling_period_totals() {
    let mut options = OverviewOptions::new(&utc);
    options.chart_days = 7;
    let overview = run(
        vec![
            event("partial-first-day", 10 * DAY + 12 * HOUR),
            event("chart-start", 11 * DAY),
            event("today", 17 * DAY),
        ],
        &no_artist,
        Some(10 * DAY + 12 * HOUR),
        17 * DAY + 12 * HOUR,
        &options,
    );

    assert_eq!(3, overview.plays);
    assert_eq!(3, overview.active_days);
    assert_eq!(
        (11i64..=17).collect::<Vec<_>>(),
        overview
            .daily_listening
            .iter()
            .map(|it| it.epoch_day)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        vec![1, 0, 0, 0, 0, 0, 1],
        overview
            .daily_listening
            .iter()
            .map(|it| it.plays)
            .collect::<Vec<_>>()
    );
    assert_eq!(
        vec![60_000i64, 0, 0, 0, 0, 0, 60_000],
        overview
            .daily_listening
            .iter()
            .map(|it| it.played_ms)
            .collect::<Vec<_>>()
    );
}

#[test]
fn daily_chart_uses_local_dates_and_clips_plays_before_the_period_boundary() {
    let shifted = |it: i64| utc(it.wrapping_add(2 * HOUR));
    let mut options = OverviewOptions::new(&shifted);
    options.chart_days = 2;
    let overview = run(
        vec![
            event("before-period", 20 * DAY + 20 * HOUR),
            event("before-midnight", 20 * DAY + 21 * HOUR),
            event("after-midnight", 20 * DAY + 23 * HOUR),
        ],
        &no_artist,
        Some(20 * DAY + 21 * HOUR),
        20 * DAY + 23 * HOUR,
        &options,
    );

    assert_eq!(
        vec![
            DailyListening {
                epoch_day: 20,
                plays: 1,
                played_ms: 60_000
            },
            DailyListening {
                epoch_day: 21,
                plays: 1,
                played_ms: 60_000
            },
        ],
        overview.daily_listening,
    );
    assert_eq!(2, overview.active_days);
    assert_eq!(1, overview.plays_by_hour[23]);
    assert_eq!(1, overview.plays_by_hour[1]);
}

#[test]
fn all_time_charts_stay_bounded_and_do_not_discard_historical_totals() {
    let events = vec![event("old", DAY), event("today", 100 * DAY)];
    for (requested_days, expected_days) in [(i32::MAX, 60usize), (i32::MIN, 1usize)] {
        let mut options = OverviewOptions::new(&utc);
        options.chart_days = requested_days;
        let overview = run(events.clone(), &no_artist, None, 100 * DAY, &options);

        assert_eq!(2, overview.plays);
        assert_eq!(2, overview.new_tracks);
        assert_eq!(expected_days, overview.daily_listening.len());
        assert_eq!(
            1,
            overview
                .daily_listening
                .iter()
                .map(|it| it.plays)
                .sum::<i32>()
        );
        assert_eq!(100, overview.daily_listening.last().unwrap().epoch_day);
        assert_eq!(None, overview.previous_period);
    }
}

#[test]
fn contradictory_outcomes_and_negative_durations_cannot_inflate_the_breakdown() {
    let overview = run(
        vec![
            ListenEvent {
                completed: true,
                skipped: true,
                ..event("completed", DAY).with_listened_ms(-1)
            },
            ListenEvent {
                completed: false,
                skipped: true,
                played_ms: -1,
                ..event("skipped", DAY)
            },
            ListenEvent {
                completed: false,
                skipped: false,
                ..event("partial", DAY).with_listened_ms(10_000)
            },
        ],
        &|_| Some("Artist".to_owned()),
        None,
        DAY,
        &OverviewOptions::new(&utc),
    );

    assert_eq!(1f32 / 3f32, overview.completion_rate);
    assert_eq!(1f32 / 3f32, overview.skip_rate);
    assert!(overview.completion_rate + overview.skip_rate <= 1f32);
    assert_eq!(10_000, overview.played_ms);
    assert_eq!(1, overview.top_artists.len());
    assert_eq!(10_000, overview.top_artists[0].played_ms);
    assert_eq!(10_000, overview.daily_listening.last().unwrap().played_ms);
}

#[test]
fn rejected_events_still_allow_long_history_work_to_be_cancelled() {
    let mut checks = 0;
    let events = arcs(
        (0..10_000)
            .map(|_| event("future", 2 * DAY))
            .collect::<Vec<_>>(),
    );

    let result = summarize_with(
        &events,
        &no_artist,
        None,
        DAY,
        &OverviewOptions::new(&utc),
        &mut || {
            checks += 1;
            if checks == 3 {
                Err(Cancelled)
            } else {
                Ok(())
            }
        },
    );
    assert!(matches!(result, Err(Cancelled)));

    assert_eq!(3, checks);
}
