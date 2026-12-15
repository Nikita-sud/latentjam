// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `MidnightDstStreakTest.kt`: daily streaks through the local-time mapping in zones whose
//! clocks change at midnight, a local day of 23 hours without a 00:00 and one of 25 hours whose
//! last hour comes twice.
//!
//! The Kotlin test sets the JVM's default zone; Rust has no time-zone database, so each zone is
//! its offsets around the dates, from the IANA tz database (checked against it when written), and
//! goes in as the `LocalOffset` the app injects. Local dates and times become instants as
//! `java.time` makes them: a skipped midnight starts the day at the first instant after the gap
//! (`atStartOfDay`), and 23:59 of a repeated hour takes the later offset
//! (`withLaterOffsetAtOverlap`).

use std::collections::HashMap;
use std::sync::Arc;

use lj_history::insights::{habits, InsightsOptions};
use lj_history::normalization::normalize;
use lj_history::time::{LocalOffset, LocalTimePoint};
use lj_history::types::{ListenEvent, TrackDescriptor, TrackId};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// A zone's offset before the first change, then each change as (UTC instant in ms, new offset).
struct Zone {
    name: &'static str,
    initial: i64,
    changes: &'static [(i64, i64)],
}

impl LocalOffset for Zone {
    fn offset_ms(&self, epoch_ms: i64) -> i64 {
        self.changes
            .iter()
            .take_while(|(at, _)| *at <= epoch_ms)
            .last()
            .map_or(self.initial, |(_, offset)| *offset)
    }
}

impl Zone {
    fn offsets(&self) -> Vec<i64> {
        let mut all = vec![self.initial];
        all.extend(self.changes.iter().map(|(_, offset)| *offset));
        all.sort_unstable();
        all.dedup();
        all
    }

