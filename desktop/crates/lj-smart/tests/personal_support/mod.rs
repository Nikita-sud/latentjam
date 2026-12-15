// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Shared helpers of the personal-layer tests: Kotlin's seeded `Random` calls the Kotlin tests
//! make, a listen builder with the Kotlin constructor's defaults, and an exact Europe/Berlin zone.

#![allow(dead_code)]

use lj_history::types::{PickSurface, TrackId};
use lj_smart::personal::{PersonalListen, PersonalStart};

pub const DAY: i64 = 86_400_000;
pub const HOUR: i64 = 3_600_000;

/// `PersonalStart.entries`.
pub const STARTS: [PersonalStart; 8] = [
    PersonalStart::Pick,
    PersonalStart::Queued,
    PersonalStart::Auto,
    PersonalStart::SkipNext,
    PersonalStart::SkipPrevious,
    PersonalStart::Repeat,
    PersonalStart::Imported,
    PersonalStart::Unknown,
];

/// `PersonalSurface.entries`.
pub const SURFACES: [PickSurface; 5] = PickSurface::ALL;

/// `PersonalListen(trackId, startedAtMs, listenedMs, completed, skipped, start)` with the Kotlin
/// defaults for the rest.
pub fn listen(
    id: &str,
    at: i64,
    listened_ms: Option<i64>,
    completed: bool,
    skipped: bool,
    start: PersonalStart,
) -> PersonalListen {
    PersonalListen {
        track_id: TrackId::new(id),
        started_at_ms: at,
        listened_ms,
        completed,
        skipped,
        start,
        surface: None,
        smart_sourced: false,
        for_you: false,
        album_parent: false,
        shuffle_off: false,
        played_ms: 0,
        personal_changed: false,
    }
}

/// `sortedBy { it.startedAtMs }` (stable).
pub fn sorted(mut listens: Vec<PersonalListen>) -> Vec<PersonalListen> {
    listens.sort_by_key(|l| l.started_at_ms);
    listens
}

/// Kotlin's `Float.pow` as the Kotlin clock test defines it: `exp(x * ln(this))` through double.
pub fn kotlin_test_pow_f32(base: f32, x: f32) -> f32 {
    let ln = (f64::from(base)).ln() as f32;
    (f64::from(x * ln)).exp() as f32
}

/// Kotlin's `Double.pow` as the Kotlin clock test defines it.
pub fn kotlin_test_pow_f64(base: f64, x: f64) -> f64 {
    (x * base.ln()).exp()
}

/// `kotlin.math.pow` on doubles (`Math.pow`, fdlibm on the JVM the goldens ran on).
pub fn pow(base: f64, x: f64) -> f64 {
    lj_smart::kt::fdlibm::java_pow(base, x)
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The year of an instant in UTC.
fn utc_year(ms: i64) -> i64 {
    let days = ms.div_euclid(DAY);
    // civil_from_days, year only.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400;
    if m <= 2 {
        y + 1
    } else {
        y
    }
}

/// The last Sunday of [month] in [year], as days since the epoch.
fn last_sunday(year: i64, month: i64) -> i64 {
    let next_first = if month == 12 {
        days_from_civil(year + 1, 1, 1)
    } else {
        days_from_civil(year, month + 1, 1)
    };
    let last = next_first - 1;
    // 1970-01-01 was a Thursday: weekday 0 = Sunday is (days + 4) mod 7.
    let weekday = (last + 4).rem_euclid(7);
    last - weekday
}

/// Europe/Berlin since 1996: CET (UTC+1), CEST (UTC+2) from the last Sunday of March 01:00 UTC to
/// the last Sunday of October 01:00 UTC. The EU rule the JVM's zone data gives for these years.
pub fn berlin_offset_ms(ms: i64) -> i64 {
    let year = utc_year(ms);
    let summer_start = last_sunday(year, 3) * DAY + HOUR;
    let summer_end = last_sunday(year, 10) * DAY + HOUR;
    if ms >= summer_start && ms < summer_end {
        2 * HOUR
    } else {
        HOUR
    }
}

/// The local calendar day in Europe/Berlin (`localTimePoint(ms).epochDay` on a Berlin device).
pub fn berlin_day(ms: i64) -> i64 {
    (ms + berlin_offset_ms(ms)).div_euclid(DAY)
}

#[test]
fn berlin_switches_at_one_utc_on_the_last_sundays() {
    // 2025-03-30 01:00 UTC: CET → CEST. 2025-10-26 01:00 UTC: CEST → CET.
    let spring = days_from_civil(2025, 3, 30) * DAY + HOUR;
    assert_eq!(berlin_offset_ms(spring - 1), HOUR);
    assert_eq!(berlin_offset_ms(spring), 2 * HOUR);
    let autumn = days_from_civil(2025, 10, 26) * DAY + HOUR;
    assert_eq!(berlin_offset_ms(autumn - 1), 2 * HOUR);
    assert_eq!(berlin_offset_ms(autumn), HOUR);
    // 2026-12-15T12:00:00Z (the golden's clock without history) is winter time.
    assert_eq!(berlin_offset_ms(1_797_336_000_000), HOUR);
    assert_eq!(utc_year(1_797_336_000_000), 2026);
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    // 23:30 UTC on a winter day is the next local day.
    assert_eq!(berlin_day(DAY * 10 + 23 * HOUR + 30 * 60_000), 11);
}
