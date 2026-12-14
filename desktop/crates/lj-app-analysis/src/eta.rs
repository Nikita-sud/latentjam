// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! "About X min left": the phone's estimate (`IndexingEta`, IndexingNotifier.kt). The pace is
//! measured over the tracks this pass analysed itself, from its first own track (loading the
//! models and walking past what is done cost no track), with waits (a pause, a battery wait)
//! left out of the clock. Nothing is shown before the first track is done: one sample is noise.

/// The estimate of one pass, in milliseconds of a monotonic clock.
#[derive(Clone, Debug)]
pub struct Eta {
    started_at_ms: i64,
    work_since_ms: Option<i64>,
}

impl Eta {
    pub fn new(now_ms: i64) -> Eta {
        Eta {
            started_at_ms: now_ms,
            work_since_ms: None,
        }
    }

    /// Leaves `ms` (a wait) out of the pace.
    pub fn skip(&mut self, ms: i64) {
        self.started_at_ms += ms;
        if let Some(w) = self.work_since_ms.as_mut() {
            *w += ms;
        }
    }

    /// The pass is about to analyse a track itself; only the first call counts.
    pub fn work_begins(&mut self, now_ms: i64) {
        self.work_since_ms.get_or_insert(now_ms);
    }

    /// Milliseconds left for `left` tracks after `worked` took the time since the first own
    /// track; `None` without evidence.
    pub fn remaining_ms_of_work(&self, worked: usize, left: usize, now_ms: i64) -> Option<i64> {
        if left == 0 || worked == 0 {
            return None;
        }
        let elapsed = now_ms - self.work_since_ms.unwrap_or(self.started_at_ms);
        if elapsed <= 0 {
            return None;
        }
        Some((left as f64 * (elapsed as f64 / worked as f64)) as i64)
    }

    /// Whole minutes, rounded up, at least one: "1 min left" that takes 90 seconds is worse than
    /// "2".
    pub fn minutes_from(remaining_ms: i64) -> u32 {
        ((remaining_ms.max(0) + 59_999) / 60_000).max(1) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::Eta;

    #[test]
    fn the_pace_counts_own_work_only_and_leaves_waits_out() {
        let mut eta = Eta::new(0);
        assert_eq!(eta.remaining_ms_of_work(0, 10, 5_000), None);
        // Loading took 10 s; the first own track starts then.
        eta.work_begins(10_000);
        eta.work_begins(12_000);
        // 4 tracks in 20 s, 6 left: 30 s.
        assert_eq!(eta.remaining_ms_of_work(4, 6, 30_000), Some(30_000));
        // A 60 s pause does not slow the pace.
        eta.skip(60_000);
        assert_eq!(eta.remaining_ms_of_work(4, 6, 90_000), Some(30_000));
        assert_eq!(Eta::minutes_from(30_000), 1);
        assert_eq!(Eta::minutes_from(60_001), 2);
        assert_eq!(Eta::minutes_from(0), 1);
    }
}
