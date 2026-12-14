// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The local time zone's offset from UTC at any instant, with the standard library only.
//!
//! The standard library has no time-zone database. Unix systems keep the zone in a TZif file
//! (RFC 8536): `/etc/localtime`, or the zone the `TZ` variable names; `TZ` may also hold a POSIX
//! rule (`CET-1CEST,M3.5.0,M10.5.0/3`). Both are read here: the file's transitions, then the rule
//! in its footer for instants after the last one. Windows keeps its zone in the registry; there the
//! system gives the zone's rule for each year (daylight saving included), which is read for every
//! year from 1970 to 2100. Wherever nothing readable is found the zone is UTC and
//! [`LocalZone::is_fallback`] says so.

#[cfg(windows)]
#[path = "local_offset_windows.rs"]
mod windows;

/// The local zone, read once.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalZone {
    zone: Zone,
    fallback: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Zone {
    Utc,
    Rule(PosixRule),
    File(TzFile),
    /// One rule per year (Windows).
    #[cfg(any(windows, test))]
    Years(YearRules),
}

impl LocalZone {
    /// The zone of this machine (see the module notes).
    pub fn system() -> LocalZone {
        match system_zone() {
            Some(zone) => LocalZone {
                zone,
                fallback: false,
            },
            None => LocalZone::utc_fallback(),
        }
    }

    /// UTC, marked as the fallback for a zone that could not be read.
    pub fn utc_fallback() -> LocalZone {
        LocalZone {
            zone: Zone::Utc,
            fallback: true,
        }
    }

    /// A zone from a POSIX `TZ` rule such as `EST5EDT,M3.2.0,M11.1.0`; `None` when it does not
    /// parse.
    pub fn from_posix_rule(rule: &str) -> Option<LocalZone> {
        Some(LocalZone {
            zone: Zone::Rule(PosixRule::parse(rule)?),
            fallback: false,
        })
    }

    /// A zone from the bytes of a TZif file; `None` when they do not parse.
    pub fn from_tzif(bytes: &[u8]) -> Option<LocalZone> {
        Some(LocalZone {
            zone: Zone::File(TzFile::parse(bytes)?),
            fallback: false,
        })
    }

    /// Whether this is UTC only because the real zone could not be read.
    pub fn is_fallback(&self) -> bool {
        self.fallback
    }

    /// The zone's offset from UTC, in milliseconds, at `epoch_ms` (daylight saving included).
    pub fn offset_ms(&self, epoch_ms: i64) -> i64 {
        let seconds = epoch_ms.div_euclid(1000);
        i64::from(match &self.zone {
            Zone::Utc => 0,
            Zone::Rule(rule) => rule.offset_at(seconds),
            Zone::File(file) => file.offset_at(seconds),
            #[cfg(any(windows, test))]
            Zone::Years(years) => years.offset_at(seconds),
        }) * 1000
    }
}

#[cfg(unix)]
fn system_zone() -> Option<Zone> {
    if let Some(tz) = std::env::var_os("TZ") {
        let tz = tz.to_string_lossy().into_owned();
        if tz.is_empty() {
            return Some(Zone::Utc);
        }
        let name = tz.strip_prefix(':').unwrap_or(&tz);
        if let Some(file) = zone_file(name) {
            return Some(Zone::File(file));
        }
        return PosixRule::parse(name).map(Zone::Rule);
    }
    let bytes = std::fs::read("/etc/localtime").ok()?;
    TzFile::parse(&bytes).map(Zone::File)
}

#[cfg(windows)]
fn system_zone() -> Option<Zone> {
    windows::zone_of(None)
}

#[cfg(not(any(unix, windows)))]
fn system_zone() -> Option<Zone> {
    None
}

/// The TZif file a zone name (`Europe/Berlin`) or path names.
#[cfg(unix)]
fn zone_file(name: &str) -> Option<TzFile> {
    use std::path::Path;
    let path = Path::new(name);
    let candidates: Vec<std::path::PathBuf> = if path.is_absolute() {
        vec![path.to_path_buf()]
    } else if name.contains("..") {
        Vec::new()
    } else {
        [
            "/usr/share/zoneinfo",
            "/var/db/timezone/zoneinfo",
            "/usr/lib/zoneinfo",
        ]
        .iter()
        .map(|dir| Path::new(dir).join(name))
        .collect()
    };
    candidates
        .iter()
        .find_map(|p| std::fs::read(p).ok().and_then(|b| TzFile::parse(&b)))
}

