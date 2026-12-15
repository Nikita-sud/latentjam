// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listener's personal evidence: port of `smart/personal/PersonalModel.kt` (`PersonalTrack`,
//! `PersonalModel`, `PersonalLink`, the private `PersonalBuilder`, `SessionBest`, `DaySet`,
//! `PairAcc`, and the internal `Jar`, `DayClock`, `albumNext`, `half`, `unhalf`).
//!
//! Fidelity notes:
//! - Every `Float` is `f32`, every `Double` `f64`, in the Kotlin order of operations; a `Float`
//!   times a `Double` widens the `Float` first, as Kotlin does.
//! - Maps whose iteration order reaches a result are insertion-ordered ([LinkedMap]); maps used
//!   only for lookups are `HashMap`s.
//! - Keys are hashed with 64-bit FNV-1a over UTF-16 code units, as the JVM's `String` iterates.
//! - Decay uses `Double.pow` (see [kt::pow]): `0.5^(Δt / 120 d)` for skips and affinity,
//!   `0.5^Δc` for the A-day clock, and `0.7^n` for attention. A last-bit difference between the
//!   JVM's and the platform's `pow` can change a stored half-precision value only when the value
//!   sits on a rounding boundary of the half; the Kotlin golden tests pin the results.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use lj_history::kotlin::{java_double_compare, java_float_compare};
use lj_history::linked::{LinkedMap, LinkedSet};
use lj_history::personal::{PersonalListen, PersonalStart};
use lj_history::types::{PickSurface, TrackId};

use crate::kt;

/// A library track as the personal evidence keys it (`PersonalTrack`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PersonalTrack {
    /// `id`.
    pub id: TrackId,
    /// The song's version group (remix, slowed and 8D versions share it), so a re-tag or another
    /// release keeps the evidence.
    pub key: String,
    /// The track's artist keys (multi-valued).
    pub artists: Vec<String>,
    /// The release's key (album and album artist), none when unknown.
    pub album: Option<String>,
    /// `trackNumber`.
    pub track_number: Option<i32>,
    /// `discNumber`.
    pub disc_number: Option<i32>,
    /// `durationMs`.
    pub duration_ms: Option<i64>,
}

impl PersonalTrack {
    /// `PersonalTrack(id, key, artists)` with the Kotlin defaults for the rest.
    pub fn new(id: impl Into<TrackId>, key: impl Into<String>, artists: Vec<String>) -> Self {
        PersonalTrack {
            id: id.into(),
            key: key.into(),
            artists,
            album: None,
            track_number: None,
            disc_number: None,
            duration_ms: None,
        }
    }
}

/// One of [PersonalModel::strong_links] (`PersonalLink`): song `from` → song `to` with its
/// distinct `sessions` and jar. `smart_placed`: the listener's own sessions alone do not reach the
/// bar, so the link stands on SMART's placements too (sessions counts both).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PersonalLink {
    /// `from`: the song the link starts at.
    pub from: i32,
    /// `to`: the song that followed.
    pub to: i32,
    /// `sessions`: distinct sessions that showed the link.
    pub sessions: i32,
    /// `jar`: the link's jar value.
    pub jar: f32,
    /// `smartPlaced`: the link needs SMART's placements to reach the bar.
    pub smart_placed: bool,
}

const DAY_MS_CONST: i64 = 86_400_000;

// PLAN_PERSONAL v2 §2–§4 (the companion object's constants, by their Kotlin names).
/// `PersonalModel.PICK` (PLAN_PERSONAL v2 §2–§4).
pub const PICK: f32 = 1.0;
/// `PersonalModel.PICK_QUEUE` (PLAN_PERSONAL v2 §2–§4).
pub const PICK_QUEUE: f32 = 0.7;
/// `PersonalModel.PICK_UNKNOWN` (PLAN_PERSONAL v2 §2–§4).
pub const PICK_UNKNOWN: f32 = 0.85;
/// `PersonalModel.FOR_YOU` (PLAN_PERSONAL v2 §2–§4).
pub const FOR_YOU: f32 = 0.35;
/// `PersonalModel.ACCEPT` (PLAN_PERSONAL v2 §2–§4).
pub const ACCEPT: f32 = 0.25;
/// `PersonalModel.SMART_FACTOR` (PLAN_PERSONAL v2 §2–§4).
pub const SMART_FACTOR: f32 = 0.5;
/// `PersonalModel.ALBUM_FACTOR` (PLAN_PERSONAL v2 §2–§4).
pub const ALBUM_FACTOR: f32 = 0.1;
/// `PersonalModel.ATTENTION_FREE` (PLAN_PERSONAL v2 §2–§4).
pub const ATTENTION_FREE: i32 = 5;
/// `PersonalModel.ATTENTION_DECAY` (PLAN_PERSONAL v2 §2–§4).
pub const ATTENTION_DECAY: f32 = 0.7;
/// `PersonalModel.IMPORT` (PLAN_PERSONAL v2 §2–§4).
pub const IMPORT: f32 = 0.4;
/// `PersonalModel.REPLAY_FACTOR` (PLAN_PERSONAL v2 §2–§4).
pub const REPLAY_FACTOR: f32 = 0.2;
/// `PersonalModel.SKIP_EARLY` (PLAN_PERSONAL v2 §2–§4).
pub const SKIP_EARLY: f32 = 1.0;
/// `PersonalModel.SKIP_LATE` (PLAN_PERSONAL v2 §2–§4).
pub const SKIP_LATE: f32 = 0.5;
/// `PersonalModel.ACCIDENTAL_SKIP_MS` (PLAN_PERSONAL v2 §2–§4).
pub const ACCIDENTAL_SKIP_MS: i64 = 2_000;
/// `PersonalModel.EARLY_SKIP_MS` (PLAN_PERSONAL v2 §2–§4).
pub const EARLY_SKIP_MS: i64 = 10_000;
/// `PersonalModel.SHORT_TRACK_MS` (PLAN_PERSONAL v2 §2–§4).
pub const SHORT_TRACK_MS: i64 = 60_000;
/// `PersonalModel.LONG_TRACK_MS` (PLAN_PERSONAL v2 §2–§4).
pub const LONG_TRACK_MS: i64 = 20 * 60_000;
/// E5: a transition needs B to start within this of A's end.
pub const TRANSITION_GAP_MS: i64 = 15 * 60_000;
/// A session: events with end-to-start gaps of at most this.
pub const SESSION_GAP_MS: i64 = 30 * 60_000;
/// `PersonalModel.HALF_LIFE_MS` (PLAN_PERSONAL v2 §2–§4).
pub const HALF_LIFE_MS: i64 = 120 * DAY_MS_CONST;
/// `PersonalModel.SMART_SHARE` (PLAN_PERSONAL v2 §2–§4).
pub const SMART_SHARE: f32 = 0.25;
/// `PersonalModel.FULL_STRENGTH` (PLAN_PERSONAL v2 §2–§4).
pub const FULL_STRENGTH: f32 = 6.0;
/// `PersonalModel.FULL_REJECTION` (PLAN_PERSONAL v2 §2–§4).
pub const FULL_REJECTION: f32 = 2.0;
/// `PersonalModel.FULL_AFFINITY` (PLAN_PERSONAL v2 §2–§4).
pub const FULL_AFFINITY: f32 = 3.0;
/// `PersonalModel.MIN_SESSIONS` (PLAN_PERSONAL v2 §2–§4).
pub const MIN_SESSIONS: i32 = 2;
/// `PersonalModel.D1_SESSIONS` (PLAN_PERSONAL v2 §2–§4).
pub const D1_SESSIONS: i32 = 3;
/// `PersonalModel.LIFT_FILTER` (PLAN_PERSONAL v2 §2–§4).
pub const LIFT_FILTER: f32 = 2.0;
/// `PersonalModel.ALPHA` (PLAN_PERSONAL v2 §2–§4).
pub const ALPHA: f32 = 4.0;
/// `PersonalModel.Z` (PLAN_PERSONAL v2 §2–§4).
pub const Z: f32 = 1.645;
/// `PersonalModel.IMPORT_ANCHOR_CAP` (PLAN_PERSONAL v2 §2–§4).
pub const IMPORT_ANCHOR_CAP: f32 = 12.0;
/// `PersonalModel.E7` (PLAN_PERSONAL v2 §2–§4).
pub const E7: f32 = 0.1;
/// `PersonalModel.E7_CAP` (PLAN_PERSONAL v2 §2–§4).
pub const E7_CAP: f32 = 0.5;
/// `PersonalModel.TOP_PER_SONG` (PLAN_PERSONAL v2 §2–§4).
pub const TOP_PER_SONG: usize = 16;
/// `PersonalModel.TOP_PER_ARTIST` (PLAN_PERSONAL v2 §2–§4).
pub const TOP_PER_ARTIST: usize = 8;
// PLAN_PERSONAL v6.
/// The jar's bounds: b is clamped to these after every step.
pub const JAR_MIN: f32 = -1.8;
/// `PersonalModel.JAR_MAX` (PLAN_PERSONAL v6).
pub const JAR_MAX: f32 = 6.0;
/// `PersonalModel.TIER2_DAYS` (PLAN_PERSONAL v6).
pub const TIER2_DAYS: i32 = 2;
// PLAN_PERSONAL v6.1: the weighted A-day clock.
/// Weighted A-days per halving.
pub const CLOCK_A_DAYS: f64 = 20.0;
/// Calendar days per halving: an untouched habit halves in two years.
pub const CLOCK_CALENDAR_DAYS: f64 = 730.0;
/// `PersonalModel.FOLLOW_PICK` (PLAN_PERSONAL v6.1).
pub const FOLLOW_PICK: f64 = 1.0;
/// `PersonalModel.FOLLOW_CONTINUATION` (PLAN_PERSONAL v6.1).
pub const FOLLOW_CONTINUATION: f64 = 0.25;
/// `PersonalModel.FOLLOW_IMPORT` (PLAN_PERSONAL v6.1).
pub const FOLLOW_IMPORT: f64 = 0.4;
/// `PersonalModel.DAY_MS`.
pub const DAY_MS: i64 = DAY_MS_CONST;

