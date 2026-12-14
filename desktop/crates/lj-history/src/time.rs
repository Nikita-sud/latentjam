// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Local calendar day and hour of an instant (`LocalTimePoint`, `localTimePoint`).
//!
//! Rust's standard library has no time-zone database, so the zone is injected: a [LocalOffset]
//! gives the zone's offset from UTC at an instant (daylight saving included), and
//! [local_time_point] does the rest with the same arithmetic as both phone platforms
//! (`History.android.kt` / `History.ios.kt`: `local = epochMs + offset(epochMs)`, then a floor
//! division by the day and the hour of the remainder).

/// Local-time calendar coordinates of one instant, for clocks and streaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LocalTimePoint {
    /// Days since 1970-01-01 in local time.
    pub epoch_day: i64,
    /// 0..=23.
    pub hour_of_day: i32,
}

const DAY_MS: i64 = 86_400_000;
const HOUR_MS: i64 = 3_600_000;

impl LocalTimePoint {
    /// The point of [epoch_ms] in a zone [offset_ms] ahead of UTC at that instant.
    pub fn at(epoch_ms: i64, offset_ms: i64) -> Self {
        // Kotlin's Long addition wraps; only absurd instants near the ends of the range can.
        let local = epoch_ms.wrapping_add(offset_ms);
        LocalTimePoint {
            epoch_day: local.div_euclid(DAY_MS),
            hour_of_day: (local.rem_euclid(DAY_MS) / HOUR_MS) as i32,
        }
    }
}

/// The local zone: its offset from UTC, in milliseconds, at an instant. Android's
/// `TimeZone.getOffset(epochMs)` and iOS's `secondsFromGMTForDate` are both this function.
pub trait LocalOffset: Send + Sync {
    fn offset_ms(&self, epoch_ms: i64) -> i64;

    /// `localTimePoint(epochMs)` in this zone.
    fn time_point(&self, epoch_ms: i64) -> LocalTimePoint {
        LocalTimePoint::at(epoch_ms, self.offset_ms(epoch_ms))
    }
}

/// A zone with one offset all year (UTC, or a zone without daylight saving).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FixedOffset(pub i64);

impl LocalOffset for FixedOffset {
    fn offset_ms(&self, _epoch_ms: i64) -> i64 {
        self.0
    }
}

impl<F: Fn(i64) -> i64 + Send + Sync> LocalOffset for F {
    fn offset_ms(&self, epoch_ms: i64) -> i64 {
        self(epoch_ms)
    }
}

/// The point in UTC: what the Kotlin tests pass as `utc`.
pub fn utc_time_point(epoch_ms: i64) -> LocalTimePoint {
    LocalTimePoint::at(epoch_ms, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_floor_and_hours_wrap_like_kotlin() {
        assert_eq!(
            utc_time_point(0),
            LocalTimePoint {
                epoch_day: 0,
                hour_of_day: 0
            }
        );
        assert_eq!(
            utc_time_point(-1),
            LocalTimePoint {
                epoch_day: -1,
                hour_of_day: 23
            }
        );
        assert_eq!(
            utc_time_point(86_399_999),
            LocalTimePoint {
                epoch_day: 0,
                hour_of_day: 23
            }
        );
        // Two hours ahead: 23:00 UTC is 01:00 the next local day.
        assert_eq!(
            FixedOffset(2 * HOUR_MS).time_point(23 * HOUR_MS),
            LocalTimePoint {
                epoch_day: 1,
                hour_of_day: 1
            }
        );
        // A zone given as a function of the instant, as a daylight-saving zone is.
        let summer = |ms: i64| if ms >= 10 * DAY_MS { HOUR_MS } else { 0 };
        assert_eq!(summer.time_point(10 * DAY_MS + 23 * HOUR_MS).epoch_day, 11);
        assert_eq!(summer.time_point(9 * DAY_MS + 23 * HOUR_MS).epoch_day, 9);
        // Wrapping instead of overflowing at the ends of the range.
        assert_eq!(
            LocalTimePoint::at(i64::MAX, 1).epoch_day,
            i64::MIN.div_euclid(DAY_MS)
        );
    }
}
