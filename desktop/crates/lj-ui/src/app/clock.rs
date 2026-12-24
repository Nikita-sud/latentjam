// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The wall clock and the local time zone the window's pages read (For You, Statistics).
//!
//! The program reads the machine's own. A test pins both, so a page built in a test is the same
//! page whatever the hour, the date or the zone of the machine that runs it.

use lj_platform::LocalZone;

/// The time and the zone the pages are built for.
#[derive(Clone, Debug, Default)]
pub struct Clock {
    /// A fixed instant (ms since 1970, UTC) and zone; `None` reads the machine's.
    pinned: Option<(i64, LocalZone)>,
    /// How far a pinned clock's date was set from the time that passed.
    #[cfg(test)]
    set_by_ms: i64,
}

impl Clock {
    /// The machine's clock and zone.
    pub fn system() -> Clock {
        Clock::default()
    }

    /// A clock stopped at `now_ms` in `zone`.
    #[cfg(test)]
    pub fn pinned(now_ms: i64, zone: LocalZone) -> Clock {
        Clock {
            pinned: Some((now_ms, zone)),
            set_by_ms: 0,
        }
    }

    /// The same moment on a machine whose date was set `ms` on (back when negative).
    #[cfg(test)]
    pub fn set_by(self, ms: i64) -> Clock {
        let (now, zone) = self.pinned.expect("a pinned clock");
        Clock {
            pinned: Some((now + ms, zone)),
            set_by_ms: self.set_by_ms + ms,
        }
    }

    /// Now, in milliseconds since 1970 (UTC).
    pub fn now_ms(&self) -> i64 {
        match &self.pinned {
            Some((now, _)) => *now,
            None => std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as i64),
        }
    }

    /// Milliseconds of a clock that only goes on, for waits and movements: the machine's date set
    /// back or forward does not touch it.
    pub fn steady_ms(&self) -> i64 {
        #[cfg(test)]
        if let Some((now, _)) = &self.pinned {
            return *now - self.set_by_ms;
        }
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let start = START.get_or_init(std::time::Instant::now);
        i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX)
    }

    /// The local zone, read again from the machine each time when not pinned (it may change
    /// while the program runs: a journey).
    pub fn zone(&self) -> LocalZone {
        match &self.pinned {
            Some((_, zone)) => zone.clone(),
            None => LocalZone::system(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pinned_clock_reads_its_own_time_and_zone() {
        let zone = LocalZone::from_posix_rule("CET-1CEST,M3.5.0,M10.5.0/3").expect("a rule");
        let c = Clock::pinned(1_000, zone.clone());
        assert_eq!(c.now_ms(), 1_000);
        assert_eq!(c.zone(), zone);
        assert!(Clock::system().now_ms() > 1_700_000_000_000);
    }
}
