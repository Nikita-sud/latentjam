// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `JourneySequencer` against the golden's traced calls (see `lj_smart::golden::journey_check`).
//! Skips (passes with a note) when the folder is absent. The exact check rebuilds descriptors
//! with the adapter for thousands of tracks, so it runs in release builds only; debug builds run
//! the structural check.

use std::collections::{BTreeMap, HashMap};

use lj_smart::golden::journey_check::{
    artist_keys, check_scenario, structural_check, ArtistRule, CallCheck, DescriptorSource,
    PreparedLibrary,
};
use lj_smart::golden::{CallKind, Golden};

#[test]
fn artist_key_stand_ins_split_as_documented() {
    assert_eq!(
        artist_keys(Some("  Collins and Harlan "), ArtistRule::SameCredit),
        ["collins and harlan"]
    );
    assert_eq!(
        artist_keys(Some("Collins and Harlan"), ArtistRule::CreditParts),
        ["collins and harlan", "collins", "harlan"]
    );
    assert_eq!(
        artist_keys(Some("Baker/Lipstate/Sims"), ArtistRule::CreditParts),
        ["baker/lipstate/sims", "baker", "lipstate", "sims"]
    );
    assert_eq!(
        artist_keys(
            Some("Chris Brown, Frank Gratowsky, & William Winant"),
            ArtistRule::CreditParts
        ),
        [
            "chris brown, frank gratowsky, & william winant",
            "chris brown",
            "frank gratowsky",
            "william winant"
        ]
    );
    assert!(artist_keys(Some("  "), ArtistRule::CreditParts).is_empty());
    assert!(artist_keys(None, ArtistRule::SameCredit).is_empty());
}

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
    same_credit: usize,
    credit_parts: usize,
    both: usize,
    with_from: usize,
}

#[test]
fn journey_order_against_the_traced_calls() {
    let Some(g) = Golden::locate() else {
        eprintln!("note: the SMART golden folder is absent (set LJ_SMART_GOLDEN); skipped");
        return;
    };
    let exact = !cfg!(debug_assertions);
    let source = if exact {
        DescriptorSource::shipped()
    } else {
        None
    };
    if exact && source.is_none() {
        eprintln!("note: the knowledge pack or entity index is missing; exact check skipped");
    }
    if let Some(s) = &source {
        eprintln!("descriptor assets loaded; adapter: {}", s.has_adapter());
    }
    let mut checks: Vec<(String, CallCheck)> = Vec::new();
    let mut prepared_cache: HashMap<String, PreparedLibrary> = HashMap::new();
    for replay in g.stream().expect("stream") {
        let replay = replay.unwrap_or_else(|e| panic!("{e}"));
        if replay.traces.is_empty() {
            continue;
        }
        let prepared = match &source {
            None => None,
            Some(src) => {
                let key = format!(
                    "{}|{}",
                    replay.scenario.files.audio.path, replay.scenario.files.text.path
                );
                if !prepared_cache.contains_key(&key) {
                    let p = PreparedLibrary::prepare(&g, &replay, src)
                        .unwrap_or_else(|e| panic!("{e}"));
                    eprintln!(
                        "{}: descriptors from the pack {}, from the adapter {}",
                        replay.scenario.library, p.from_pack, p.from_adapter
                    );
                    prepared_cache.insert(key.clone(), p);
                }
                prepared_cache.get(&key)
            }
        };
        for c in check_scenario(&replay, prepared) {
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
            t.same_credit += c.exact_same_credit.is_some() as usize;
            t.credit_parts += c.exact_credit_parts.is_some() as usize;
            t.both += (c.exact_same_credit.is_some() && c.exact_credit_parts.is_some()) as usize;
            t.with_from +=
                (c.exact_same_credit == Some(true) || c.exact_credit_parts == Some(true)) as usize;
        }
        if exact && (c.exact_same_credit.is_none() || c.exact_credit_parts.is_none()) {
            failures.push(format!(
                "{scenario} seq {}: same-credit {:?}, credit-parts {:?}, structural {}",
                c.seq, c.exact_same_credit, c.exact_credit_parts, c.structural
            ));
        }
    }
    for (k, t) in &tallies {
        eprintln!(
            "{k}: {} calls; structural {}; exact same-credit {}, credit-parts {}, both {}; matched only with from {}",
            t.calls, t.structural, t.same_credit, t.credit_parts, t.both, t.with_from
        );
    }
    for f in failures.iter().take(40) {
        eprintln!("not exact: {f}");
    }
    let all = &tallies["all"];
    assert_eq!(all.calls, 253);
    assert_eq!(
        all.structural, 253,
        "every traced call keeps the journey's window structure"
    );
}
