// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Windows: the zone's rule for each year, as the system gives it.

use super::{WinDate, WinYear, YearRules, Zone};
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::System::Time::{
    GetDynamicTimeZoneInformation, GetTimeZoneInformationForYear, DYNAMIC_TIME_ZONE_INFORMATION,
    TIME_ZONE_ID_INVALID, TIME_ZONE_INFORMATION,
};

/// The years read; before and after them the nearest year's rule goes on.
const FIRST_YEAR: u16 = 1970;
const LAST_YEAR: u16 = 2100;

/// The zone `dtzi` describes, or the system's zone with `None`; `None` when no year could be
/// read.
pub(super) fn zone_of(dtzi: Option<&DYNAMIC_TIME_ZONE_INFORMATION>) -> Option<Zone> {
    let pointer = dtzi.map_or(std::ptr::null(), |d| {
        d as *const DYNAMIC_TIME_ZONE_INFORMATION
    });
    let mut first_year = None;
    let mut rules = Vec::new();
    for year in FIRST_YEAR..=LAST_YEAR {
        let mut tzi = TIME_ZONE_INFORMATION::default();
        // SAFETY: `pointer` is null or points to a live DYNAMIC_TIME_ZONE_INFORMATION borrowed
        // for this call, and `tzi` is a valid place for the answer.
        let ok = unsafe { GetTimeZoneInformationForYear(year, pointer, &mut tzi) } != 0;
        if ok {
            first_year.get_or_insert(i64::from(year));
            rules.push(win_year(&tzi).rule(i64::from(year)));
        } else if let Some(last) = rules.last().cloned() {
            // A year that could not be read keeps the year before's rule.
            rules.push(last);
        }
    }
    if dtzi.is_none() && daylight_saving_turned_off() {
        for rule in &mut rules {
            rule.dst = None;
        }
    }
    Some(Zone::Years(YearRules {
        first_year: first_year?,
        rules,
    }))
}

/// Whether the user turned off "Adjust for daylight saving time automatically".
fn daylight_saving_turned_off() -> bool {
    let mut current = DYNAMIC_TIME_ZONE_INFORMATION::default();
    // SAFETY: `current` is a valid place for the answer.
    let id = unsafe { GetDynamicTimeZoneInformation(&mut current) };
    id != TIME_ZONE_ID_INVALID && current.DynamicDaylightTimeDisabled
}

fn win_year(tzi: &TIME_ZONE_INFORMATION) -> WinYear {
    WinYear {
        bias_min: tzi.Bias,
        standard: win_date(&tzi.StandardDate),
        standard_bias_min: tzi.StandardBias,
        daylight: win_date(&tzi.DaylightDate),
        daylight_bias_min: tzi.DaylightBias,
    }
}

fn win_date(t: &SYSTEMTIME) -> WinDate {
    WinDate {
        year: t.wYear,
        month: t.wMonth,
        day_of_week: t.wDayOfWeek,
        day: t.wDay,
        hour: t.wHour,
        minute: t.wMinute,
        second: t.wSecond,
    }
}

/// These run on Windows itself and do not depend on the machine's own zone: they read named
/// zones from the system's list and check them against known instants and against the system's
/// own conversion.
#[cfg(test)]
mod tests {
    use super::super::{days_from_civil, LocalZone};
    use super::*;
    use windows_sys::Win32::System::Time::{
        EnumDynamicTimeZoneInformation, SystemTimeToTzSpecificLocalTime,
        SystemTimeToTzSpecificLocalTimeEx,
    };

    const H: i64 = 3_600_000;

    fn utc(year: i64, month: u32, day: u32, hour: i64, minute: i64) -> i64 {
        (days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60) * 1000
    }

    /// The zone with this registry key name, from the system's list.
    fn named(key: &str) -> DYNAMIC_TIME_ZONE_INFORMATION {
        let wanted: Vec<u16> = key.encode_utf16().collect();
        let mut index = 0;
        loop {
            let mut d = DYNAMIC_TIME_ZONE_INFORMATION::default();
            // SAFETY: `d` is a valid place for the answer.
            let status = unsafe { EnumDynamicTimeZoneInformation(index, &mut d) };
            assert_eq!(
                status, 0,
                "no time zone named {key:?} among the {index} this system lists"
            );
            let name = &d.TimeZoneKeyName;
            let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            if name[..len] == wanted[..] {
                return d;
            }
            index += 1;
        }
    }

    fn zone(d: &DYNAMIC_TIME_ZONE_INFORMATION) -> LocalZone {
        LocalZone {
            zone: zone_of(Some(d)).expect("the system gave no year of the zone"),
            fallback: false,
        }
    }

    /// The day `days` since 1970-01-01 as (year, month, day) (Howard Hinnant's algorithm).
    fn civil_from_days(days: i64) -> (i64, u32, u32) {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        (yoe + era * 400 + i64::from(month <= 2), month, day)
    }

    fn system_time(seconds: i64) -> SYSTEMTIME {
        let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
        let in_day = seconds.rem_euclid(86_400);
        SYSTEMTIME {
            wYear: year as u16,
            wMonth: month as u16,
            wDayOfWeek: 0,
            wDay: day as u16,
            wHour: (in_day / 3600) as u16,
            wMinute: (in_day / 60 % 60) as u16,
            wSecond: (in_day % 60) as u16,
            wMilliseconds: 0,
        }
    }

