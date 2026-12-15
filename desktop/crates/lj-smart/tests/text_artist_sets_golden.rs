// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of ArtistSetsGoldenTest.kt (core/smart androidHostTest, `smart.text`): parity with the
//! research reference artist_sets.py on its hashed hard cases, 3,000 real credits against the
//! shipped known list, and normalize() of tricky strings; with and without the as2 rules. The
//! fixtures are read from the Kotlin test resources in place.

mod text_support;

use lj_smart::text::artist_sets::{self, KnownArtistTable, KnownArtists, KnownByKey};
use text_support::{gzip_lines, smart_resource, unescape_field};

fn golden(name: &str) -> Vec<Vec<String>> {
    gzip_lines(&smart_resource(name))
        .into_iter()
        .filter(|l| !l.is_empty())
        .map(|l| l.split('\t').map(str::to_string).collect())
        .collect()
}

fn keys(field: &str) -> Vec<i64> {
    if field.is_empty() {
        Vec::new()
    } else {
        field.split(',').map(|k| k.parse().expect("key")).collect()
    }
}

fn sorted(mut v: Vec<i64>) -> Vec<i64> {
    v.sort_unstable();
    v
}

fn check(lines: &[Vec<String>], kind: &str, known: &dyn KnownArtists, as2: bool) -> usize {
    let mut n = 0;
    for f in lines.iter().filter(|f| f[0] == kind) {
        let set = artist_sets::parse(
            Some(&unescape_field(&f[1])),
            Some(&unescape_field(&f[2])),
            known,
            None,
            None,
            as2,
        );
        assert_eq!(
            set.artists,
            keys(&f[3]),
            "{kind} '{}' / '{}' {:?}",
            f[1],
            f[2],
            set.rules
        );
        assert_eq!(
            sorted(set.featured.clone()),
            sorted(keys(&f[4])),
            "{kind} featured '{}'",
            f[1]
        );
        n += 1;
    }
    n
}

fn list_of(lines: &[Vec<String>]) -> Vec<(i64, i64)> {
    lines
        .iter()
        .filter(|f| f[0] == "list")
        .map(|f| (f[1].parse().expect("key"), f[2].parse().expect("key")))
        .collect()
}

fn known_table() -> KnownArtistTable {
    KnownArtistTable::parse(smart_resource("artist_known.bin")).expect("known table")
}

#[test]
fn hard_cases_match_the_reference() {
    let lines = golden("artist_sets_golden.tsv.gz");
    let map = list_of(&lines);
    let known = KnownByKey(|k| map.iter().find(|e| e.0 == k).map(|e| e.1));
    assert_eq!(check(&lines, "case", &known, false), 47);
}

#[test]
fn real_credits_match_the_reference_on_the_known_list() {
    let lines = golden("artist_sets_golden.tsv.gz");
    assert_eq!(check(&lines, "real", &known_table(), false), 3000);
}

#[test]
fn normalize_matches_the_reference() {
    let lines = golden("artist_sets_golden.tsv.gz");
    let mut n = 0;
    for f in lines.iter().filter(|f| f[0] == "norm") {
        let want = unescape_field(f.get(2).map_or("", String::as_str));
        assert_eq!(
            artist_sets::normalize(Some(&unescape_field(&f[1]))),
            want,
            "normalize '{}'",
            f[1]
        );
        n += 1;
    }
    assert!(n >= 30);
}

#[test]
fn as2_hard_cases_match_the_reference() {
    let lines = golden("artist_sets_golden_as2.tsv.gz");
    let map = list_of(&lines);
    let known = KnownByKey(|k| map.iter().find(|e| e.0 == k).map(|e| e.1));
    assert_eq!(check(&lines, "case", &known, true), 47);
}

#[test]
fn as2_real_credits_match_the_reference_on_the_known_list() {
    let lines = golden("artist_sets_golden_as2.tsv.gz");
    assert_eq!(check(&lines, "real", &known_table(), true), 3000);
}