const DEFAULT_DURATION_MS: i64 = 180_000;
const IMPORT_SESSION_BASE: i64 = 1 << 40;
const GRAM_SESSION_BASE: i64 = 1 << 50;
const HALF_SUBNORMAL: f32 = 5.960_464_5e-8;

/// The listener's personal evidence (`PersonalModel`, PERSONALISATION_RULES v5…v5.5,
/// PLAN_PERSONAL v2…v6.1): for each pair of songs A → B the decayed strength of the sessions in
/// which B followed A, rejections, artist pairs, occurrence weights for the lift filter, per-song
/// early skips and affinity. Packed and bounded exactly as the Kotlin store: songs are 64-bit key
/// hashes in a sorted array, each song keeps its [TOP_PER_SONG] strongest successors (each artist
/// its [TOP_PER_ARTIST]) as half-precision values.
#[derive(Clone, Debug)]
pub struct PersonalModel {
    song_count: i32,
    track_hashes: Vec<i64>,
    track_song: Vec<i32>,
    track_artist_start: Vec<i32>,
    track_artist_list: Vec<i32>,
    edge_start: Vec<i32>,
    edge_to: Vec<i32>,
    edge_positive: Vec<u16>,
    edge_own: Vec<u16>,
    edge_sessions: Vec<u8>,
    edge_chosen_sessions: Vec<u8>,
    edge_shown_sessions: Vec<u8>,
    edge_shown_jar: Vec<u16>,
    edge_shown_weight: Vec<u16>,
    shown_out_weight: Vec<f32>,
    shown_out_effective: Vec<f32>,
    shown_in_weight: Vec<f32>,
    shown_total_weight: f32,
    extra_from: Vec<i32>,
    extra_to: Vec<i32>,
    extra_sessions: Vec<u8>,
    extra_rejections: Vec<u8>,
    extra_jar: Vec<u16>,
    extra_weight: Vec<u16>,
    edge_negative: Vec<u16>,
    edge_negative_sessions: Vec<u8>,
    edge_jar: Vec<u16>,
    edge_days: Vec<u8>,
    edge_weight: Vec<u16>,
    out_weight: Vec<f32>,
    out_effective: Vec<f32>,
    in_weight: Vec<f32>,
    total_weight: f32,
    early_skips: Vec<f32>,
    affinity_strength: Vec<f32>,
    affinity_sessions: Vec<u8>,
    artist_start: Vec<i32>,
    artist_to: Vec<i32>,
    artist_positive: Vec<u16>,
    artist_sessions: Vec<u8>,
    /// Whether any listen was read: no history means no personal term at all (C).
    pub is_empty: bool,
}

fn idx(i: i32) -> Option<usize> {
    usize::try_from(i).ok()
}

impl PersonalModel {
    /// `PersonalModel.EMPTY`: the model of no listens over no library.
    pub fn empty() -> PersonalModel {
        PersonalModel::build(&[], &[], &utc_day, None)
    }

    /// `PersonalModel.build`: the model from [listens] (oldest first) over [library]; listens of
    /// tracks outside it are skipped. [local_day] is the listener's calendar day of a time
    /// ([utc_day] in the Kotlin tests' default); [now_ms] the reference evidence decays to (the
    /// newest event when none).
    pub fn build(
        listens: &[PersonalListen],
        library: &[PersonalTrack],
        local_day: &dyn Fn(i64) -> i64,
        now_ms: Option<i64>,
    ) -> PersonalModel {
        Builder::new(library, local_day).build(listens, now_ms)
    }

    fn track_index(&self, id: &TrackId) -> Option<usize> {
        let key = hash(id.as_str());
        let mut low: i32 = 0;
        let mut high: i32 = self.track_hashes.len() as i32 - 1;
        while low <= high {
            let mid = ((low as u32 + high as u32) >> 1) as i32;
            let value = self.track_hashes[mid as usize];
            match value.cmp(&key) {
                Ordering::Less => low = mid + 1,
                Ordering::Greater => high = mid - 1,
                Ordering::Equal => return Some(mid as usize),
            }
        }
        None
    }

    /// `songOf`: the song index of [id], or −1.
    pub fn song_of(&self, id: &TrackId) -> i32 {
        self.track_index(id).map_or(-1, |t| self.track_song[t])
    }

    /// `artistsOf`: the artist indices of [id] (none when unknown).
    pub fn artists_of(&self, id: &TrackId) -> Vec<i32> {
        let Some(t) = self.track_index(id) else {
            return Vec::new();
        };
        let from = self.track_artist_start[t] as usize;
        let to = self.track_artist_start[t + 1] as usize;
        self.track_artist_list[from..to].to_vec()
    }

    fn edge(&self, a: i32, b: i32) -> Option<usize> {
        if a < 0 || b < 0 {
            return None;
        }
        let a = idx(a)?;
        let from = *self.edge_start.get(a)? as usize;
        let to = *self.edge_start.get(a + 1)? as usize;
        (from..to).find(|&e| self.edge_to[e] == b)
    }

    /// `positive`: S⁺(A → B), SMART's own capped at a quarter of the listener's.
    pub fn positive(&self, a: i32, b: i32) -> f32 {
        self.edge(a, b)
            .map_or(0.0, |e| unhalf(self.edge_positive[e]))
    }

    /// `sessions`: distinct sessions of the listener's own (non-SMART) evidence A → B appeared in.
    pub fn sessions(&self, a: i32, b: i32) -> i32 {
        self.edge(a, b)
            .map_or(0, |e| i32::from(self.edge_sessions[e]))
    }

    /// `chosenSessions`: distinct own sessions in which B followed A other than as the next track
    /// of a fixed order.
    pub fn chosen_sessions(&self, a: i32, b: i32) -> i32 {
        self.edge(a, b)
            .map_or(0, |e| i32::from(self.edge_chosen_sessions[e]))
    }

    /// `strongLinks`: the Statistics page's strong links ("Often heard next"), strongest first by
    /// the jar, then by sessions, then by song indices.
    pub fn strong_links(&self) -> Vec<PersonalLink> {
        let mut links = Vec::new();
        for a in 0..self.song_count {
            let au = a as usize;
            for e in self.edge_start[au] as usize..self.edge_start[au + 1] as usize {
                let b = self.edge_to[e];
                let own = i32::from(self.edge_chosen_sessions[e]);
                if own >= D1_SESSIONS
                    && self.lift(a, b) >= LIFT_FILTER
                    && self.jar_weight(a, b) > 0.0
                {
                    links.push(PersonalLink {
                        from: a,
                        to: b,
                        sessions: own,
                        jar: unhalf(self.edge_jar[e]),
                        smart_placed: false,
                    });
                    continue;
                }
                let all = i32::from(self.edge_shown_sessions[e]);
                if all > own {
                    if let Some(link) = self.shown(
                        a,
                        b,
                        all,
                        self.rejection_sessions(a, b),
                        self.edge_shown_jar[e],
                        self.edge_shown_weight[e],
                    ) {
                        links.push(link);
                    }
                }
            }
        }
        for i in 0..self.extra_from.len() {
            if let Some(link) = self.shown(
                self.extra_from[i],
                self.extra_to[i],
                i32::from(self.extra_sessions[i]),
                i32::from(self.extra_rejections[i]),
                self.extra_jar[i],
                self.extra_weight[i],
            ) {
                links.push(link);
            }
        }
        links.sort_by(|x, y| {
            java_float_compare(y.jar, x.jar)
                .then(y.sessions.cmp(&x.sessions))
                .then(x.from.cmp(&y.from))
                .then(x.to.cmp(&y.to))
        });
        links
    }

    fn shown(
        &self,
        a: i32,
        b: i32,
        sessions: i32,
        rejections: i32,
        jar: u16,
        weight: u16,
    ) -> Option<PersonalLink> {
        if sessions < D1_SESSIONS || self.shown_lift(weight, a, b) < LIFT_FILTER {
            return None;
        }
        let b6 = unhalf(jar);
        if rejections >= MIN_SESSIONS && b6 <= 0.0 {
            return None;
        }
        Some(PersonalLink {
            from: a,
            to: b,
            sessions,
            jar: b6,
            smart_placed: true,
        })
    }

    fn shown_lift(&self, weight: u16, a: i32, b: i32) -> f32 {
        let (Some(a), Some(b)) = (idx(a), idx(b)) else {
            return 0.0;
        };
        let (Some(&out), Some(&eff), Some(&inb)) = (
            self.shown_out_weight.get(a),
            self.shown_out_effective.get(a),
            self.shown_in_weight.get(b),
        ) else {
            return 0.0;
        };
        let p = unhalf(weight) / (out + ALPHA);
        let lcb = wilson(p, eff);
        let q = (inb + 1.0) / (self.shown_total_weight + self.song_count.max(1) as f32);
        lcb / q
    }

