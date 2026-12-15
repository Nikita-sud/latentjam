// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A bounded novelty prior over the private on-device history: port of
//! `smart/chain/RecencyRerank.kt`. A recently heard candidate needs a meaningfully better score to
//! repeat; the multiplier decays back to neutral in steps. The newest event (the planning-time
//! seed the app appends) is the reference clock.

use std::collections::HashMap;

use lj_history::types::TrackId;

use super::types::SmartHistoryEvent;

const SESSION_MS: i64 = 30 * 60 * 1_000;
const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
const WEEK_MS: i64 = 7 * DAY_MS;
const MONTH_MS: i64 = 30 * DAY_MS;
const QUARTER_MS: i64 = 90 * DAY_MS;

/// `RecencyRerank`.
#[derive(Clone, Debug)]
pub struct RecencyRerank {
    reference_ms: i64,
    /// Each track's newest start (a lookup only: its order reaches no result).
    latest_by_track: HashMap<TrackId, i64>,
}

impl RecencyRerank {
    /// `RecencyRerank(events)`.
    pub fn new(events: &[SmartHistoryEvent]) -> Self {
        let reference_ms = events
            .iter()
            .map(|e| e.started_at_ms)
            .max()
            .unwrap_or(i64::MIN);
        let mut latest_by_track: HashMap<TrackId, i64> = HashMap::new();
        for event in events {
            let previous = latest_by_track
                .get(&event.track_id)
                .copied()
                .unwrap_or(i64::MIN);
            if event.started_at_ms > previous {
                latest_by_track.insert(event.track_id.clone(), event.started_at_ms);
            }
        }
        RecencyRerank {
            reference_ms,
            latest_by_track,
        }
    }

    /// `multiplier`: 0.10 within a session's half hour, 0.25 within a day, 0.55 a week, 0.80 a
    /// month, 0.92 a quarter, else 1.
    pub fn multiplier(&self, track_id: &TrackId) -> f32 {
        let Some(&latest) = self.latest_by_track.get(track_id) else {
            return 1.0;
        };
        if self.reference_ms == i64::MIN {
            return 1.0;
        }
        let age_ms = self.reference_ms.wrapping_sub(latest).max(0);
        if age_ms <= SESSION_MS {
            0.10
        } else if age_ms < DAY_MS {
            0.25
        } else if age_ms < WEEK_MS {
            0.55
        } else if age_ms < MONTH_MS {
            0.80
        } else if age_ms < QUARTER_MS {
            0.92
        } else {
            1.0
        }
    }
}