    /// The instants whose local time is [local_ms] (none in a gap, two in an overlap).
    fn instants_of(&self, local_ms: i64) -> Vec<i64> {
        let mut found: Vec<i64> = self
            .offsets()
            .into_iter()
            .map(|offset| local_ms - offset)
            .filter(|&at| self.offset_ms(at) == local_ms - at)
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// `date.atStartOfDay(zone)`: the earliest instant of the day; after a skipped midnight, the
    /// first instant after the gap (the gap's length later, with the offset before it).
    fn start_of_day(&self, epoch_day: i64) -> i64 {
        let local = epoch_day * DAY;
        match self.instants_of(local).first() {
            Some(&at) => at,
            None => {
                // Read with the larger offset, the instant falls before the change.
                let before = self.offset_ms(local - self.offsets().last().unwrap());
                let at = local - before;
                assert!(
                    self.offset_ms(at) != before,
                    "{}: no gap at {local}",
                    self.name
                );
                at
            }
        }
    }

    /// `date.atTime(h, m, s).atZone(zone).withLaterOffsetAtOverlap()` for a time no change skips.
    fn later_instant_at(&self, epoch_day: i64, time_ms: i64) -> i64 {
        *self
            .instants_of(epoch_day * DAY + time_ms)
            .last()
            .unwrap_or_else(|| panic!("{}: the time falls in a gap", self.name))
    }
}

const SAO_PAULO: Zone = Zone {
    name: "America/Sao_Paulo",
    initial: -3 * HOUR,
    // 2018-11-04 00:00 -> 01:00; 2019-02-17 00:00 -> 2019-02-16 23:00.
    changes: &[
        (1_541_300_400_000, -2 * HOUR),
        (1_550_368_800_000, -3 * HOUR),
    ],
};

const BEIRUT: Zone = Zone {
    name: "Asia/Beirut",
    initial: 2 * HOUR,
    // 2019-03-31 00:00 -> 01:00; 2019-10-27 00:00 -> 2019-10-26 23:00.
    changes: &[(1_553_983_200_000, 3 * HOUR), (1_572_123_600_000, 2 * HOUR)],
};

const HAVANA: Zone = Zone {
    name: "America/Havana",
    initial: -5 * HOUR,
    // 2019-03-10 00:00 -> 01:00.
    changes: &[(1_552_194_000_000, -4 * HOUR)],
};

/// Days since 1970-01-01 of a proleptic Gregorian date (`LocalDate.toEpochDay`).
fn epoch_day(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let year_of_era = y - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[test]
fn the_zones_match_the_dates_the_kotlin_test_names() {
    // The first instant of each odd day lands on the hour java.time gives it.
    let midnight_skipped = |zone: &Zone, day: i64| {
        let at = zone.start_of_day(day);
        assert_eq!(
            LocalTimePoint {
                epoch_day: day,
                hour_of_day: 1
            },
            zone.time_point(at),
            "{}",
            zone.name
        );
    };
    midnight_skipped(&SAO_PAULO, epoch_day(2018, 11, 4));
    midnight_skipped(&BEIRUT, epoch_day(2019, 3, 31));
    midnight_skipped(&HAVANA, epoch_day(2019, 3, 10));
    // A repeated 23:00 hour: 23:59 comes twice, an hour apart.
    for (zone, day) in [
        (&SAO_PAULO, epoch_day(2019, 2, 16)),
        (&BEIRUT, epoch_day(2019, 10, 26)),
    ] {
        let both = zone.instants_of(day * DAY + 23 * HOUR + 59 * MINUTE);
        assert_eq!(2, both.len(), "{}", zone.name);
        assert_eq!(HOUR, both[1] - both[0], "{}", zone.name);
    }
}

#[test]
fn a_streak_runs_through_days_whose_midnight_is_skipped_or_repeated() {
    let cases = [
        (&SAO_PAULO, epoch_day(2018, 11, 4)),
        (&SAO_PAULO, epoch_day(2019, 2, 16)),
        (&BEIRUT, epoch_day(2019, 3, 31)),
        (&BEIRUT, epoch_day(2019, 10, 26)),
        (&HAVANA, epoch_day(2019, 3, 10)),
    ];
    for (zone, odd) in cases {
        let days: Vec<i64> = (-2..=2).map(|d| odd + d).collect();
        let starts: Vec<i64> = days
            .iter()
            .flat_map(|&day| {
                [
                    zone.start_of_day(day),
                    zone.later_instant_at(day, 23 * HOUR + 59 * MINUTE),
                ]
            })
            .collect();
        // Every listen lands on its own local date, one day after the last.
        let epoch_days: Vec<i64> = starts
            .iter()
            .map(|&at| zone.time_point(at).epoch_day)
            .collect();
        let expected: Vec<i64> = days.iter().flat_map(|&day| [day, day]).collect();
        assert_eq!(expected, epoch_days, "{} around {odd}", zone.name);

        let events: Vec<Arc<ListenEvent>> = starts
            .iter()
            .enumerate()
            .map(|(i, &at)| {
                Arc::new(
                    ListenEvent::new(
                        format!("t{i}").as_str(),
                        at,
                        180_000,
                        Some(200_000),
                        true,
                        false,
                    )
                    .with_listened_ms(180_000),
                )
            })
            .collect();
        let catalog: HashMap<TrackId, TrackDescriptor> = (0..events.len())
            .map(|i| {
                let id = format!("t{i}");
                let mut track = TrackDescriptor::new(id.as_str()).with_artist("A");
                track.title = Some(id.clone());
                (TrackId::new(id), track)
            })
            .collect();
        let now = zone.later_instant_at(days[4], 23 * HOUR + 59 * MINUTE + 30_000);
        let time_point_of = |at: i64| zone.time_point(at);
        let result = habits(
            &normalize(&events, now),
            &catalog,
            100,
            now,
            &InsightsOptions::new(&time_point_of),
        );
        assert_eq!(5, result.current_streak_days, "{} around {odd}", zone.name);
        assert_eq!(5, result.longest_streak_days, "{} around {odd}", zone.name);
    }
}