    /// `strength`: s(A → B) = min(1, S⁺ / 6) once the pair has two own sessions, else 0.
    pub fn strength(&self, a: i32, b: i32) -> f32 {
        let Some(e) = self.edge(a, b) else {
            return 0.0;
        };
        if i32::from(self.edge_sessions[e]) < MIN_SESSIONS {
            return 0.0;
        }
        kt::min_f32(1.0, unhalf(self.edge_positive[e]) / FULL_STRENGTH)
    }

    /// `ownStrength`: s of the listener's own evidence alone, from two own sessions.
    pub fn own_strength(&self, a: i32, b: i32) -> f32 {
        let Some(e) = self.edge(a, b) else {
            return 0.0;
        };
        if i32::from(self.edge_sessions[e]) < MIN_SESSIONS {
            return 0.0;
        }
        kt::min_f32(1.0, unhalf(self.edge_own[e]) / FULL_STRENGTH)
    }

    /// `jar`: the jar b(A → B) in [JAR_MIN, JAR_MAX] (v6).
    pub fn jar(&self, a: i32, b: i32) -> f32 {
        self.edge(a, b).map_or(0.0, |e| unhalf(self.edge_jar[e]))
    }

    /// `days`: distinct calendar days of the pair's own sessions.
    pub fn days(&self, a: i32, b: i32) -> i32 {
        self.edge(a, b).map_or(0, |e| i32::from(self.edge_days[e]))
    }

    /// `rejectionSessions`: distinct sessions that rejected B right after A, from any source.
    pub fn rejection_sessions(&self, a: i32, b: i32) -> i32 {
        self.edge(a, b)
            .map_or(0, |e| i32::from(self.edge_negative_sessions[e]))
    }

    /// `jarWeight`: ρ = clamp(b, 0, 6) / 6 once two sessions rejected B after A, else 1.
    pub fn jar_weight(&self, a: i32, b: i32) -> f32 {
        if self.rejection_sessions(a, b) < MIN_SESSIONS {
            1.0
        } else {
            kt::coerce_in_f32(self.jar(a, b), 0.0, JAR_MAX) / JAR_MAX
        }
    }

    /// `tier`: 2 with [D1_SESSIONS] own sessions on [TIER2_DAYS] days, 1 with [MIN_SESSIONS],
    /// else 0.
    pub fn tier(&self, a: i32, b: i32) -> i32 {
        let Some(e) = self.edge(a, b) else {
            return 0;
        };
        let sessions = i32::from(self.edge_sessions[e]);
        if sessions >= D1_SESSIONS && i32::from(self.edge_days[e]) >= TIER2_DAYS {
            2
        } else if sessions >= MIN_SESSIONS {
            1
        } else {
            0
        }
    }

    /// `affinity`: min(1, decayed sessions with a repeat or a return to the song / 3), from two
    /// sessions on.
    pub fn affinity(&self, song: i32) -> f32 {
        let Some(s) = idx(song) else {
            return 0.0;
        };
        match (self.affinity_sessions.get(s), self.affinity_strength.get(s)) {
            (Some(&n), Some(&strength)) if i32::from(n) >= MIN_SESSIONS => {
                kt::min_f32(1.0, strength / FULL_AFFINITY)
            }
            _ => 0.0,
        }
    }

    /// `artistStrength(IntArray, IntArray)`: the strongest s over the artist pairs of [from] and
    /// [to], each with two own sessions (A3).
    pub fn artist_strength(&self, from: &[i32], to: &[i32]) -> f32 {
        if from.is_empty() || to.is_empty() {
            return 0.0;
        }
        let mut best = 0.0f32;
        for &x in from {
            let Some(xu) = idx(x) else { continue };
            let (Some(&s), Some(&t)) = (self.artist_start.get(xu), self.artist_start.get(xu + 1))
            else {
                continue;
            };
            for e in s as usize..t as usize {
                if i32::from(self.artist_sessions[e]) >= MIN_SESSIONS
                    && to.contains(&self.artist_to[e])
                {
                    best = kt::max_f32(
                        best,
                        kt::min_f32(1.0, unhalf(self.artist_positive[e]) / FULL_STRENGTH),
                    );
                }
            }
        }
        best
    }

    /// `artistStrength(TrackId, TrackId)`.
    pub fn artist_strength_of(&self, from: &TrackId, to: &TrackId) -> f32 {
        self.artist_strength(&self.artists_of(from), &self.artists_of(to))
    }

    /// `rejection`: neg(A → B) = min(1, S⁻ / 2) once two sessions rejected B after A, else 0.
    pub fn rejection(&self, a: i32, b: i32) -> f32 {
        let Some(e) = self.edge(a, b) else {
            return 0.0;
        };
        if i32::from(self.edge_negative_sessions[e]) < MIN_SESSIONS {
            return 0.0;
        }
        kt::min_f32(1.0, unhalf(self.edge_negative[e]) / FULL_REJECTION)
    }

    /// `lift`: the Wilson lower bound of the shrunk P(B | A) on the Kish effective count of A's
    /// occurrence weights, over B's base rate.
    pub fn lift(&self, a: i32, b: i32) -> f32 {
        let Some(e) = self.edge(a, b) else {
            return 0.0;
        };
        let (Some(au), Some(bu)) = (idx(a), idx(b)) else {
            return 0.0;
        };
        let (Some(&out), Some(&eff), Some(&inb)) = (
            self.out_weight.get(au),
            self.out_effective.get(au),
            self.in_weight.get(bu),
        ) else {
            return 0.0;
        };
        let p = unhalf(self.edge_weight[e]) / (out + ALPHA);
        let lcb = wilson(p, eff);
        let q = (inb + 1.0) / (self.total_weight + self.song_count.max(1) as f32);
        lcb / q
    }

    /// `strong`: D1, ≥ 3 own sessions and the lift filter.
    pub fn strong(&self, a: i32, b: i32) -> bool {
        self.sessions(a, b) >= D1_SESSIONS && self.lift(a, b) >= LIFT_FILTER
    }

    /// `skipPenalty`: E7 in δ units, 0.1 per decayed early skip of the song, at most 0.5.
    pub fn skip_penalty(&self, song: i32) -> f32 {
        match idx(song).and_then(|s| self.early_skips.get(s)) {
            Some(&skips) => kt::min_f32(E7_CAP, E7 * skips),
            None => 0.0,
        }
    }

    /// `retainedBytes`: bytes the packed arrays retain (the Kotlin store's budget, by its types).
    pub fn retained_bytes(&self) -> i64 {
        let n = |len: usize| len as i64;
        8 * n(self.track_hashes.len())
            + 4 * (n(self.track_song.len())
                + n(self.track_artist_start.len())
                + n(self.track_artist_list.len())
                + n(self.edge_start.len())
                + n(self.edge_to.len())
                + n(self.out_weight.len())
                + n(self.out_effective.len())
                + n(self.in_weight.len())
                + n(self.early_skips.len())
                + n(self.artist_start.len())
                + n(self.artist_to.len()))
            + n(self.edge_chosen_sessions.len())
            + n(self.edge_shown_sessions.len())
            + 2 * (n(self.edge_shown_jar.len()) + n(self.edge_shown_weight.len()))
            + 4 * (n(self.shown_out_weight.len())
                + n(self.shown_out_effective.len())
                + n(self.shown_in_weight.len())
                + n(self.extra_from.len())
                + n(self.extra_to.len()))
            + n(self.extra_sessions.len())
            + n(self.extra_rejections.len())
            + 2 * (n(self.extra_jar.len()) + n(self.extra_weight.len()))
            + 2 * (n(self.edge_positive.len())
                + n(self.edge_own.len())
                + n(self.edge_negative.len())
                + n(self.edge_jar.len())
                + n(self.edge_weight.len())
                + n(self.artist_positive.len()))
            + 4 * n(self.affinity_strength.len())
            + n(self.affinity_sessions.len())
            + n(self.edge_sessions.len())
            + n(self.edge_negative_sessions.len())
            + n(self.edge_days.len())
            + n(self.artist_sessions.len())
    }

    /// `sizes`: diagnostics, how many links the store keeps.
    pub fn sizes(&self) -> String {
        format!(
            "songs={} edges={} artistEdges={} tracks={}",
            self.song_count,
            self.edge_to.len(),
            self.artist_to.len(),
            self.track_hashes.len()
        )
    }

    /// `negative`: diagnostics, S⁻(A → B).
    pub fn negative(&self, a: i32, b: i32) -> f32 {
        self.edge(a, b)
            .map_or(0.0, |e| unhalf(self.edge_negative[e]))
    }

    /// `habitPairs`: diagnostics, how many pairs carry two or more own sessions.
    pub fn habit_pairs(&self) -> i32 {
        self.edge_sessions
            .iter()
            .filter(|&&s| i32::from(s) >= MIN_SESSIONS)
            .count() as i32
    }

    /// The number of songs (distinct version keys) in the model.
    pub fn song_count(&self) -> i32 {
        self.song_count
    }
}

/// `PersonalModel.utcDay`: the UTC calendar day of [ms].
pub fn utc_day(ms: i64) -> i64 {
    kt::floor_div(ms, DAY_MS)
}

/// `PersonalModel.wilson`: Wilson lower bound of a proportion [p] on [n] effective trials.
pub fn wilson(p: f32, n: f32) -> f32 {
    if n <= 0.0 || p <= 0.0 {
        return 0.0;
    }
    let pp = f64::from(kt::coerce_in_f32(p, 0.0, 1.0));
    let nn = f64::from(n);
    let z2 = f64::from(Z * Z);
    let centre = pp + z2 / (2.0 * nn);
    let margin = f64::from(Z) * (pp * (1.0 - pp) / nn + z2 / (4.0 * nn * nn)).sqrt();
    kt::coerce_at_least_f32(((centre - margin) / (1.0 + z2 / nn)) as f32, 0.0)
}

