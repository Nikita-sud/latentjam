// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Affinity for a lexical result group (`SearchAffinity`, SearchScreen.kt:1037-1051):
//! `plays × 2^(−ageDays / HALF_LIFE_DAYS)`. Recent plays count for more, and a never-played track
//! scores exactly 0 so unheard matches keep their alphabetical order among themselves.

/// Days after which a play counts half.
pub const HALF_LIFE_DAYS: f64 = 30.0;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// `SearchAffinity.affinity(plays, lastPlayedAtMs, nowMs)`.
pub fn affinity(plays: i32, last_played_at_ms: i64, now_ms: i64) -> f64 {
    if plays <= 0 {
        return 0.0;
    }
    let age_days = now_ms.wrapping_sub(last_played_at_ms).max(0) as f64 / DAY_MS as f64;
    f64::from(plays) * 2f64.powf(-age_days / HALF_LIFE_DAYS)
}