/// A TZif file: transition instants, the offset each one switches to, and the footer rule.
#[derive(Clone, Debug, PartialEq)]
struct TzFile {
    transitions: Vec<(i64, i32)>,
    /// The offset before the first transition (the first time type).
    initial: i32,
    footer: Option<PosixRule>,
}

impl TzFile {
    fn parse(bytes: &[u8]) -> Option<TzFile> {
        let header = Header::read(bytes)?;
        let (header, body, wide) = if header.version >= b'2' {
            let skip = 44 + header.body_len(4);
            let second = Header::read(bytes.get(skip..)?)?;
            (second, bytes.get(skip + 44..)?, true)
        } else {
            (header, bytes.get(44..)?, false)
        };
        let time_len = if wide { 8 } else { 4 };
        let mut at = 0usize;
        let mut times = Vec::with_capacity(header.timecnt);
        for _ in 0..header.timecnt {
            let raw = body.get(at..at + time_len)?;
            times.push(if wide {
                i64::from_be_bytes(raw.try_into().ok()?)
            } else {
                i64::from(i32::from_be_bytes(raw.try_into().ok()?))
            });
            at += time_len;
        }
        let indices = body.get(at..at + header.timecnt)?.to_vec();
        at += header.timecnt;
        let mut offsets = Vec::with_capacity(header.typecnt);
        for _ in 0..header.typecnt {
            let raw = body.get(at..at + 6)?;
            offsets.push(i32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]));
            at += 6;
        }
        if offsets.is_empty() {
            return None;
        }
        let mut transitions = Vec::with_capacity(times.len());
        for (time, index) in times.into_iter().zip(indices) {
            transitions.push((time, *offsets.get(usize::from(index))?));
        }
        let footer = if wide {
            let rest = body.get(header.body_len(8)..).unwrap_or(&[]);
            let text = std::str::from_utf8(rest).ok().unwrap_or("");
            text.trim_matches('\n')
                .lines()
                .next()
                .filter(|l| !l.is_empty())
                .and_then(PosixRule::parse)
        } else {
            None
        };
        Some(TzFile {
            transitions,
            initial: offsets[0],
            footer,
        })
    }

    fn offset_at(&self, seconds: i64) -> i32 {
        match self.transitions.partition_point(|(t, _)| *t <= seconds) {
            0 => match (&self.footer, self.transitions.is_empty()) {
                (Some(rule), true) => rule.offset_at(seconds),
                _ => self.initial,
            },
            n if n == self.transitions.len() => match &self.footer {
                Some(rule) => rule.offset_at(seconds),
                None => self.transitions[n - 1].1,
            },
            n => self.transitions[n - 1].1,
        }
    }
}

struct Header {
    version: u8,
    isutcnt: usize,
    isstdcnt: usize,
    leapcnt: usize,
    timecnt: usize,
    typecnt: usize,
    charcnt: usize,
}

impl Header {
    fn read(bytes: &[u8]) -> Option<Header> {
        if bytes.len() < 44 || &bytes[..4] != b"TZif" {
            return None;
        }
        let count = |i: usize| {
            let at = 20 + 4 * i;
            u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize
        };
        Some(Header {
            version: bytes[4],
            isutcnt: count(0),
            isstdcnt: count(1),
            leapcnt: count(2),
            timecnt: count(3),
            typecnt: count(4),
            charcnt: count(5),
        })
    }

    /// The length of the data block after the header, with times of `time_len` bytes.
    fn body_len(&self, time_len: usize) -> usize {
        self.timecnt * time_len
            + self.timecnt
            + self.typecnt * 6
            + self.charcnt
            + self.leapcnt * (time_len + 4)
            + self.isstdcnt
            + self.isutcnt
    }
}