/// `PersonalModel.hash`: 64-bit FNV-1a over the UTF-16 code units of [key].
pub fn hash(key: &str) -> i64 {
    let mut h: i64 = -0x340d_631b_7bdd_dcdb;
    for unit in key.encode_utf16() {
        h ^= i64::from(unit);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// `albumNext`: on-device album order, or an import's: the same release, the next track (a disc's
/// first after the previous disc).
pub fn album_next(a: &PersonalTrack, b: &PersonalTrack) -> bool {
    let Some(album) = &a.album else {
        return false;
    };
    if Some(album) != b.album.as_ref() {
        return false;
    }
    let (Some(na), Some(nb)) = (a.track_number, b.track_number) else {
        return false;
    };
    let da = a.disc_number.unwrap_or(1);
    let db = b.disc_number.unwrap_or(1);
    (db == da && nb == na.wrapping_add(1)) || (db == da.wrapping_add(1) && nb == 1)
}

/// `half`: IEEE half precision as the Kotlin store rounds it (ties up, saturating at 65504).
pub fn half(value: f32) -> u16 {
    let bits = value.to_bits() as i32;
    let sign = ((bits as u32) >> 16) as i32 & 0x8000;
    let exponent = (((bits as u32) >> 23) as i32 & 0xff) - 127 + 15;
    let mut mantissa = bits & 0x7f_ffff;
    if exponent <= 0 {
        if exponent < -10 {
            return sign as u16;
        }
        mantissa = (mantissa | 0x80_0000) >> (1 - exponent);
        return (sign | ((mantissa + 0x1000) >> 13)) as u16;
    }
    if exponent >= 31 {
        return (sign | 0x7bff) as u16;
    }
    ((sign | (exponent << 10) | (mantissa >> 13)) + ((mantissa >> 12) & 1)) as u16
}

/// `unhalf`: the float a stored half stands for.
pub fn unhalf(value: u16) -> f32 {
    let h = i32::from(value);
    let sign = if h & 0x8000 != 0 { -1.0f32 } else { 1.0f32 };
    let exponent = (h >> 10) & 0x1f;
    let mantissa = h & 0x3ff;
    if exponent == 0 {
        sign * mantissa as f32 * HALF_SUBNORMAL
    } else {
        f32::from_bits(
            (((h & 0x8000) << 16) | ((exponent - 15 + 127) << 23) | (mantissa << 13)) as u32,
        )
    }
}

// ---- The jar ----

/// `Jar.OWN`.
pub const JAR_OWN: i32 = 0;
/// `Jar.SMART`.
pub const JAR_SMART: i32 = 1;
/// `Jar.REJECT`.
pub const JAR_REJECT: i32 = 2;
/// `Jar.LOW`: [JAR_MIN] exactly (a `Float` −1.8 is −1.79999995).
pub const JAR_LOW: f64 = -1.8;
/// `Jar.HIGH`.
pub const JAR_HIGH: f64 = 6.0;

/// `Jar.Step`: one session's contribution, its grade decayed to the reference, and when the
/// session first showed it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JarStep {
    /// `atMs`: when the session first showed it.
    pub at_ms: i64,
    /// `value`: the grade, decayed to the reference.
    pub value: f64,
    /// `kind`: `Jar.OWN`, `Jar.SMART` or `Jar.REJECT`.
    pub kind: i32,
}

/// `Jar.fold`: b(A → B) as a time-ordered fold of the pair's sessions (any order; sorted here by
/// time, then kind, stably); [decay] is a time's factor to the reference.
pub fn jar_fold(steps: &[JarStep], decay: &dyn Fn(i64) -> f64) -> f64 {
    if steps.is_empty() {
        return 0.0;
    }
    let mut ordered = steps.to_vec();
    ordered.sort_by(|x, y| x.at_ms.cmp(&y.at_ms).then(x.kind.cmp(&y.kind)));
    let mut b = 0.0f64;
    let mut own = 0.0f64;
    let mut smart = 0.0f64;
    let mut rejections = 0;
    let mut held = 0.0f64;
    for step in &ordered {
        let w = decay(step.at_ms);
        match step.kind {
            JAR_OWN => {
                own += step.value;
                b += step.value;
            }
            JAR_SMART => {
                let added = kt::min_f64(
                    step.value,
                    kt::max_f64(0.0, f64::from(SMART_SHARE) * own - smart),
                );
                smart += added;
                b += added;
            }
            _ => {
                rejections += 1;
                if rejections < MIN_SESSIONS {
                    held += step.value;
                    continue;
                }
                b -= held + step.value;
                held = 0.0;
            }
        }
        b = kt::coerce_in_f64(b, JAR_LOW * w, JAR_HIGH * w);
    }
    b
}

// ---- The A-day clock ----

#[derive(Default)]
struct Anchor {
    /// Follows as they come: (time, follower, class); emptied by [DayClock::finish].
    pending: Vec<(i64, i32, f64)>,
    days: Vec<i64>,
    prefix: Vec<f64>,
    /// Per follower song: the day positions where it was the strongest, and the cumulative
    /// (best − second) there.
    corrections: HashMap<i32, (Vec<usize>, Vec<f64>)>,
}

/// `DayClock`: the A-day clocks (PLAN_PERSONAL v6.1). [follow] in any order, then [finish] before
/// any [factor].
pub struct DayClock<'a> {
    local_day: &'a dyn Fn(i64) -> i64,
    ref_ms: i64,
    /// Per anchor song (the order of anchors never reaches a result: each anchor is its own).
    anchors: HashMap<i32, Anchor>,
}

impl<'a> DayClock<'a> {
    /// `DayClock(localDay, refMs)`.
    pub fn new(local_day: &'a dyn Fn(i64) -> i64, ref_ms: i64) -> Self {
        DayClock {
            local_day,
            ref_ms,
            anchors: HashMap::new(),
        }
    }

    /// `follow`: a day's follower of [anchor] heard at [at_ms] with its class [weight].
    pub fn follow(&mut self, anchor: i32, at_ms: i64, follower: i32, weight: f64) {
        if weight <= 0.0 {
            return;
        }
        self.anchors
            .entry(anchor)
            .or_default()
            .pending
            .push((at_ms, follower, weight));
    }

    /// `finish`.
    pub fn finish(&mut self) {
        let local_day = self.local_day;
        for a in self.anchors.values_mut() {
            let mut days: Vec<i64> = Vec::new();
            let mut best: Vec<f64> = Vec::new();
            let mut best_song: Vec<i32> = Vec::new();
            let mut second: Vec<f64> = Vec::new();
            let mut open_day = i64::MIN;
            let mut open: LinkedMap<i32, f64> = LinkedMap::new();
            let mut close = |open: &mut LinkedMap<i32, f64>, open_day: i64| {
                if open.is_empty() {
                    return;
                }
                let mut top = -1;
                let mut top_weight = 0.0f64;
                for (&song, &w) in open.iter() {
                    if w > top_weight {
                        top = song;
                        top_weight = w;
                    }
                }
                let mut other = 0.0f64;
                for (&song, &w) in open.iter() {
                    if song != top && w > other {
                        other = w;
                    }
                }
                days.push(open_day);
                best.push(top_weight);
                best_song.push(top);
                second.push(other);
                open.clear();
            };
            let mut pending = std::mem::take(&mut a.pending);
            // Device and import follows interleave in time: sorted (stable) before days form.
            pending.sort_by_key(|p| p.0);
            for (at_ms, follower, weight) in pending {
                let day = local_day(at_ms);
                if day != open_day {
                    close(&mut open, open_day);
                    open_day = day;
                }
                let held = open.get(&follower).copied().unwrap_or(0.0);
                open.insert(follower, kt::max_f64(held, weight));
            }
            close(&mut open, open_day);
            let mut prefix = vec![0.0f64; days.len() + 1];
            for i in 0..days.len() {
                prefix[i + 1] = prefix[i] + best[i];
            }
            let mut at: LinkedMap<i32, Vec<usize>> = LinkedMap::new();
            for i in 0..days.len() {
                if second[i] < best[i] {
                    at.get_or_insert_with(best_song[i], Vec::new).push(i);
                }
            }
            for (&song, positions) in at.iter() {
                let mut cumulative = Vec::with_capacity(positions.len());
                let mut sum = 0.0f64;
                for &i in positions {
                    sum += best[i] - second[i];
                    cumulative.push(sum);
                }
                a.corrections.insert(song, (positions.clone(), cumulative));
            }
            a.days = days;
            a.prefix = prefix;
        }
    }

    /// `factor`: 2^(−(c(ref) − c(t))) for A → B, the factor evidence of the pair heard at [at_ms]
    /// keeps at the reference.
    pub fn factor(&self, anchor: i32, b: i32, at_ms: i64) -> f64 {
        let elapsed = self.ref_ms.wrapping_sub(at_ms).max(0);
        let mut delta = elapsed as f64 / (CLOCK_CALENDAR_DAYS * DAY_MS as f64);
        if let Some(a) = self.anchors.get(&anchor) {
            if !a.days.is_empty() {
                let k = upper_bound(&a.days, (self.local_day)(at_ms));
                let n = a.days.len();
                let total = a.prefix[n] - correction(a, b, n);
                let before = a.prefix[k] - correction(a, b, k);
                delta += (total - before) / CLOCK_A_DAYS;
            }
        }
        // Math.pow: see the module notes.
        kt::pow(0.5, delta)
    }
}

