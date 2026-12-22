// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of ArtistKnowledgePackParityTest.kt (core/smart androidHostTest, `smart.text`): cross-checks
//! the readers against the Python builders that write the assets. The fixtures are not committed:
//! `ARTIST_PACK_PARITY` names a directory with `artist_knowledge.bin` and `cases.tsv` (artist name,
//! comma-separated entity ids, expected vector or nothing); `ARTIST_ADAPTER_PARITY` one with
//! `artist_adapter.bin` and `cases.tsv` (input vector, expected output). The tests are
//! ignored: run each with its variable set and `-- --ignored`.

use std::path::PathBuf;

use lj_analysis::text::KnowledgePack;
use lj_smart::text::ArtistAdapter;

fn fixture(variable: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(variable).unwrap_or_else(|| panic!("{variable} is not set")))
}

fn floats(field: &str) -> Vec<f32> {
    field
        .split(',')
        .map(|v| v.parse().expect("float"))
        .collect()
}

fn cosine(expected: &[f32], actual: &[f32]) -> f64 {
    expected
        .iter()
        .zip(actual)
        .map(|(e, a)| f64::from(*e) * f64::from(*a))
        .sum()
}

#[test]
#[ignore = "needs ARTIST_PACK_PARITY, a folder the Python builder wrote"]
fn reader_decodes_what_the_python_builder_wrote() {
    let dir = fixture("ARTIST_PACK_PARITY");
    let pack = KnowledgePack::parse(std::fs::read(dir.join("artist_knowledge.bin")).expect("pack"))
        .expect("parse");
    let cases = std::fs::read_to_string(dir.join("cases.tsv")).expect("cases");
    let mut checked = 0;
    for line in cases.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        let ids: Vec<i32> = f[1]
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|s| s.parse().expect("id"))
            .collect();
        let actual = pack.descriptor(&ids, f[0]);
        if f[2].is_empty() {
            assert!(actual.is_none(), "no descriptor expected for {}", f[0]);
        } else {
            let values = actual.expect("descriptor expected");
            let c = cosine(&floats(f[2]), &values);
            assert!(c > 0.9999, "{}: cosine {c}", f[0]);
            checked += 1;
        }
    }
    assert!(checked > 0, "the fixture held no descriptors");
}

#[test]
#[ignore = "needs ARTIST_ADAPTER_PARITY, a folder the Python builder wrote"]
fn adapter_matches_the_exporters_forward_pass() {
    let dir = fixture("ARTIST_ADAPTER_PARITY");
    let adapter =
        ArtistAdapter::parse(&std::fs::read(dir.join("artist_adapter.bin")).expect("asset"))
            .expect("parse");
    let cases = std::fs::read_to_string(dir.join("cases.tsv")).expect("cases");
    let mut checked = 0;
    for line in cases.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = line.split('\t').collect();
        let actual = adapter.descriptor(&floats(f[0])).expect("descriptor");
        let c = cosine(&floats(f[1]), &actual);
        assert!(c > 0.9999, "case {checked}: cosine {c}");
        checked += 1;
    }
    assert!(checked > 0, "the fixture held no cases");
}
