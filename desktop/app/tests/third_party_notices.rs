// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// THIRD-PARTY-LICENSES.md and THIRD-PARTY-NOTICES.txt, which the packages ship, are written by
// tools/third_party_licenses.py from Cargo.lock and the crates' sources. These tests fail when
// Cargo.lock has changed since they were written, and when a crate of the list has no text in the
// notices. They read the files only: no Python, no network, the same on every system.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const LIST: &str = "THIRD-PARTY-LICENSES.md";
const NOTICES: &str = "THIRD-PARTY-NOTICES.txt";
const REGENERATE: &str =
    "run `python3 tools/third_party_licenses.py` in desktop/ and commit the two files it writes";

fn desktop() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("app/ sits in desktop/")
        .to_path_buf()
}

/// A file of desktop/ with LF line ends, whatever the checkout did to them.
fn read(name: &str) -> String {
    std::fs::read_to_string(desktop().join(name))
        .unwrap_or_else(|e| panic!("{name}: {e}"))
        .replace("\r\n", "\n")
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The references to texts in a line: `[A]` and `[T12]`.
fn refs(line: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find('[') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find(']') else { break };
        let inner = &rest[..end];
        let is_text = inner == "A"
            || (inner.len() > 1
                && inner.starts_with('T')
                && inner[1..].bytes().all(|b| b.is_ascii_digit()));
        if is_text {
            found.push(format!("[{inner}]"));
        }
    }
    found
}

/// The part of `text` from the line `from` up to the line `to`.
fn part<'a>(text: &'a str, from: &str, to: &str) -> &'a str {
    let start = text
        .find(&format!("\n{from}\n"))
        .unwrap_or_else(|| panic!("{NOTICES} has no heading {from:?}"));
    let end = text[start..]
        .find(&format!("\n{to}\n"))
        .unwrap_or_else(|| panic!("{NOTICES} has no heading {to:?}"));
    &text[start..start + end]
}

/// The crates of a part of the notices (`== name version` lines) with the texts their entry names.
fn entries(part: &str) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    for block in part.split("\n\n") {
        let block = block.trim_start_matches('\n');
        let Some(head) = block.strip_prefix("== ") else {
            continue;
        };
        let (name, body) = block.split_once('\n').unwrap_or((head, ""));
        let name = name.trim_start_matches("== ").to_string();
        let texts = body.lines().flat_map(refs).collect();
        assert!(
            out.insert(name.clone(), texts).is_none(),
            "{name} is in {NOTICES} twice"
        );
    }
    out
}

/// The crates in the list's table "Linked into the binary", as `name version`.
fn linked_in_list() -> BTreeSet<String> {
    let list = read(LIST);
    let table = list
        .split("\n## ")
        .find(|s| s.starts_with("Linked into the binary\n"))
        .unwrap_or_else(|| panic!("{LIST} has no table of linked crates"));
    table
        .lines()
        .filter(|l| l.starts_with("| ") && !l.starts_with("| Crate |"))
        .map(|l| {
            let cells: Vec<&str> = l.split('|').map(str::trim).collect();
            format!("{} {}", cells[1], cells[2])
        })
        .collect()
}

#[test]
fn the_notices_were_written_from_this_cargo_lock() {
    let lock = std::fs::read(desktop().join("Cargo.lock")).expect("Cargo.lock");
    let mut lf = Vec::with_capacity(lock.len());
    for (i, &b) in lock.iter().enumerate() {
        if !(b == b'\r' && lock.get(i + 1) == Some(&b'\n')) {
            lf.push(b);
        }
    }
    let stamp = format!("from Cargo.lock (FNV-1a 64 {:016x})", fnv1a64(&lf));
    assert!(
        read(NOTICES).contains(&stamp),
        "Cargo.lock has changed since {NOTICES} was written ({stamp} is not in it): {REGENERATE}"
    );
}

#[test]
fn every_crate_in_the_program_has_its_texts() {
    let notices = read(NOTICES);
    let linked = entries(part(
        &notices,
        "1. CRATES LINKED INTO THE PROGRAM",
        "2. BUILD-TIME CRATES WHOSE OUTPUT IS COMPILED INTO THE PROGRAM",
    ));
    let generated = entries(part(
        &notices,
        "2. BUILD-TIME CRATES WHOSE OUTPUT IS COMPILED INTO THE PROGRAM",
        "3. NOT SHIPPED",
    ));
    let index = part(&notices, "1. CRATES LINKED INTO THE PROGRAM", "6. TEXTS");
    let texts = &notices[notices.find("\n6. TEXTS\n").expect("part 6")..];

    let listed = linked_in_list();
    let in_notices: BTreeSet<String> = linked.keys().cloned().collect();
    assert_eq!(
        listed, in_notices,
        "{LIST} and {NOTICES} name different crates: {REGENERATE}"
    );
    assert!(
        listed.len() > 100,
        "only {} linked crates read",
        listed.len()
    );

    // Each text is printed once, under a rule, as "[Tn] Used by:".
    let rule = "-".repeat(100);
    let mut defined = BTreeSet::new();
    let lines: Vec<&str> = texts.lines().collect();
    for pair in lines.windows(2) {
        if pair[0] == rule {
            if let Some(id) = refs(pair[1]).first().filter(|_| pair[1].starts_with('[')) {
                assert!(
                    defined.insert(id.clone()),
                    "{id} is printed twice in {NOTICES}"
                );
            }
        }
    }
    assert!(
        defined.contains("[A]"),
        "the Apache License 2.0 is not printed"
    );

    for (name, ids) in linked.iter().chain(&generated) {
        assert!(!ids.is_empty(), "{name} has no licence text in {NOTICES}");
        for id in ids {
            assert!(
                defined.contains(id),
                "{name} points to {id}, which is not printed"
            );
        }
    }
    let used: BTreeSet<String> = index.lines().flat_map(refs).collect();
    for id in &defined {
        assert!(
            used.contains(id),
            "{id} is printed but no entry points to it"
        );
    }
}