fn correction(a: &Anchor, b: i32, k: usize) -> f64 {
    let Some((positions, cumulative)) = a.corrections.get(&b) else {
        return 0.0;
    };
    let mut low = 0usize;
    let mut high = positions.len();
    while low < high {
        let mid = (low + high) >> 1;
        if positions[mid] < k {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    if low == 0 {
        0.0
    } else {
        cumulative[low - 1]
    }
}

fn upper_bound(days: &[i64], day: i64) -> usize {
    let mut low = 0usize;
    let mut high = days.len();
    while low < high {
        let mid = (low + high) >> 1;
        if days[mid] <= day {
            low = mid + 1;
        } else {
            high = mid;
        }
    }
    low
}

// ---- Building ----

/// `SessionBest`: session id → the best value seen in it, in first-seen order.
#[derive(Default)]
struct SessionBest {
    first: Option<(i64, f64, i64)>,
    rest: Option<LinkedMap<i64, (f64, i64)>>,
}

impl SessionBest {
    fn size(&self) -> usize {
        usize::from(self.first.is_some()) + self.rest.as_ref().map_or(0, LinkedMap::len)
    }

    /// Keeps the session's best [value]; [at] is when the session first showed it. True for a
    /// session not seen before.
    fn best(&mut self, session: i64, value: f64, at: i64) -> bool {
        let Some(first) = self.first.as_mut() else {
            self.first = Some((session, value, at));
            return true;
        };
        if session == first.0 {
            if value > first.1 {
                first.1 = value;
            }
            return false;
        }
        let map = self.rest.get_or_insert_with(LinkedMap::new);
        match map.get_mut(&session) {
            None => {
                map.insert(session, (value, at));
                true
            }
            Some(held) => {
                if value > held.0 {
                    held.0 = value;
                }
                false
            }
        }
    }

    /// Each session's (id, value, first-seen time), in first-seen order.
    fn entries(&self) -> impl Iterator<Item = (i64, f64, i64)> + '_ {
        self.first.into_iter().chain(
            self.rest
                .iter()
                .flat_map(|m| m.iter().map(|(&s, &(v, at))| (s, v, at))),
        )
    }

    /// The values summed in first-seen order.
    fn sum(&self) -> f64 {
        let mut total = 0.0f64;
        if let Some(first) = self.first {
            total += first.1;
        }
        if let Some(rest) = &self.rest {
            for &(v, _) in rest.values() {
                total += v;
            }
        }
        total
    }
}

/// `DaySet`: distinct calendar days, the usual one held inline.
struct DaySet {
    first: i64,
    more: Option<LinkedSet<i64>>,
}

impl Default for DaySet {
    fn default() -> Self {
        DaySet {
            first: i64::MIN,
            more: None,
        }
    }
}

impl DaySet {
    fn size(&self) -> usize {
        usize::from(self.first != i64::MIN) + self.more.as_ref().map_or(0, LinkedSet::len)
    }

    fn add(&mut self, day: i64) {
        if self.first == i64::MIN {
            self.first = day;
        } else if day != self.first {
            self.more.get_or_insert_with(LinkedSet::new).insert(day);
        }
    }
}

/// `PairAcc`: a pair's evidence while building.
#[derive(Default)]
struct PairAcc {
    own: SessionBest,
    chosen: Option<SessionBest>,
    smart: SessionBest,
    rejected: SessionBest,
    imported: Option<SessionBest>,
    days: DaySet,
    weight_own: f64,
    weight_smart: f64,
    squares_own: f64,
    squares_smart: f64,
}

impl PairAcc {
    fn imported_sessions(&mut self) -> &mut SessionBest {
        self.imported.get_or_insert_with(SessionBest::default)
    }
}

/// A library track as the builder resolves an id (the last library entry of an id wins, as the
/// Kotlin maps' puts do).
struct TrackInfo {
    lib: usize,
    song: i32,
    artists: Vec<i32>,
}

fn key(a: i32, b: i32) -> i64 {
    (i64::from(a) << 32) | (i64::from(b) & 0xffff_ffff)
}

fn key_from(k: i64) -> i32 {
    ((k as u64) >> 32) as i32
}

fn key_to(k: i64) -> i32 {
    (k & 0xffff_ffff) as i32
}

/// A known listen: the listen and its resolved track.
#[derive(Clone, Copy)]
struct Known<'l> {
    l: &'l PersonalListen,
    info: usize,
}

struct Builder<'a> {
    library: &'a [PersonalTrack],
    local_day: &'a dyn Fn(i64) -> i64,
    infos: Vec<TrackInfo>,
    by_id: HashMap<TrackId, usize>,
    pairs: LinkedMap<i64, PairAcc>,
    artist_pairs: LinkedMap<i64, PairAcc>,
    artist_count: usize,
    clock: DayClock<'a>,
}

/// The callback the walks call for each liked occurrence (`liked` in Kotlin).
type LikedFn = dyn Fn(&mut LinkedMap<i32, LinkedMap<i64, f64>>, i32, i64, f64);

fn decay(at: i64, reference: i64) -> f64 {
    // 0.5.pow(...): see the module notes.
    kt::pow(
        0.5,
        reference.wrapping_sub(at).max(0) as f64 / HALF_LIFE_MS as f64,
    )
}

/// `followClass`: how far a device follower of A moves A's clock for every other B.
fn follow_class(l: &PersonalListen) -> f64 {
    if l.smart_sourced || l.for_you || l.personal_changed || l.surface == Some(PickSurface::ForYou)
    {
        0.0
    } else if l.start == PersonalStart::Pick {
        FOLLOW_PICK
    } else if l.start == PersonalStart::Queued
        || l.start == PersonalStart::SkipNext
        || ((l.start == PersonalStart::Auto || l.start == PersonalStart::Unknown) && l.shuffle_off)
    {
        // Kotlin's two `FOLLOW_CONTINUATION` branches, merged.
        FOLLOW_CONTINUATION
    } else {
        0.0
    }
}

/// `inOrder`: B was only the next track of a fixed order.
fn in_order(l: &PersonalListen) -> bool {
    !l.smart_sourced
        && l.shuffle_off
        && (l.start == PersonalStart::Auto
            || l.start == PersonalStart::SkipNext
            || l.start == PersonalStart::Unknown)
}

/// `gramId`: a 3-gram's stable id.
fn gram_id(g: (i32, i32, i32)) -> i64 {
    (i64::from(g.0)
        .wrapping_mul(1_000_003)
        .wrapping_add(i64::from(g.1)))
    .wrapping_mul(1_000_003)
    .wrapping_add(i64::from(g.2))
        & 0xff_ffff_ffff
}

impl<'a> Builder<'a> {
    fn new(library: &'a [PersonalTrack], local_day: &'a dyn Fn(i64) -> i64) -> Self {
        Builder {
            library,
            local_day,
            infos: Vec::new(),
            by_id: HashMap::new(),
            pairs: LinkedMap::new(),
            artist_pairs: LinkedMap::new(),
            artist_count: 0,
            clock: DayClock::new(local_day, 0),
        }
    }

    fn song(&self, k: Known) -> i32 {
        self.infos[k.info].song
    }

