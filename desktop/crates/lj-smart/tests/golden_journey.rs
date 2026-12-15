// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `JourneySequencer`'s window structure against the golden's traced calls (see
//! `lj_smart::golden::journey_check`); the exact order is the engine golden replay's to check.
//! Skips (passes with a note) when the folder is absent.

use std::collections::BTreeMap;

use lj_smart::golden::journey_check::{check_scenario, structural_check, CallCheck};
use lj_smart::golden::{CallKind, Golden};

#[test]
fn structural_check_reads_windows() {
    let chain: Vec<String> = (0..14).map(|i| i.to_string()).collect();
    let chain: Vec<&str> = chain.iter().map(String::as_str).collect();
    let mut moved = chain.clone();
    moved.swap(3, 7);
    assert_eq!(structural_check(&chain, &moved), (true, false));
    let mut first = chain.clone();
    first.swap(0, 4);
    assert_eq!(structural_check(&chain, &first), (true, true));
    let mut last = chain.clone();
    last.swap(10, 11);
    assert_eq!(structural_check(&chain, &last), (false, false));
    let mut across = chain.clone();
    across.swap(5, 12);
    assert_eq!(structural_check(&chain, &across), (false, false));
}

#[derive(Default, Debug)]
struct Tally {
    calls: usize,
    structural: usize,
    needs_from: usize,
}

#[test]
fn journey_order_keeps_its_windows_in_every_traced_call() {
    let Some(g) = Golden::locate() else {
        eprintln!("note: the SMART golden folder is absent (set LJ_SMART_GOLDEN); skipped");
        return;
    };
    let mut checks: Vec<(String, CallCheck)> = Vec::new();
    for replay in g.stream().expect("stream") {
        let replay = replay.unwrap_or_else(|e| panic!("{e}"));
        for c in check_scenario(&replay) {
            checks.push((replay.scenario.scenario.clone(), c));
        }
    }
    let mut tallies: BTreeMap<String, Tally> = BTreeMap::new();
    let mut failures = Vec::new();
    for (scenario, c) in &checks {
        let kind = match c.kind {
            CallKind::SmartQueue => "smartQueue",
            CallKind::ContinueSmartQueue => "continue",
        };
        let key = format!(
            "{kind}{}{}",
            if c.companions { " +companions" } else { "" },
            if c.artist_term {
                ""
            } else {
                " (no artist term)"
            }
        );
        for k in [key, "all".to_string()] {
            let t = tallies.entry(k).or_default();
            t.calls += 1;
            t.structural += c.structural as usize;
            t.needs_from += c.structural_needs_from as usize;
        }
        if !c.structural {
            failures.push(format!("{scenario} seq {}", c.seq));
        }
    }
    for (k, t) in &tallies {
        eprintln!(
            "{k}: {} calls; structural {}; first pick moved by a continued walk {}",
            t.calls, t.structural, t.needs_from
        );
    }
    for f in failures.iter().take(40) {
        eprintln!("not structural: {f}");
    }
    let all = &tallies["all"];
    assert_eq!(all.calls, 253);
    assert_eq!(
        all.structural, 253,
        "every traced call keeps the journey's window structure"
    );
}