/// A POSIX `TZ` rule: a standard offset and, optionally, a daylight-saving offset with the two
/// days it begins and ends.
#[derive(Clone, Debug, PartialEq)]
struct PosixRule {
    /// Seconds east of UTC (the string says them west, with the opposite sign).
    std_offset: i32,
    dst: Option<Dst>,
}

#[derive(Clone, Debug, PartialEq)]
struct Dst {
    offset: i32,
    start: Transition,
    end: Transition,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Transition {
    day: DayRule,
    /// Local seconds after midnight (may be negative or past 24 h, an RFC 8536 extension).
    time: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DayRule {
    /// `Jn`: day 1..=365, February 29 never counted.
    Julian1(u16),
    /// `n`: day 0..=365, February 29 counted in leap years.
    Julian0(u16),
    /// `Mm.w.d`: weekday `d` (0 Sunday) of week `w` (5: the last) of month `m`.
    Month { month: u8, week: u8, weekday: u8 },
}

struct Cursor<'a> {
    s: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn number(&mut self) -> Option<i32> {
        let start = self.at;
        let mut value: i32 = 0;
        while let Some(c) = self.peek().filter(u8::is_ascii_digit) {
            value = value.checked_mul(10)?.checked_add(i32::from(c - b'0'))?;
            self.at += 1;
        }
        (self.at > start).then_some(value)
    }

    fn name(&mut self) -> Option<()> {
        if self.eat(b'<') {
            while self.peek()? != b'>' {
                self.at += 1;
            }
            self.at += 1;
            return Some(());
        }
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.at += 1;
        }
        (self.at - start >= 3).then_some(())
    }

    /// `[+-]hh[:mm[:ss]]` in seconds.
    fn time(&mut self) -> Option<i32> {
        let sign = if self.eat(b'-') {
            -1
        } else {
            self.eat(b'+');
            1
        };
        let mut seconds = self.number()? * 3600;
        if self.eat(b':') {
            seconds += self.number()? * 60;
            if self.eat(b':') {
                seconds += self.number()?;
            }
        }
        Some(sign * seconds)
    }

    fn transition(&mut self) -> Option<Transition> {
        let day = if self.eat(b'M') {
            let month = self.number()?;
            self.eat(b'.').then_some(())?;
            let week = self.number()?;
            self.eat(b'.').then_some(())?;
            let weekday = self.number()?;
            if !(1..=12).contains(&month) || !(1..=5).contains(&week) || !(0..=6).contains(&weekday)
            {
                return None;
            }
            DayRule::Month {
                month: month as u8,
                week: week as u8,
                weekday: weekday as u8,
            }
        } else if self.eat(b'J') {
            DayRule::Julian1(self.number()?.clamp(1, 365) as u16)
        } else {
            DayRule::Julian0(self.number()?.clamp(0, 365) as u16)
        };
        let time = if self.eat(b'/') { self.time()? } else { 7200 };
        Some(Transition { day, time })
    }
}

impl PosixRule {
    fn parse(text: &str) -> Option<PosixRule> {
        let mut c = Cursor {
            s: text.as_bytes(),
            at: 0,
        };
        c.name()?;
        let std_offset = -c.time()?;
        if c.peek().is_none() {
            return Some(PosixRule {
                std_offset,
                dst: None,
            });
        }
        c.name()?;
        let offset = match c.peek() {
            Some(b',') | None => std_offset + 3600,
            _ => -c.time()?,
        };
        // A daylight name without a rule: the US rule POSIX implementations assume.
        let (start, end) = if c.eat(b',') {
            let start = c.transition()?;
            c.eat(b',').then_some(())?;
            (start, c.transition()?)
        } else {
            (
                Transition {
                    day: DayRule::Month {
                        month: 3,
                        week: 2,
                        weekday: 0,
                    },
                    time: 7200,
                },
                Transition {
                    day: DayRule::Month {
                        month: 11,
                        week: 1,
                        weekday: 0,
                    },
                    time: 7200,
                },
            )
        };
        if c.peek().is_some() {
            return None;
        }
        Some(PosixRule {
            std_offset,
            dst: Some(Dst { offset, start, end }),
        })
    }

    fn offset_at(&self, seconds: i64) -> i32 {
        let year = year_of_day((seconds + i64::from(self.std_offset)).div_euclid(86_400));
        self.offset_in_year(seconds, year)
    }

