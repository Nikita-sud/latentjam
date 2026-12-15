// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The journey order's window structure checked against the golden (test support).
//!
//! A traced call's trace gives each pick's `position`, its index in the chain before
//! `JourneySequencer.order`; the call's `out.ids` are the order after it. So the chain is the
//! picks sorted by position, and in every window of [`WINDOW_SIZE`] the journey keeps the same
//! tracks, the last one in place, and the first one too unless the walk continued from the seed.
//!
//! This check needs no vectors and runs in debug builds. That the order is exactly the Kotlin's is
//! checked by the engine's golden replay (`tests/engine_golden.rs`), which compares every call's
//! ids and every traced pick's chain position.

use std::collections::HashMap;

use super::model::CallKind;
use super::stream::ScenarioReplay;
use crate::chain::journey::WINDOW_SIZE;

/// What one call's check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallCheck {
    /// The call's `seq`.
    pub seq: i64,
    /// Its kind.
    pub kind: CallKind,
    /// Whether it had companion groups.
    pub companions: bool,
    /// Whether the artist term was on (`artistRunPenalty > 0`).
    pub artist_term: bool,
    /// Every window keeps its tracks and its last (and, without `from`, first) track.
    pub structural: bool,
    /// The structural check needed the continued-walk exemption of the first pick.
    pub structural_needs_from: bool,
}

/// Every traced call of `replay` that has a full trace, checked.
pub fn check_scenario(replay: &ScenarioReplay) -> Vec<CallCheck> {
    let mut traces: HashMap<i64, Vec<(i32, &str)>> = HashMap::new();
    for t in &replay.traces {
        traces.entry(t.seq).or_default().push((t.position, &t.pick));
    }
    let mut out = Vec::new();
    for call in &replay.calls {
        let Some(mut picks) = traces.remove(&call.call.seq) else {
            continue;
        };
        picks.sort();
        if picks.len() != call.call.out.ids.len() {
            continue;
        }
        let chain: Vec<&str> = picks.iter().map(|p| p.1).collect();
        let expected: Vec<&str> = call.call.out.ids.iter().map(String::as_str).collect();
        let (structural, needs_from) = structural_check(&chain, &expected);
        out.push(CallCheck {
            seq: call.call.seq,
            kind: call.call.kind,
            companions: !call.call.companion_groups.is_empty(),
            artist_term: replay.scenario.engine_config.artist_run_penalty > 0.0,
            structural,
            structural_needs_from: needs_from,
        });
    }
    out
}

/// Every window keeps its tracks and its last track, and its first unless the walk continued
/// (only window 0's first may move then). Returns (passes, needed the exemption).
pub fn structural_check(chain: &[&str], expected: &[&str]) -> (bool, bool) {
    if chain.len() != expected.len() {
        return (false, false);
    }
    let mut needs_from = false;
    for (w, (a, b)) in chain
        .chunks(WINDOW_SIZE)
        .zip(expected.chunks(WINDOW_SIZE))
        .enumerate()
    {
        let mut sa = a.to_vec();
        let mut sb = b.to_vec();
        sa.sort_unstable();
        sb.sort_unstable();
        if sa != sb {
            return (false, false);
        }
        if a.len() < 4 {
            if a != b && w > 0 {
                return (false, false);
            }
            continue;
        }
        if a[a.len() - 1] != b[b.len() - 1] {
            return (false, false);
        }
        if a[0] != b[0] {
            if w == 0 {
                needs_from = true;
            } else {
                return (false, false);
            }
        }
    }
    (true, needs_from)
}