    fn seconds_of(t: &SYSTEMTIME) -> i64 {
        days_from_civil(i64::from(t.wYear), u32::from(t.wMonth), u32::from(t.wDay)) * 86_400
            + i64::from(t.wHour) * 3600
            + i64::from(t.wMinute) * 60
            + i64::from(t.wSecond)
    }

    /// The offset in milliseconds Windows itself gives at `seconds`: in the zone `d`, or with
    /// `None` in the machine's zone.
    fn windows_offset_ms(d: Option<&DYNAMIC_TIME_ZONE_INFORMATION>, seconds: i64) -> i64 {
        let universal = system_time(seconds);
        let mut local = SYSTEMTIME::default();
        // SAFETY: every pointer is to a live value for the length of the call; the null zone of
        // SystemTimeToTzSpecificLocalTime means the machine's own.
        let ok = unsafe {
            match d {
                Some(d) => SystemTimeToTzSpecificLocalTimeEx(d, &universal, &mut local),
                None => SystemTimeToTzSpecificLocalTime(std::ptr::null(), &universal, &mut local),
            }
        };
        assert_ne!(ok, 0, "Windows could not convert {seconds}");
        (seconds_of(&local) - seconds) * 1000
    }

    #[test]
    fn named_zones_at_known_instants() {
        let berlin = zone(&named("W. Europe Standard Time"));
        assert_eq!(berlin.offset_ms(utc(2026, 1, 15, 12, 0)), H);
        assert_eq!(berlin.offset_ms(utc(2026, 7, 1, 12, 0)), 2 * H);
        assert_eq!(berlin.offset_ms(utc(2026, 3, 29, 0, 59)), H);
        assert_eq!(berlin.offset_ms(utc(2026, 3, 29, 1, 0)), 2 * H);
        assert_eq!(berlin.offset_ms(utc(2026, 10, 25, 0, 59)), 2 * H);
        assert_eq!(berlin.offset_ms(utc(2026, 10, 25, 1, 0)), H);
        let ny = zone(&named("Eastern Standard Time"));
        assert_eq!(ny.offset_ms(utc(2026, 3, 8, 6, 59)), -5 * H);
        assert_eq!(ny.offset_ms(utc(2026, 3, 8, 7, 0)), -4 * H);
        assert_eq!(ny.offset_ms(utc(2026, 11, 1, 5, 59)), -4 * H);
        assert_eq!(ny.offset_ms(utc(2026, 11, 1, 6, 0)), -5 * H);
        // Before 2007 the US rule was the first Sunday of April.
        assert_eq!(ny.offset_ms(utc(2006, 4, 2, 6, 59)), -5 * H);
        assert_eq!(ny.offset_ms(utc(2006, 4, 2, 7, 0)), -4 * H);
        let sydney = zone(&named("AUS Eastern Standard Time"));
        assert_eq!(sydney.offset_ms(utc(2026, 1, 10, 0, 0)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 6, 10, 0, 0)), 10 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 4, 4, 15, 59)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 4, 4, 16, 0)), 10 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 10, 3, 15, 59)), 10 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 10, 3, 16, 0)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2025, 12, 31, 12, 59)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2025, 12, 31, 13, 0)), 11 * H);
        let india = zone(&named("India Standard Time"));
        assert_eq!(
            india.offset_ms(utc(2026, 1, 15, 12, 0)),
            5 * H + 30 * 60_000
        );
        assert_eq!(india.offset_ms(utc(2026, 7, 1, 12, 0)), 5 * H + 30 * 60_000);
    }

    /// Instants from 1990 to 2040, every 37 days and 5 hours, agree with Windows' own
    /// conversion. The steps keep more than 15 hours from every New Year (checked below): there
    /// Windows may take the UTC year's rule where this code takes the local year's, which only
    /// matters in a year whose rule changed.
    #[test]
    fn named_zones_agree_with_windows_over_fifty_years() {
        let step = 37 * 86_400 + 5 * 3600;
        let start = utc(1990, 1, 2, 0, 0) / 1000;
        let end = utc(2040, 1, 1, 0, 0) / 1000;
        for key in [
            "W. Europe Standard Time",
            "Eastern Standard Time",
            "AUS Eastern Standard Time",
            "India Standard Time",
        ] {
            let d = named(key);
            let ours = zone(&d);
            let mut checked = 0;
            let mut s = start;
            while s < end {
                let (year, _, _) = civil_from_days(s.div_euclid(86_400));
                let from_new_year = [year, year + 1]
                    .iter()
                    .map(|&y| (s - days_from_civil(y, 1, 1) * 86_400).abs())
                    .min()
                    .unwrap_or(0);
                assert!(from_new_year > 15 * 3600, "{s} is too near New Year");
                assert_eq!(
                    ours.offset_ms(s * 1000),
                    windows_offset_ms(Some(&d), s),
                    "{key} at {s}"
                );
                checked += 1;
                s += step;
            }
            assert!(checked > 400, "{key}: only {checked} instants");
        }
    }

    #[test]
    fn the_system_zone_agrees_with_windows() {
        let zone = LocalZone::system();
        assert!(!zone.is_fallback());
        let now_s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        for s in [now_s, now_s - 182 * 86_400, now_s + 182 * 86_400] {
            assert_eq!(
                zone.offset_ms(s * 1000),
                windows_offset_ms(None, s),
                "at {s}"
            );
        }
    }
}