    /// The offset at `seconds`, with the daylight-saving days of `year` (the year in standard
    /// local time).
    fn offset_in_year(&self, seconds: i64, year: i64) -> i32 {
        let Some(dst) = &self.dst else {
            return self.std_offset;
        };
        // Start is given in standard local time, end in daylight local time.
        let start = dst.start.local_seconds(year) - i64::from(self.std_offset);
        let end = dst.end.local_seconds(year) - i64::from(dst.offset);
        let in_dst = if start < end {
            seconds >= start && seconds < end
        } else {
            !(seconds >= end && seconds < start)
        };
        if in_dst {
            dst.offset
        } else {
            self.std_offset
        }
    }
}

impl Transition {
    /// Local seconds since the epoch at which this transition happens in `year`.
    fn local_seconds(&self, year: i64) -> i64 {
        let day = match self.day {
            DayRule::Julian1(n) => {
                let n = i64::from(n);
                let leap_shift = i64::from(is_leap(year) && n >= 60);
                days_from_civil(year, 1, 1) + n - 1 + leap_shift
            }
            DayRule::Julian0(n) => days_from_civil(year, 1, 1) + i64::from(n),
            DayRule::Month {
                month,
                week,
                weekday,
            } => {
                let first = days_from_civil(year, u32::from(month), 1);
                let first_weekday = (first + 4).rem_euclid(7);
                let mut day = first + (i64::from(weekday) - first_weekday).rem_euclid(7);
                day += 7 * (i64::from(week) - 1);
                let next_month = if month == 12 {
                    days_from_civil(year + 1, 1, 1)
                } else {
                    days_from_civil(year, u32::from(month) + 1, 1)
                };
                while day >= next_month {
                    day -= 7;
                }
                day
            }
        };
        day * 86_400 + i64::from(self.time)
    }
}

/// A zone given as one rule per year from `first_year` on, as Windows gives it; years before
/// the first or after the last use the nearest rule.
#[cfg(any(windows, test))]
#[derive(Clone, Debug, PartialEq)]
struct YearRules {
    first_year: i64,
    rules: Vec<PosixRule>,
}

#[cfg(any(windows, test))]
impl YearRules {
    fn rule(&self, year: i64) -> Option<&PosixRule> {
        let last = i64::try_from(self.rules.len().checked_sub(1)?).ok()?;
        let index = usize::try_from((year - self.first_year).clamp(0, last)).ok()?;
        self.rules.get(index)
    }

    fn offset_at(&self, seconds: i64) -> i32 {
        let year_with = |offset: i32| year_of_day((seconds + i64::from(offset)).div_euclid(86_400));
        // The UTC year's rule gives the standard offset; the year in standard local time then
        // picks the rule, which is applied with that year's days.
        let Some(guess) = self.rule(year_with(0)) else {
            return 0;
        };
        let year = year_with(guess.std_offset);
        self.rule(year)
            .map_or(guess.std_offset, |rule| rule.offset_in_year(seconds, year))
    }
}

/// One year of Windows' `TIME_ZONE_INFORMATION`, as plain numbers.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct WinYear {
    /// Minutes to add to local time to get UTC.
    bias_min: i32,
    /// When standard time begins, in daylight local time.
    standard: WinDate,
    standard_bias_min: i32,
    /// When daylight time begins, in standard local time.
    daylight: WinDate,
    daylight_bias_min: i32,
}

/// A `SYSTEMTIME` as `TIME_ZONE_INFORMATION` uses it: with `year` 0, weekday `day_of_week`
/// (0 Sunday) of week `day` (5: the last) of `month`; otherwise an absolute date.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct WinDate {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
}

#[cfg(any(windows, test))]
impl WinYear {
    /// The rule for `year`. Month 0 in either date, or a date that makes no sense, means no
    /// daylight saving that year.
    fn rule(&self, year: i64) -> PosixRule {
        let east = |extra: i32| {
            self.bias_min
                .saturating_add(extra)
                .saturating_mul(60)
                .saturating_neg()
        };
        let dst = match (
            self.daylight.transition(year),
            self.standard.transition(year),
        ) {
            (Some(start), Some(end)) => Some(Dst {
                offset: east(self.daylight_bias_min),
                start,
                end,
            }),
            _ => None,
        };
        PosixRule {
            std_offset: east(self.standard_bias_min),
            dst,
        }
    }
}

