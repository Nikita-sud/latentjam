// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How long one track may hold a worker (the phone's TrackDeadline.kt): a decoder or a drive that
//! never answers must not hold the pass for ever. Only running time counts: not the rests between
//! windows (a pause, music playing), and not the time the computer sleeps.

use std::collections::HashMap;
use std::time::Duration;

/// The time for one 10-s window of a track (seek, decode, model), beside what its size adds: the
/// phone's 90 s, there for a whole track.
pub const TRACK_LIMIT: Duration = Duration::from_secs(90);

/// What a file's size adds: finding a place in a long file without an index reads all of it up to
/// there. 2 MB/s is a slow network drive; a day-long recording gets its minutes.
const BYTES_PER_SECOND: u64 = 2_000_000;

/// The most one look at the clock counts. The clock is looked at four times a second; a longer
/// step is a computer that slept or a process that did not run.
const LONGEST_STEP: Duration = Duration::from_secs(1);

/// This many tracks in a row over their limit, with none done between them, point at the drive
/// and not at the files (the phone's TIMEOUTS_IN_A_ROW_STOP).
pub const OVERDUE_IN_A_ROW: u32 = 3;

/// The limit of one window of a file of `size` bytes.
pub fn limit_for(base: Duration, size: u64) -> Duration {
    base + Duration::from_secs(size / BYTES_PER_SECOND)
}

struct Clock {
    ran: Duration,
    resting: bool,
    told: bool,
}

/// The running time of the tracks under way.
#[derive(Default)]
pub struct Clocks(HashMap<String, Clock>);

impl Clocks {
    /// A window of the track begins.
    pub fn begin(&mut self, id: &str) {
        self.0.insert(
            id.to_string(),
            Clock {
                ran: Duration::ZERO,
                resting: false,
                told: false,
            },
        );
    }

    /// The worker waits, with nothing of the track open.
    pub fn rest(&mut self, id: &str) {
        if let Some(c) = self.0.get_mut(id) {
            c.resting = true;
        }
    }

    pub fn end(&mut self, id: &str) {
        self.0.remove(id);
    }

    /// `step` has passed since the last look. The tracks now over their limit, each once; `limit`
    /// is asked only about tracks past `base`.
    pub fn pass(
        &mut self,
        step: Duration,
        base: Duration,
        limit: impl Fn(&str) -> Duration,
    ) -> Vec<String> {
        let step = step.min(LONGEST_STEP);
        let mut over = Vec::new();
        for (id, c) in self.0.iter_mut().filter(|(_, c)| !c.resting && !c.told) {
            c.ran += step;
            if c.ran > base && c.ran > limit(id) {
                c.told = true;
                over.push(id.clone());
            }
        }
        over
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn only_running_time_counts() {
        let mut c = Clocks::default();
        let base = Duration::from_secs(3);
        let limit = |_: &str| base;
        c.begin("a");
        // Hours asleep are one step.
        assert!(c.pass(S * 7200, base, limit).is_empty());
        // A rest of any length is none.
        c.rest("a");
        for _ in 0..100 {
            assert!(c.pass(S, base, limit).is_empty());
        }
        // The next window starts from nothing.
        c.begin("a");
        for _ in 0..3 {
            assert!(c.pass(S, base, limit).is_empty());
        }
        assert_eq!(c.pass(S, base, limit), ["a"]);
        assert!(c.pass(S, base, limit).is_empty(), "told once");
        c.begin("b");
        c.end("b");
        assert!((0..9).all(|_| c.pass(S, base, limit).is_empty()));
    }

    #[test]
    fn a_long_file_gets_longer() {
        assert_eq!(limit_for(TRACK_LIMIT, 8_000_000).as_secs(), 94);
        // Ten hours of MP3 at 320 kbit/s: twelve minutes more, for each window.
        assert_eq!(limit_for(TRACK_LIMIT, 1_440_000_000).as_secs(), 90 + 720);
    }
}
