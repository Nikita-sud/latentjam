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
}

impl Clock {
    /// The machine's clock and zone.
    pub fn system() -> Clock {
        Clock { pinned: None }
    }

    /// A clock stopped at `now_ms` in `zone`.
    #[cfg(test)]
    pub fn pinned(now_ms: i64, zone: LocalZone) -> Clock {
        Clock {
            pinned: Some((now_ms, zone)),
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