    fn track(&self, k: Known) -> &'a PersonalTrack {
        &self.library[self.infos[k.info].lib]
    }

    fn build(mut self, listens: &[PersonalListen], now_ms: Option<i64>) -> PersonalModel {
        let library = self.library;
        let local_day = self.local_day;
        // Songs in sorted hash order, so indices do not depend on library order.
        let hashes = sorted_distinct(library.iter().map(|t| hash(&t.key)));
        let song_index: HashMap<i64, i32> = hashes
            .iter()
            .enumerate()
            .map(|(i, &h)| (h, i as i32))
            .collect();
        let artist_hashes = sorted_distinct(
            library
                .iter()
                .flat_map(|t| t.artists.iter().filter(|a| !a.is_empty()).map(|a| hash(a))),
        );
        self.artist_count = artist_hashes.len();
        let artist_index: HashMap<i64, i32> = artist_hashes
            .iter()
            .enumerate()
            .map(|(i, &h)| (h, i as i32))
            .collect();
        for (lib, t) in library.iter().enumerate() {
            let song = song_index.get(&hash(&t.key)).copied().unwrap_or(-1);
            let artists = sorted_distinct_i32(
                t.artists
                    .iter()
                    .filter(|a| !a.is_empty())
                    .filter_map(|a| artist_index.get(&hash(a)).copied()),
            );
            let info = TrackInfo { lib, song, artists };
            match self.by_id.get(&t.id) {
                Some(&i) => self.infos[i] = info,
                None => {
                    self.by_id.insert(t.id.clone(), self.infos.len());
                    self.infos.push(info);
                }
            }
        }
        let songs = hashes.len();
        let mut skips = vec![0.0f32; songs];
        let mut affinity: LinkedMap<i32, LinkedMap<i64, f64>> = LinkedMap::new();
        let liked = |affinity: &mut LinkedMap<i32, LinkedMap<i64, f64>>,
                     song: i32,
                     session: i64,
                     value: f64| {
            let held = affinity.get_or_insert_with(song, LinkedMap::new);
            if held.get(&session).copied().unwrap_or(0.0) < value {
                held.insert(session, value);
            }
        };

        // Listens of library tracks; tracks over 20 minutes (sets, podcasts) are no evidence.
        let known: Vec<Known> = listens
            .iter()
            .filter_map(|l| {
                let &info = self.by_id.get(&l.track_id)?;
                let track = &library[self.infos[info].lib];
                (track.duration_ms.unwrap_or(0) <= LONG_TRACK_MS).then_some(Known { l, info })
            })
            .collect();
        let device: Vec<Known> = known
            .iter()
            .copied()
            .filter(|k| k.l.start != PersonalStart::Imported)
            .collect();
        let imported: Vec<Known> = known
            .iter()
            .copied()
            .filter(|k| k.l.start == PersonalStart::Imported)
            .collect();
        let device_ref = device.iter().map(|k| k.l.started_at_ms).max().unwrap_or(0);
        let import_newest = imported
            .iter()
            .map(|k| k.l.started_at_ms)
            .max()
            .unwrap_or(0);
        let reference = now_ms.unwrap_or(device_ref.max(import_newest));
        let affinity_ref = if device.is_empty() {
            import_newest
        } else {
            device_ref
        };
        self.clock = DayClock::new(local_day, reference);

        // Imports: sessions by end-to-start gaps.
        let mut runs: Vec<Vec<Known>> = Vec::new();
        {
            let mut current: Vec<Known> = Vec::new();
            let mut end = i64::MIN;
            for &k in &imported {
                if end != i64::MIN && k.l.started_at_ms.wrapping_sub(end) > SESSION_GAP_MS {
                    if !current.is_empty() {
                        runs.push(std::mem::take(&mut current));
                    }
                    current = Vec::new();
                }
                current.push(k);
                end =
                    k.l.started_at_ms
                        .wrapping_add(self.track(k).duration_ms.unwrap_or(DEFAULT_DURATION_MS));
            }
            if !current.is_empty() {
                runs.push(current);
            }
        }
        let mut gram_runs: HashMap<(i32, i32, i32), i32> = HashMap::new();
        for run in &runs {
            let mut seen: HashSet<(i32, i32, i32)> = HashSet::new();
            for i in 2..run.len() {
                seen.insert((
                    self.song(run[i - 2]),
                    self.song(run[i - 1]),
                    self.song(run[i]),
                ));
            }
            for g in seen {
                *gram_runs.entry(g).or_insert(0) += 1;
            }
        }

        self.walk_device(
            true,
            &device,
            affinity_ref,
            &mut skips,
            &mut affinity,
            &liked,
        );
        self.walk_imports(true, &runs, &gram_runs, affinity_ref, &mut affinity, &liked);
        self.clock.finish();
        self.walk_device(
            false,
            &device,
            affinity_ref,
            &mut skips,
            &mut affinity,
            &liked,
        );
        self.walk_imports(
            false,
            &runs,
            &gram_runs,
            affinity_ref,
            &mut affinity,
            &liked,
        );

        // The per-anchor import cap: imported strength summed over A → * at most 12 (R2).
        for table in [&mut self.pairs, &mut self.artist_pairs] {
            let mut import_by_anchor: HashMap<i32, f64> = HashMap::new();
            // Summed per anchor in the table's insertion order, as the Kotlin LinkedHashMap does.
            for (&k, p) in table.iter() {
                let entry = import_by_anchor.entry(key_from(k)).or_insert(0.0);
                *entry += p.imported.as_ref().map_or(0.0, SessionBest::sum);
            }
            for (&k, p) in table.iter_mut() {
                let total = import_by_anchor.get(&key_from(k)).copied().unwrap_or(0.0);
                let scale = if total > f64::from(IMPORT_ANCHOR_CAP) {
                    f64::from(IMPORT_ANCHOR_CAP) / total
                } else {
                    1.0
                };
                if let Some(imp) = p.imported.take() {
                    for (session, v, at) in imp.entries() {
                        p.own.best(session, v * scale, at);
                    }
                }
            }
        }
        let mut affinity_strength = vec![0.0f32; songs];
        let mut affinity_sessions = vec![0u8; songs];
        for (&song, sessions) in affinity.iter() {
            let Some(s) = idx(song) else { continue };
            let mut sum = 0.0f64;
            for &v in sessions.values() {
                sum += v;
            }
            affinity_strength[s] = sum as f32;
            affinity_sessions[s] = sessions.len().min(255) as u8;
        }
        self.pack(
            songs,
            skips,
            affinity_strength,
            affinity_sessions,
            known.is_empty(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_device(
        &mut self,
        clock_pass: bool,
        device: &[Known],
        affinity_ref: i64,
        skips: &mut [f32],
        affinity: &mut LinkedMap<i32, LinkedMap<i64, f64>>,
        liked: &LikedFn,
    ) {
        let local_day = self.local_day;
        let mut session: i64 = 0;
        let mut session_day: i64 = 0;
        let mut last_end = i64::MIN;
        let mut anchor: Option<Known> = None;
        let mut anchor_end = i64::MIN;
        let mut rejected_run = false;
        let mut auto_streak: i32 = 0;
        for &k in device {
            let l = k.l;
            let heard = l.listened_ms.unwrap_or(l.played_ms);
            if last_end != i64::MIN && l.started_at_ms.wrapping_sub(last_end) > SESSION_GAP_MS {
                session += 1;
                anchor = None;
                rejected_run = false;
                auto_streak = 0;
            }
            if last_end == i64::MIN || l.started_at_ms.wrapping_sub(last_end) > SESSION_GAP_MS {
                session_day = local_day(l.started_at_ms);
            }
            last_end = last_end.max(l.started_at_ms.wrapping_add(heard));
            let w = decay(l.started_at_ms, affinity_ref);
            let a = anchor;
            let song_l = self.song(k);
            let follows = a.is_some_and(|a| {
                l.started_at_ms.wrapping_sub(anchor_end) <= TRANSITION_GAP_MS
                    && self.song(a) != song_l
            });
            if l.skipped {
                if heard < ACCIDENTAL_SKIP_MS {
                    continue;
                }
                if !clock_pass {
                    if let Some(s) = idx(song_l).and_then(|s| skips.get_mut(s)) {
                        *s += w as f32;
                    }
                    // E4: the first skip after the anchor is the run's one rejection.
                    if let (false, true, Some(a)) = (rejected_run, follows, a) {
                        let grade = if heard < EARLY_SKIP_MS {
                            SKIP_EARLY
                        } else {
                            SKIP_LATE
                        };
                        let song_a = self.song(a);
                        let value =
                            f64::from(grade) * self.clock.factor(song_a, song_l, l.started_at_ms);
                        self.pairs
                            .get_or_insert_with(key(song_a, song_l), PairAcc::default)
                            .rejected
                            .best(session, value, l.started_at_ms);
                    }
                }
                rejected_run = true;
                continue;
            }
            auto_streak = if l.start == PersonalStart::Auto {
                auto_streak.wrapping_add(1)
            } else {
                0
            };
            // A repeat, a return to the song, or the song again right after itself.
            let again = a.is_some_and(|a| {
                l.started_at_ms.wrapping_sub(anchor_end) <= TRANSITION_GAP_MS
                    && self.song(a) == song_l
            });
            let transition = l.start != PersonalStart::Repeat
                && l.start != PersonalStart::SkipPrevious
                && follows;
            if clock_pass {
                if let (true, Some(a)) = (transition, a) {
                    let song_a = self.song(a);
                    self.clock
                        .follow(song_a, a.l.started_at_ms, song_l, follow_class(l));
                }
            } else {
                if l.start == PersonalStart::Repeat
                    || l.start == PersonalStart::SkipPrevious
                    || again
                {
                    liked(affinity, song_l, session, w);
                }
                // An accepted pick the personal term made is no evidence (v6).
                if let (true, false, Some(a)) = (transition, l.personal_changed, a) {
                    let grade = self.device_grade(a, k, rejected_run, auto_streak);
                    if grade > 0.0 {
                        let value =
                            grade * self.clock.factor(self.song(a), song_l, l.started_at_ms);
                        self.add(
                            a,
                            k,
                            session,
                            value,
                            l.smart_sourced,
                            false,
                            l.started_at_ms,
                            session_day,
                            in_order(l),
                        );
                    }
                }
            }
            anchor = Some(k);
            anchor_end = l.started_at_ms.wrapping_add(heard);
            rejected_run = false;
        }
    }

    fn walk_imports(
        &mut self,
        clock_pass: bool,
        runs: &[Vec<Known>],
        gram_runs: &HashMap<(i32, i32, i32), i32>,
        affinity_ref: i64,
        affinity: &mut LinkedMap<i32, LinkedMap<i64, f64>>,
        liked: &LikedFn,
    ) {
        let local_day = self.local_day;
        let replayed = |g: (i32, i32, i32)| gram_runs.get(&g).copied().unwrap_or(0) >= 2;
        for (r, run) in runs.iter().enumerate() {
            let mut end = i64::MIN;
            for i in 0..run.len() {
                let b = run[i];
                if i > 0 {
                    let a = run[i - 1];
                    let near = b.l.started_at_ms.wrapping_sub(end) <= TRANSITION_GAP_MS;
                    let next = album_next(self.track(a), self.track(b));
                    let (song_a, song_b) = (self.song(a), self.song(b));
                    if near && song_a == song_b {
                        if !clock_pass {
                            liked(
                                affinity,
                                song_b,
                                IMPORT_SESSION_BASE + r as i64,
                                f64::from(IMPORT) * decay(b.l.started_at_ms, affinity_ref),
                            );
                        }
                    } else if near && clock_pass {
                        self.clock.follow(
                            song_a,
                            a.l.started_at_ms,
                            song_b,
                            if next {
                                FOLLOW_CONTINUATION
                            } else {
                                FOLLOW_IMPORT
                            },
                        );
                    } else if near {
                        let mut grade = f64::from(IMPORT);
                        if next {
                            grade *= f64::from(ALBUM_FACTOR);
                        }
                        let before = (i >= 2).then(|| (self.song(run[i - 2]), song_a, song_b));
                        let after =
                            (i + 1 < run.len()).then(|| (song_a, song_b, self.song(run[i + 1])));
                        let gram = before
                            .filter(|&g| replayed(g))
                            .or_else(|| after.filter(|&g| replayed(g)));
                        if gram.is_some() {
                            grade *= f64::from(REPLAY_FACTOR);
                        }
                        // A replayed sequence is one session however often it played.
                        let session_id = match gram {
                            Some(g) => GRAM_SESSION_BASE + gram_id(g),
                            None => IMPORT_SESSION_BASE + r as i64,
                        };
                        let value = grade * self.clock.factor(song_a, song_b, b.l.started_at_ms);
                        self.add(
                            a,
                            b,
                            session_id,
                            value,
                            false,
                            true,
                            b.l.started_at_ms,
                            local_day(run[0].l.started_at_ms),
                            next,
                        );
                    }
                }
                end =
                    b.l.started_at_ms
                        .wrapping_add(self.track(b).duration_ms.unwrap_or(DEFAULT_DURATION_MS));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        a: Known,
        b: Known,
        session: i64,
        value: f64,
        smart: bool,
        imported: bool,
        at: i64,
        day: i64,
        ordered: bool,
    ) {
        let (song_a, song_b) = (self.song(a), self.song(b));
        let p = self
            .pairs
            .get_or_insert_with(key(song_a, song_b), PairAcc::default);
        if !smart && !ordered {
            p.chosen
                .get_or_insert_with(SessionBest::default)
                .best(session, value, at);
        }
        if imported {
            if p.imported_sessions().best(session, value, at) {
                p.days.add(day);
            }
        } else if smart {
            p.smart.best(session, value, at);
        } else if p.own.best(session, value, at) {
            p.days.add(day);
        }
        if smart {
            p.weight_smart += value;
            p.squares_smart += value * value;
        } else {
            p.weight_own += value;
            p.squares_own += value * value;
        }
        let from = &self.infos[a.info].artists;
        let to = &self.infos[b.info].artists;
        for &x in from {
            for &y in to {
                if x == y {
                    continue;
                }
                let q = self
                    .artist_pairs
                    .get_or_insert_with(key(x, y), PairAcc::default);
                if imported {
                    q.imported_sessions().best(session, value, at);
                } else if smart {
                    q.smart.best(session, value, 0);
                } else {
                    q.own.best(session, value, 0);
                }
            }
        }
    }

    /// `deviceGrade`: the positive grade of A → B for an on-device listen B, before decay.
    fn device_grade(&self, a: Known, b: Known, after_rejection: bool, auto_streak: i32) -> f64 {
        let bl = b.l;
        match bl.start {
            PersonalStart::Queued => return f64::from(PICK_QUEUE),
            PersonalStart::Pick => {
                return if bl.for_you || bl.surface == Some(PickSurface::ForYou) {
                    f64::from(FOR_YOU)
                } else if bl.surface == Some(PickSurface::Queue) {
                    f64::from(PICK_QUEUE)
                } else if bl.surface.is_none() {
                    f64::from(PICK_UNKNOWN)
                } else {
                    f64::from(PICK)
                };
            }
            _ => {}
        }
        if !bl.completed {
            return 0.0;
        }
        let smart = if bl.smart_sourced {
            f64::from(SMART_FACTOR)
        } else {
            1.0
        };
        // A song the listener stopped skipping at: chosen by skipping (E4's positive half).
        if after_rejection {
            return f64::from(PICK_QUEUE) * smart;
        }
        let track = self.track(b);
        let length = match track.duration_ms {
            Some(d) if d > 0 => kt::min_f64(1.0, d as f64 / SHORT_TRACK_MS as f64),
            _ => 1.0,
        };
        let attention = if bl.start == PersonalStart::Auto && auto_streak > ATTENTION_FREE {
            // Double.pow(Int) is Math.pow(this, n.toDouble()): see the module notes.
            kt::pow(
                f64::from(ATTENTION_DECAY),
                f64::from(auto_streak - ATTENTION_FREE),
            )
        } else {
            1.0
        };
        let album = if bl.shuffle_off && bl.album_parent && album_next(self.track(a), track) {
            f64::from(ALBUM_FACTOR)
        } else {
            1.0
        };
        f64::from(ACCEPT) * smart * length * attention * album
    }

    fn jar_steps(&self, k: i64, p: &PairAcc, smart_kind: i32) -> f64 {
        let a = key_from(k);
        let b_song = key_to(k);
        let mut steps = Vec::new();
        for (_, v, at) in p.own.entries() {
            steps.push(JarStep {
                at_ms: at,
                value: v,
                kind: JAR_OWN,
            });
        }
        for (_, v, at) in p.smart.entries() {
            steps.push(JarStep {
                at_ms: at,
                value: v,
                kind: smart_kind,
            });
        }
        for (_, v, at) in p.rejected.entries() {
            steps.push(JarStep {
                at_ms: at,
                value: v,
                kind: JAR_REJECT,
            });
        }
        let clock = &self.clock;
        kt::coerce_in_f64(
            jar_fold(&steps, &|t| clock.factor(a, b_song, t)),
            JAR_LOW,
            JAR_HIGH,
        )
    }

    /// `jarOf`: every session of either source folded in time order on the anchor's clock.
    fn jar_of(&self, k: i64, p: &PairAcc) -> f64 {
        self.jar_steps(k, p, JAR_SMART)
    }

    /// `shownJarOf`: [jar_of] with SMART's positives as the listener's own (display only).
    fn shown_jar_of(&self, k: i64, p: &PairAcc) -> f64 {
        self.jar_steps(k, p, JAR_OWN)
    }

    fn pack(
        &self,
        songs: usize,
        skips: Vec<f32>,
        affinity_strength: Vec<f32>,
        affinity_sessions: Vec<u8>,
        is_empty: bool,
    ) -> PersonalModel {
        let mut out = vec![0.0f32; songs];
        let mut squares = vec![0.0f64; songs];
        let mut inbound = vec![0.0f32; songs];
        let mut total = 0.0f64;
        for (&k, p) in self.pairs.iter() {
            let (a, b) = (key_from(k) as usize, key_to(k) as usize);
            let cap = smart_cap(p);
            let w = weight_of(p);
            out[a] += w as f32;
            squares[a] += p.squares_own + cap * cap * p.squares_smart;
            inbound[b] += w as f32;
            total += w;
        }
        let effective: Vec<f32> = (0..songs)
            .map(|a| {
                if squares[a] > 0.0 {
                    (f64::from(out[a]) * f64::from(out[a]) / squares[a]) as f32
                } else {
                    0.0
                }
            })
            .collect();
        let mut shown_out = vec![0.0f32; songs];
        let mut shown_squares = vec![0.0f64; songs];
        let mut shown_in = vec![0.0f32; songs];
        let mut shown_total = 0.0f64;
        for (&k, p) in self.pairs.iter() {
            let (a, b) = (key_from(k) as usize, key_to(k) as usize);
            let w = p.weight_own + p.weight_smart;
            shown_out[a] += w as f32;
            shown_squares[a] += p.squares_own + p.squares_smart;
            shown_in[b] += w as f32;
            shown_total += w;
        }
        let shown_effective: Vec<f32> = (0..songs)
            .map(|a| {
                if shown_squares[a] > 0.0 {
                    (f64::from(shown_out[a]) * f64::from(shown_out[a]) / shown_squares[a]) as f32
                } else {
                    0.0
                }
            })
            .collect();
        // Keep only links that can change a term: two own sessions or two rejecting sessions.
        let mut by_source: HashMap<i32, Vec<(i32, i64)>> = HashMap::new();
        for (&k, p) in self.pairs.iter() {
            if (p.own.size() as i32) < MIN_SESSIONS && (p.rejected.size() as i32) < MIN_SESSIONS {
                continue;
            }
            by_source
                .entry(key_from(k))
                .or_default()
                .push((key_to(k), k));
        }
        let pair = |k: i64| self.pairs.get(&k);
        let mut start = vec![0i32; songs + 1];
        let mut kept: Vec<(i32, i64)> = Vec::new();
        for (a, slot) in start.iter_mut().enumerate().take(songs) {
            *slot = kept.len() as i32;
            let Some(list) = by_source.get_mut(&(a as i32)) else {
                continue;
            };
            let rank = |k: i64| pair(k).map_or(0.0, |p| positive(p) + p.rejected.sum());
            list.sort_by(|x, y| java_double_compare(rank(y.1), rank(x.1)).then(x.0.cmp(&y.0)));
            let mut top: Vec<(i32, i64)> = list.iter().take(TOP_PER_SONG).copied().collect();
            top.sort_by_key(|link| link.0);
            kept.extend(top);
        }
        start[songs] = kept.len() as i32;
        // Display only: pairs not kept above that the Statistics page may show.
        let mut extras: Vec<i64> = Vec::new();
        for (&k, p) in self.pairs.iter() {
            if p.own.size() as i32 >= MIN_SESSIONS || p.rejected.size() as i32 >= MIN_SESSIONS {
                continue;
            }
            if (p.chosen.as_ref().map_or(0, SessionBest::size) + p.smart.size())
                < D1_SESSIONS as usize
            {
                continue;
            }
            if shown_sessions(p) >= D1_SESSIONS as usize {
                extras.push(k);
            }
        }
        let mut artist_by_source: HashMap<i32, Vec<(i32, i64)>> = HashMap::new();
        for (&k, p) in self.artist_pairs.iter() {
            if (p.own.size() as i32) < MIN_SESSIONS {
                continue;
            }
            artist_by_source
                .entry(key_from(k))
                .or_default()
                .push((key_to(k), k));
        }
        let artist_pair = |k: i64| self.artist_pairs.get(&k);
        let mut artist_start = vec![0i32; self.artist_count + 1];
        let mut artist_kept: Vec<(i32, i64)> = Vec::new();
        for (x, slot) in artist_start.iter_mut().enumerate().take(self.artist_count) {
            *slot = artist_kept.len() as i32;
            let Some(list) = artist_by_source.get_mut(&(x as i32)) else {
                continue;
            };
            let rank = |k: i64| artist_pair(k).map_or(0.0, positive);
            list.sort_by(|p, q| java_double_compare(rank(q.1), rank(p.1)).then(p.0.cmp(&q.0)));
            let mut top: Vec<(i32, i64)> = list.iter().take(TOP_PER_ARTIST).copied().collect();
            top.sort_by_key(|link| link.0);
            artist_kept.extend(top);
        }
        artist_start[self.artist_count] = artist_kept.len() as i32;
        // Tracks by id hash: distinct by hash (first wins), sorted stably.
        let mut tracks: Vec<(i64, &TrackId)> = Vec::new();
        let mut seen_hashes: HashSet<i64> = HashSet::new();
        for t in self.library {
            let h = hash(t.id.as_str());
            if seen_hashes.insert(h) {
                tracks.push((h, &t.id));
            }
        }
        tracks.sort_by_key(|t| t.0);
        let info_of = |id: &TrackId| self.by_id.get(id).map(|&i| &self.infos[i]);
        let mut track_artist_start = vec![0i32; tracks.len() + 1];
        let mut track_artist_list: Vec<i32> = Vec::new();
        for (i, t) in tracks.iter().enumerate() {
            track_artist_start[i] = track_artist_list.len() as i32;
            if let Some(info) = info_of(t.1) {
                track_artist_list.extend_from_slice(&info.artists);
            }
        }
        track_artist_start[tracks.len()] = track_artist_list.len() as i32;

        let kept_pairs: Vec<&PairAcc> = kept
            .iter()
            .map(|&(_, k)| pair(k).expect("kept keys come from the table"))
            .collect();
        let extra_pairs: Vec<&PairAcc> = extras
            .iter()
            .map(|&k| pair(k).expect("extra keys come from the table"))
            .collect();
        let artist_pairs: Vec<&PairAcc> = artist_kept
            .iter()
            .map(|&(_, k)| artist_pair(k).expect("kept keys come from the table"))
            .collect();
        let sessions_u8 = |n: usize| n.min(255) as u8;

        PersonalModel {
            song_count: songs as i32,
            track_hashes: tracks.iter().map(|t| t.0).collect(),
            track_song: tracks
                .iter()
                .map(|t| info_of(t.1).map_or(-1, |i| i.song))
                .collect(),
            track_artist_start,
            track_artist_list,
            edge_start: start,
            edge_to: kept.iter().map(|k| k.0).collect(),
            edge_positive: kept_pairs
                .iter()
                .map(|p| half(positive(p) as f32))
                .collect(),
            edge_own: kept_pairs
                .iter()
                .map(|p| half(p.own.sum() as f32))
                .collect(),
            edge_sessions: kept_pairs
                .iter()
                .map(|p| sessions_u8(p.own.size()))
                .collect(),
            edge_chosen_sessions: kept_pairs
                .iter()
                .map(|p| sessions_u8(p.chosen.as_ref().map_or(0, SessionBest::size)))
                .collect(),
            edge_shown_sessions: kept_pairs
                .iter()
                .map(|p| sessions_u8(shown_sessions(p)))
                .collect(),
            edge_shown_jar: kept
                .iter()
                .zip(&kept_pairs)
                .map(|(k, p)| half(self.shown_jar_of(k.1, p) as f32))
                .collect(),
            edge_shown_weight: kept_pairs
                .iter()
                .map(|p| half((p.weight_own + p.weight_smart) as f32))
                .collect(),
            shown_out_weight: shown_out,
            shown_out_effective: shown_effective,
            shown_in_weight: shown_in,
            shown_total_weight: shown_total as f32,
            extra_from: extras.iter().map(|&k| key_from(k)).collect(),
            extra_to: extras.iter().map(|&k| key_to(k)).collect(),
            extra_sessions: extra_pairs
                .iter()
                .map(|p| sessions_u8(shown_sessions(p)))
                .collect(),
            extra_rejections: extra_pairs
                .iter()
                .map(|p| sessions_u8(p.rejected.size()))
                .collect(),
            extra_jar: extras
                .iter()
                .zip(&extra_pairs)
                .map(|(&k, p)| half(self.shown_jar_of(k, p) as f32))
                .collect(),
            extra_weight: extra_pairs
                .iter()
                .map(|p| half((p.weight_own + p.weight_smart) as f32))
                .collect(),
            edge_negative: kept_pairs
                .iter()
                .map(|p| half(p.rejected.sum() as f32))
                .collect(),
            edge_negative_sessions: kept_pairs
                .iter()
                .map(|p| sessions_u8(p.rejected.size()))
                .collect(),
            edge_jar: kept
                .iter()
                .zip(&kept_pairs)
                .map(|(k, p)| half(self.jar_of(k.1, p) as f32))
                .collect(),
            edge_days: kept_pairs
                .iter()
                .map(|p| sessions_u8(p.days.size()))
                .collect(),
            edge_weight: kept_pairs
                .iter()
                .map(|p| half(weight_of(p) as f32))
                .collect(),
            out_weight: out,
            out_effective: effective,
            in_weight: inbound,
            total_weight: total as f32,
            early_skips: skips,
            affinity_strength,
            affinity_sessions,
            artist_start,
            artist_to: artist_kept.iter().map(|k| k.0).collect(),
            artist_positive: artist_pairs
                .iter()
                .map(|p| half(positive(p) as f32))
                .collect(),
            artist_sessions: artist_pairs
                .iter()
                .map(|p| sessions_u8(p.own.size()))
                .collect(),
            is_empty,
        }
    }
}

/// `shownSessions`: distinct sessions of the chosen and SMART evidence together.
fn shown_sessions(p: &PairAcc) -> usize {
    let mut ids: HashSet<i64> = HashSet::new();
    if let Some(chosen) = &p.chosen {
        for (id, _, _) in chosen.entries() {
            ids.insert(id);
        }
    }
    for (id, _, _) in p.smart.entries() {
        ids.insert(id);
    }
    ids.len()
}

/// `positive(PairAcc)`: the listener's own session strength plus SMART's own, at most a quarter.
fn positive(p: &PairAcc) -> f64 {
    let own = p.own.sum();
    own + kt::min_f64(p.smart.sum(), f64::from(SMART_SHARE) * own)
}

fn smart_cap(p: &PairAcc) -> f64 {
    if p.weight_smart > 0.0 {
        kt::min_f64(1.0, f64::from(SMART_SHARE) * p.weight_own / p.weight_smart)
    } else {
        0.0
    }
}

/// `weightOf`: the pair's occurrence weight for the lift filter, SMART's own capped.
fn weight_of(p: &PairAcc) -> f64 {
    p.weight_own + smart_cap(p) * p.weight_smart
}

fn sorted_distinct(values: impl Iterator<Item = i64>) -> Vec<i64> {
    let mut seen = HashSet::new();
    let mut out: Vec<i64> = values.filter(|v| seen.insert(*v)).collect();
    out.sort_unstable();
    out
}

fn sorted_distinct_i32(values: impl Iterator<Item = i32>) -> Vec<i32> {
    let mut seen = HashSet::new();
    let mut out: Vec<i32> = values.filter(|v| seen.insert(*v)).collect();
    out.sort_unstable();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_hash_runs_over_utf16_units() {
        // FNV-1a 64 of the empty string is the offset basis.
        assert_eq!(hash("") as u64, 0xcbf2_9ce4_8422_2325);
        assert_eq!(hash("a") as u64, 0xaf63_dc4c_8601_ec8c);
        // A character above U+FFFF is two code units.
        let mut h: i64 = -0x340d_631b_7bdd_dcdb;
        for unit in [0xd83cu16, 0xdfb5] {
            h ^= i64::from(unit);
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        assert_eq!(hash("\u{1F3B5}"), h);
    }

    #[test]
    fn half_rounds_ties_up_and_saturates() {
        assert_eq!(unhalf(half(1.0)), 1.0);
        assert_eq!(unhalf(half(6.0)), 6.0);
        assert_eq!(half(1e9), 0x7bff);
        assert_eq!(half(-1e9), 0xfbff);
        assert_eq!(half(f32::NAN), 0x7bff);
        assert_eq!(half(1e-9), 0);
        // 1 + 2^-11 lies halfway between two halves: the Kotlin store rounds it up.
        assert_eq!(half(1.0 + 1.0 / 2048.0), 0x3c01);
        assert_eq!(unhalf(0x0001), HALF_SUBNORMAL);
        assert_eq!(unhalf(half(-1.8)), -1.799_804_7);
    }
}