#[cfg(any(windows, test))]
impl WinDate {
    fn transition(&self, year: i64) -> Option<Transition> {
        if !(1..=12).contains(&self.month) {
            return None;
        }
        let month = u32::from(self.month);
        let day = if self.year == 0 {
            if self.day_of_week > 6 || !(1..=5).contains(&self.day) {
                return None;
            }
            DayRule::Month {
                month: u8::try_from(self.month).ok()?,
                week: u8::try_from(self.day).ok()?,
                weekday: u8::try_from(self.day_of_week).ok()?,
            }
        } else {
            // An absolute date: its day in the year being read, February 29 counted.
            let first = days_from_civil(year, month, 1);
            let next = if month == 12 {
                days_from_civil(year + 1, 1, 1)
            } else {
                days_from_civil(year, month + 1, 1)
            };
            if self.day == 0 || i64::from(self.day) > next - first {
                return None;
            }
            let n = first - days_from_civil(year, 1, 1) + i64::from(self.day) - 1;
            DayRule::Julian0(u16::try_from(n).ok()?)
        };
        let time =
            i32::from(self.hour) * 3600 + i32::from(self.minute) * 60 + i32::from(self.second);
        Some(Transition { day, time })
    }
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The year of the day `days` since 1970-01-01.
fn year_of_day(days: i64) -> i64 {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    yoe + era * 400 + i64::from(month <= 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3_600_000;

    fn utc(year: i64, month: u32, day: u32, hour: i64, minute: i64) -> i64 {
        (days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60) * 1000
    }

    #[test]
    fn calendar_arithmetic_round_trips() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        for days in [-800_000i64, -1, 0, 59, 60, 11_016, 20_000, 2_000_000] {
            let year = year_of_day(days);
            assert!(days_from_civil(year, 1, 1) <= days && days < days_from_civil(year + 1, 1, 1));
        }
    }

    #[test]
    fn central_european_rule() {
        let z = LocalZone::from_posix_rule("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        assert_eq!(z.offset_ms(utc(2026, 1, 15, 12, 0)), H);
        assert_eq!(z.offset_ms(utc(2026, 7, 1, 12, 0)), 2 * H);
        // 2026: last Sunday of March is the 29th, 01:00 UTC; last Sunday of October the 25th.
        assert_eq!(z.offset_ms(utc(2026, 3, 29, 0, 59)), H);
        assert_eq!(z.offset_ms(utc(2026, 3, 29, 1, 0)), 2 * H);
        assert_eq!(z.offset_ms(utc(2026, 10, 25, 0, 59)), 2 * H);
        assert_eq!(z.offset_ms(utc(2026, 10, 25, 1, 0)), H);
        assert!(!z.is_fallback());
    }

    #[test]
    fn us_and_southern_rules() {
        let ny = LocalZone::from_posix_rule("EST5EDT,M3.2.0,M11.1.0").unwrap();
        // 2026-03-08 02:00 EST = 07:00 UTC; 2026-11-01 02:00 EDT = 06:00 UTC.
        assert_eq!(ny.offset_ms(utc(2026, 3, 8, 6, 59)), -5 * H);
        assert_eq!(ny.offset_ms(utc(2026, 3, 8, 7, 0)), -4 * H);
        assert_eq!(ny.offset_ms(utc(2026, 11, 1, 5, 59)), -4 * H);
        assert_eq!(ny.offset_ms(utc(2026, 11, 1, 6, 0)), -5 * H);
        let sydney = LocalZone::from_posix_rule("AEST-10AEDT,M10.1.0,M4.1.0/3").unwrap();
        assert_eq!(sydney.offset_ms(utc(2026, 1, 10, 0, 0)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 6, 10, 0, 0)), 10 * H);
        let fixed = LocalZone::from_posix_rule("<+0545>-5:45").unwrap();
        assert_eq!(fixed.offset_ms(0), 5 * H + 45 * 60_000);
        assert!(LocalZone::from_posix_rule("not a zone, really").is_none());
    }

    /// A version-2 TZif file built here: one transition into a zone two hours ahead, then the
    /// footer's rule.
    #[test]
    fn a_tzif_file_with_transitions_and_a_footer() {
        let mut v2 = Vec::new();
        let header = |out: &mut Vec<u8>, timecnt: u32, typecnt: u32, charcnt: u32| {
            out.extend_from_slice(b"TZif2");
            out.extend_from_slice(&[0; 15]);
            for n in [0u32, 0, 0, timecnt, typecnt, charcnt] {
                out.extend_from_slice(&n.to_be_bytes());
            }
        };
        // v1 block: nothing but one type (UTC).
        header(&mut v2, 0, 1, 4);
        v2.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        v2.extend_from_slice(b"UTC\0");
        // v2 block: at 1e9 s, switch to type 1 (+2 h).
        header(&mut v2, 1, 2, 8);
        v2.extend_from_slice(&1_000_000_000i64.to_be_bytes());
        v2.push(1);
        v2.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        v2.extend_from_slice(&7200i32.to_be_bytes());
        v2.extend_from_slice(&[0, 4]);
        v2.extend_from_slice(b"UTC\0EET\0");
        v2.extend_from_slice(b"\n<+03>-3\n");
        let z = LocalZone::from_tzif(&v2).unwrap();
        assert_eq!(z.offset_ms(0), 0);
        assert_eq!(z.offset_ms(999_999_999_000), 0);
        // At and after the only transition the footer takes over.
        assert_eq!(z.offset_ms(1_000_000_000_000), 3 * H);
        assert!(LocalZone::from_tzif(b"TZif2 short").is_none());
    }

    /// A day-in-month date: weekday `dow` (0 Sunday) of week `week` (5: the last) of `month`.
    fn in_month(month: u16, dow: u16, week: u16, hour: u16) -> WinDate {
        WinDate {
            month,
            day_of_week: dow,
            day: week,
            hour,
            ..WinDate::default()
        }
    }

    fn win_year(bias: i32, standard: WinDate, daylight: WinDate) -> WinYear {
        WinYear {
            bias_min: bias,
            standard,
            standard_bias_min: 0,
            daylight,
            daylight_bias_min: -60,
        }
    }

    fn w_europe() -> WinYear {
        win_year(-60, in_month(10, 0, 5, 3), in_month(3, 0, 5, 2))
    }

    fn us_eastern() -> WinYear {
        win_year(300, in_month(11, 0, 1, 2), in_month(3, 0, 2, 2))
    }

    fn aus_eastern() -> WinYear {
        win_year(-600, in_month(4, 0, 1, 3), in_month(10, 0, 1, 2))
    }

    /// The same rule for every year of a short table.
    fn years(year: WinYear) -> LocalZone {
        LocalZone {
            zone: Zone::Years(YearRules {
                first_year: 2020,
                rules: (2020..=2030).map(|y| year.rule(y)).collect(),
            }),
            fallback: false,
        }
    }

    #[test]
    fn windows_rules_give_the_posix_instants() {
        let berlin = years(w_europe());
        assert_eq!(berlin.offset_ms(utc(2026, 1, 15, 12, 0)), H);
        assert_eq!(berlin.offset_ms(utc(2026, 7, 1, 12, 0)), 2 * H);
        assert_eq!(berlin.offset_ms(utc(2026, 3, 29, 0, 59)), H);
        assert_eq!(berlin.offset_ms(utc(2026, 3, 29, 1, 0)), 2 * H);
        assert_eq!(berlin.offset_ms(utc(2026, 10, 25, 0, 59)), 2 * H);
        assert_eq!(berlin.offset_ms(utc(2026, 10, 25, 1, 0)), H);
        let ny = years(us_eastern());
        assert_eq!(ny.offset_ms(utc(2026, 3, 8, 6, 59)), -5 * H);
        assert_eq!(ny.offset_ms(utc(2026, 3, 8, 7, 0)), -4 * H);
        assert_eq!(ny.offset_ms(utc(2026, 11, 1, 5, 59)), -4 * H);
        assert_eq!(ny.offset_ms(utc(2026, 11, 1, 6, 0)), -5 * H);
        let sydney = years(aus_eastern());
        assert_eq!(sydney.offset_ms(utc(2026, 1, 10, 0, 0)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 6, 10, 0, 0)), 10 * H);
        // 2026-04-05 03:00 AEDT = 16:00 UTC the day before; 2026-10-04 02:00 AEST = 16:00 UTC.
        assert_eq!(sydney.offset_ms(utc(2026, 4, 4, 15, 59)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 4, 4, 16, 0)), 10 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 10, 3, 15, 59)), 10 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 10, 3, 16, 0)), 11 * H);
        // New Year's Eve and Day in Sydney, on both sides of the year boundary.
        assert_eq!(sydney.offset_ms(utc(2025, 12, 31, 12, 59)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2025, 12, 31, 13, 0)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 1, 1, 12, 0)), 11 * H);
        // Outside the table the nearest year's rule goes on.
        assert_eq!(berlin.offset_ms(utc(1990, 7, 1, 12, 0)), 2 * H);
        assert_eq!(berlin.offset_ms(utc(2090, 3, 26, 0, 59)), H);
        assert_eq!(berlin.offset_ms(utc(2090, 3, 26, 1, 0)), 2 * H);
        assert_eq!(sydney.offset_ms(utc(1980, 1, 10, 0, 0)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2100, 6, 10, 0, 0)), 10 * H);
    }

    #[test]
    fn windows_years_without_daylight_saving() {
        // India: no dates at all.
        let india = years(WinYear {
            bias_min: -330,
            ..WinYear::default()
        });
        assert_eq!(
            india.offset_ms(utc(2026, 1, 15, 12, 0)),
            5 * H + 30 * 60_000
        );
        assert_eq!(india.offset_ms(utc(2026, 7, 1, 12, 0)), 5 * H + 30 * 60_000);
        // A daylight date without a standard date, and fields out of range: no daylight saving.
        let mut broken = w_europe();
        broken.standard.month = 0;
        assert_eq!(broken.rule(2026).dst, None);
        let spoils: [fn(&mut WinDate); 4] = [
            |d| d.month = 13,
            |d| d.day = 0,
            |d| d.day = 6,
            |d| d.day_of_week = 7,
        ];
        for spoil in spoils {
            let mut year = w_europe();
            spoil(&mut year.daylight);
            assert_eq!(year.rule(2026).dst, None, "{year:?}");
            assert_eq!(years(year).offset_ms(utc(2026, 7, 1, 12, 0)), H);
        }
        // An absolute date that does not exist (February 30).
        let mut year = w_europe();
        year.daylight = WinDate {
            year: 2026,
            month: 2,
            day: 30,
            ..WinDate::default()
        };
        assert_eq!(year.rule(2026).dst, None);
    }

    #[test]
    fn windows_absolute_dates() {
        // Berlin's 2026 dates written out: 29 March 02:00 and 25 October 03:00.
        let mut year = w_europe();
        year.daylight = WinDate {
            year: 2026,
            month: 3,
            day: 29,
            hour: 2,
            ..WinDate::default()
        };
        year.standard = WinDate {
            year: 2026,
            month: 10,
            day: 25,
            hour: 3,
            ..WinDate::default()
        };
        let berlin = LocalZone {
            zone: Zone::Years(YearRules {
                first_year: 2026,
                rules: vec![year.rule(2026)],
            }),
            fallback: false,
        };
        assert_eq!(berlin.offset_ms(utc(2026, 3, 29, 0, 59)), H);
        assert_eq!(berlin.offset_ms(utc(2026, 3, 29, 1, 0)), 2 * H);
        assert_eq!(berlin.offset_ms(utc(2026, 10, 25, 0, 59)), 2 * H);
        assert_eq!(berlin.offset_ms(utc(2026, 10, 25, 1, 0)), H);
        // In a leap year the same month and day is one day later in the year.
        assert_eq!(
            year.daylight.transition(2024).map(|t| t.day),
            Some(DayRule::Julian0(88))
        );
        assert_eq!(
            year.daylight.transition(2026).map(|t| t.day),
            Some(DayRule::Julian0(87))
        );
    }

    #[test]
    fn windows_rules_that_change_between_years() {
        // US Eastern before 2007 (first Sunday of April to last Sunday of October), then after.
        let old = win_year(300, in_month(10, 0, 5, 2), in_month(4, 0, 1, 2));
        let ny = LocalZone {
            zone: Zone::Years(YearRules {
                first_year: 2006,
                rules: vec![old.rule(2006), us_eastern().rule(2007)],
            }),
            fallback: false,
        };
        assert_eq!(ny.offset_ms(utc(2006, 4, 2, 6, 59)), -5 * H);
        assert_eq!(ny.offset_ms(utc(2006, 4, 2, 7, 0)), -4 * H);
        assert_eq!(ny.offset_ms(utc(2006, 10, 29, 5, 59)), -4 * H);
        assert_eq!(ny.offset_ms(utc(2006, 10, 29, 6, 0)), -5 * H);
        assert_eq!(ny.offset_ms(utc(2007, 3, 11, 6, 59)), -5 * H);
        assert_eq!(ny.offset_ms(utc(2007, 3, 11, 7, 0)), -4 * H);
        assert_eq!(ny.offset_ms(utc(2007, 11, 4, 5, 59)), -4 * H);
        assert_eq!(ny.offset_ms(utc(2007, 11, 4, 6, 0)), -5 * H);
        // Before the table the old rule, after it the new one.
        assert_eq!(ny.offset_ms(utc(2005, 4, 3, 6, 59)), -5 * H);
        assert_eq!(ny.offset_ms(utc(2005, 4, 3, 7, 0)), -4 * H);
        assert_eq!(ny.offset_ms(utc(2030, 3, 10, 6, 59)), -5 * H);
        assert_eq!(ny.offset_ms(utc(2030, 3, 10, 7, 0)), -4 * H);

        // Sydney's rule in 2025, no daylight saving from 2026: the year is the one in standard
        // local time, so 2025's rule holds until midnight AEST.
        let sydney = LocalZone {
            zone: Zone::Years(YearRules {
                first_year: 2025,
                rules: vec![
                    aus_eastern().rule(2025),
                    WinYear {
                        bias_min: -600,
                        ..WinYear::default()
                    }
                    .rule(2026),
                ],
            }),
            fallback: false,
        };
        assert_eq!(sydney.offset_ms(utc(2025, 12, 31, 12, 59)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2025, 12, 31, 13, 30)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2025, 12, 31, 13, 59)), 11 * H);
        assert_eq!(sydney.offset_ms(utc(2025, 12, 31, 14, 0)), 10 * H);
        assert_eq!(sydney.offset_ms(utc(2026, 1, 10, 0, 0)), 10 * H);
    }

    #[test]
    fn an_empty_year_table_is_utc() {
        let empty = YearRules {
            first_year: 2026,
            rules: Vec::new(),
        };
        assert_eq!(empty.offset_at(0), 0);
    }

    /// The system's own `date` agrees with this reading of the system zone.
    #[cfg(unix)]
    #[test]
    fn agrees_with_the_date_command() {
        let zone = LocalZone::system();
        let now_s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        // Now, and half a year either way (the other side of any daylight-saving change).
        for s in [now_s, now_s - 182 * 86_400, now_s + 182 * 86_400] {
            let gnu = std::process::Command::new("date")
                .args(["-d", &format!("@{s}"), "+%z"])
                .output();
            let out = match gnu {
                Ok(o) if o.status.success() => o,
                _ => match std::process::Command::new("date")
                    .args(["-r", &s.to_string(), "+%z"])
                    .output()
                {
                    Ok(o) if o.status.success() => o,
                    _ => return,
                },
            };
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let sign = if text.starts_with('-') { -1 } else { 1 };
            let digits: String = text.chars().filter(char::is_ascii_digit).collect();
            let (hh, mm): (i64, i64) =
                (digits[..2].parse().unwrap(), digits[2..4].parse().unwrap());
            let expected = sign * (hh * 3600 + mm * 60) * 1000;
            assert_eq!(zone.offset_ms(s * 1000), expected, "at {s} ({text})");
        }
    }
}
