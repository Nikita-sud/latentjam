// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The text port against outputs of the Kotlin code itself, run on the JVM (JDK 21) by a
//! throwaway host test over generated inputs and the production golden libraries. The outputs are
//! not committed (they are large, and the libraries are not the repository's); point
//! `TEXT_ORACLE_DIR` at a directory with `in/` (the inputs) and `out/` (the Kotlin outputs).
//! They are ignored: run them with it set and `-- --ignored`.
//!
//! `desktop/tools/phone-outputs/run.sh <dir> text` makes both, in `<dir>/text`. By hand:
//! `python3 tests/data/text/oracle/gen_inputs.py <dir>/in <smart-golden dir>` writes the inputs (fuzz strings, credit triples, GELU inputs, Unicode sequences, the golden stand
//! libraries as TSV and two synthetic libraries); copy tests/data/text/oracle/TextPortOracle.kt
//! to core/smart/src/androidHostTest/kotlin/io/github/nikitasud/latentjam/smart/ and run
//! `TEXT_ORACLE_DIR=<dir> ./gradlew :core:smart:testAndroidHostTest --tests '*TextPortOracle*'
//! --rerun`, which writes `out/`; then remove the copy again.
//!
//! A subset of the outputs is committed under tests/data/text/ and runs always
//! (text_oracle_subset.rs).

mod text_support;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lj_smart::text::metadata::{self, adjust_multiplier, song_version_key};
use lj_smart::text::unicode::{
    is_letter, is_letter_number_or_mark, is_nonspacing_mark, is_number, normalize_unicode,
    UnicodeForm,
};
use lj_smart::text::{
    credit_segments, AlbumGuess, EngineText, KnownArtists, QueueClasses, SmartKnowledge, TrackMeta,
};
use lj_smart::TrackDescriptor;
use text_support::oracle::{check_strings, esc, shipped_knowledge, unesc};
use text_support::unescape_field;

fn oracle_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("TEXT_ORACLE_DIR").expect("TEXT_ORACLE_DIR is not set"))
}

fn read_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .split('\n')
        .map(str::to_string)
        .filter(|l| !l.is_empty())
        .collect()
}

/// Every value must agree, the final-sigma lowercase included.
fn report_string_failures(failures: &[(String, String)]) {
    assert!(
        failures.is_empty(),
        "{} mismatches, first: {:#?}",
        failures.len(),
        &failures[..failures.len().min(20)]
    );
}

#[test]
#[ignore = "needs TEXT_ORACLE_DIR, outputs of the Kotlin code"]
fn strings_match_the_kotlin_outputs() {
    let dir = oracle_dir();
    let failures = check_strings(
        &read_lines(&dir.join("in/strings.txt")),
        &read_lines(&dir.join("out/strings.txt")),
    );
    report_string_failures(&failures);
}

#[test]
#[ignore = "needs TEXT_ORACLE_DIR, outputs of the Kotlin code"]
fn credit_segments_match_the_kotlin_outputs() {
    let dir = oracle_dir();
    let knowledge = shipped_knowledge();
    let known = knowledge.known_artists();
    let known_whole = |s: &str| known.canonical_of(s).is_some();
    let inputs = read_lines(&dir.join("in/triples.txt"));
    let outputs = read_lines(&dir.join("out/triples.txt"));
    let mut failures = Vec::new();
    for (input, output) in inputs.iter().zip(&outputs) {
        let f: Vec<String> = input
            .split('\t')
            .map(|x| unesc(x).expect("field"))
            .collect();
        let got = credit_segments::matches(&f[0], &f[1], &f[2], &known_whole);
        if got != (output == "1") {
            failures.push(format!("{f:?}: kotlin {output}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches: {:#?}",
        failures.len(),
        &failures[..failures.len().min(20)]
    );
}

#[test]
#[ignore = "needs TEXT_ORACLE_DIR, outputs of the Kotlin code"]
fn gelu_matches_the_kotlin_bits() {
    let dir = oracle_dir();
    let inputs = read_lines(&dir.join("in/gelu.txt"));
    let outputs = read_lines(&dir.join("out/gelu.txt"));
    let mut failures = Vec::new();
    for (input, output) in inputs.iter().zip(&outputs) {
        let x = f32::from_bits(u32::from_str_radix(input, 16).expect("hex"));
        let value = lj_smart::text::adapter::gelu(x);
        let got = format!("{:08x}", value.to_bits());
        let want = f32::from_bits(u32::from_str_radix(output, 16).expect("hex"));
        if !lj_smart::kt::same_bits_f32(value, want) {
            failures.push(format!("gelu({x:e} = {input}): kotlin {output} rust {got}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches: {:#?}",
        failures.len(),
        &failures[..failures.len().min(20)]
    );
}

#[test]
#[ignore = "needs TEXT_ORACLE_DIR, outputs of the Kotlin code"]
fn the_shipped_adapter_matches_the_kotlin_bits() {
    let dir = oracle_dir();
    let knowledge = shipped_knowledge();
    let adapter = knowledge.adapter().expect("adapter");
    let mut random = lj_playback::random::KotlinRandom::new(7);
    for (case, line) in read_lines(&dir.join("out/adapter.txt")).iter().enumerate() {
        let width = line.split(',').count();
        let mut x: Vec<f32> = (0..width).map(|_| random.next_float() - 0.5f32).collect();
        let mut norm = 0f64;
        for &v in &x {
            norm += f64::from(v) * f64::from(v);
        }
        for v in &mut x {
            *v = (f64::from(*v) / norm.sqrt()) as f32;
        }
        let got: Vec<String> = adapter
            .descriptor(&x)
            .expect("descriptor")
            .iter()
            .map(|v| {
                // Any NaN is written as the canonical one: its sign is platform noise.
                let v = if v.is_nan() { f32::NAN } else { *v };
                format!("{:08x}", v.to_bits())
            })
            .collect();
        let want: Vec<String> = line
            .split(',')
            .map(|h| {
                let v = f32::from_bits(u32::from_str_radix(h, 16).expect("hex"));
                let v = if v.is_nan() { f32::NAN } else { v };
                format!("{:08x}", v.to_bits())
            })
            .collect();
        assert_eq!(got, want, "case {case}");
    }
}

fn cps(field: &str, original: &str) -> String {
    if field == "=" {
        return original.to_string();
    }
    field
        .split(' ')
        .map(|h| char::from_u32(u32::from_str_radix(h, 16).expect("hex")).expect("char"))
        .collect()
}

#[test]
#[ignore = "needs TEXT_ORACLE_DIR, outputs of the Kotlin code"]
fn unicode_tables_match_the_jdk_for_every_code_point() {
    let dir = oracle_dir();
    let mut listed = HashSet::new();
    let mut failures = Vec::new();
    let forms = [
        UnicodeForm::Nfc,
        UnicodeForm::Nfd,
        UnicodeForm::Nfkc,
        UnicodeForm::Nfkd,
    ];
    for line in read_lines(&dir.join("out/unicode_cp.txt")) {
        let f: Vec<&str> = line.split('\t').collect();
        let cp = u32::from_str_radix(f[0], 16).expect("hex");
        listed.insert(cp);
        let ty: u32 = f[1].parse().expect("type");
        let c = char::from_u32(cp).expect("char");
        let s = c.to_string();
        for (k, form) in forms.iter().enumerate() {
            let want = cps(f[2 + k], &s);
            let got = normalize_unicode(&s, *form);
            if got != want {
                failures.push(format!("{cp:x} {form:?}: jdk {want:?} rust {got:?}"));
            }
        }
        // Character.getType: 1-5 letters, 6 Mn, 7 Me, 8 Mc, 9 Nd, 10 Nl, 11 No.
        let checks = [
            ("letter", is_letter(cp), (1..=5).contains(&ty)),
            ("number", is_number(cp), (9..=11).contains(&ty)),
            ("nonspacing", is_nonspacing_mark(cp), ty == 6),
            (
                "letter number mark",
                is_letter_number_or_mark(cp),
                (1..=11).contains(&ty),
            ),
        ];
        for (name, got, want) in checks {
            if got != want {
                failures.push(format!("{cp:x} {name}: jdk {want} rust {got}"));
            }
        }
    }
    for cp in (0..=0x10FFFFu32).filter(|cp| !(0xD800..=0xDFFF).contains(cp) && !listed.contains(cp))
    {
        let s = char::from_u32(cp).expect("char").to_string();
        if forms.iter().any(|f| normalize_unicode(&s, *f) != s) || is_letter_number_or_mark(cp) {
            failures.push(format!("{cp:x}: unassigned and unchanged on the JDK"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches: {:#?}",
        failures.len(),
        &failures[..failures.len().min(20)]
    );
}

#[test]
#[ignore = "needs TEXT_ORACLE_DIR, outputs of the Kotlin code"]
fn unicode_sequences_match_the_jdk() {
    let dir = oracle_dir();
    let inputs = read_lines(&dir.join("in/unicode_seq.txt"));
    let outputs = read_lines(&dir.join("out/unicode_seq.txt"));
    let forms = [
        UnicodeForm::Nfc,
        UnicodeForm::Nfd,
        UnicodeForm::Nfkc,
        UnicodeForm::Nfkd,
    ];
    let mut failures = Vec::new();
    for (input, output) in inputs.iter().zip(&outputs) {
        let s = unesc(input).expect("string");
        for (k, want) in output.split('\t').enumerate() {
            let got = esc(Some(&normalize_unicode(&s, forms[k])));
            if got != want {
                failures.push(format!("{s:?} {:?}: jdk {want:?} rust {got:?}", forms[k]));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} mismatches: {:#?}",
        failures.len(),
        &failures[..failures.len().min(20)]
    );
}

fn descriptor(fields: &[Option<String>]) -> TrackDescriptor {
    let mut t = TrackDescriptor::new(fields[0].clone().expect("id"));
    t.title = fields[1].clone();
    t.artist = fields[2].clone();
    t.album = fields[3].clone();
    t.genre = fields[4].clone();
    t.year = fields[5].as_deref().map(|v| v.parse().expect("year"));
    t.original_year = fields[6].as_deref().map(|v| v.parse().expect("year"));
    t.duration_ms = fields[7].as_deref().map(|v| v.parse().expect("duration"));
    t.artists = fields[8]
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(|v| v.split('\u{1f}').map(str::to_string).collect())
        .unwrap_or_default();
    t.file_name = fields[9].clone();
    t.folder_path = fields[10].clone();
    t.album_artist = fields[11].clone();
    t.scanner_album = fields[12].clone();
    t
}

fn pair(p: Option<&(String, String)>) -> Option<String> {
    p.map(|(a, b)| format!("{a}\u{1e}{b}"))
}

fn check_library(dir: &Path, name: &str, knowledge: &Arc<SmartKnowledge>) -> Vec<String> {
    let tracks: Vec<TrackDescriptor> = read_lines(&dir.join(format!("in/libs/{name}.tsv")))
        .iter()
        .map(|l| descriptor(&l.split('\t').map(unesc).collect::<Vec<_>>()))
        .collect();
    let text = EngineText::new(Some(knowledge.clone()), true);
    let guess = AlbumGuess::new(&tracks);
    let mut failures = Vec::new();
    let mut metas: Vec<TrackMeta> = Vec::new();
    let want = read_lines(&dir.join(format!("out/lib_{name}.txt")));
    for (t, line) in tracks.iter().zip(&want) {
        let meta = text.track_meta_of(t, &guess);
        let keys = meta.fields().artist_set.clone().unwrap_or_default();
        let mut langs = meta.fields().artist_languages.clone().unwrap_or_default();
        langs.sort();
        let main = text.main_artist_keys_of(t);
        let got: Vec<Option<String>> = vec![
            Some(t.id.clone()),
            Some(keys.join(",")),
            Some(langs.join(",")),
            pair(meta.fields().dedup_key.as_ref()),
            Some(
                main.iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            Some(text.artist_key_of(t)),
            Some(text.artist_keys_of(t).join(",")),
            Some(song_version_key(t, None, false)),
            Some(song_version_key(t, None, true)),
            Some(metadata::habit_artist_key(t)),
            Some(meta.language().to_string()),
            Some(meta.languages().join(",")),
            Some(meta.normalized_title().to_string()),
            Some(meta.is_hub().to_string()),
            Some(meta.genre_families().join("|")),
            Some(meta.guard_families().join("|")),
            Some(meta.artist_key().to_string()),
            Some(meta.artists().join(",")),
            pair(meta.title_artist_key()),
        ];
        let got: Vec<String> = got.iter().map(|x| esc(x.as_deref())).collect();
        let want: Vec<&str> = line.split('\t').collect();
        if got != want {
            failures.push(format!("{name} {}: kotlin {want:?} rust {got:?}", t.id));
        }
        metas.push(meta);
    }
    for line in read_lines(&dir.join(format!("out/pairs_{name}.txt"))) {
        let f: Vec<&str> = line.split('\t').collect();
        let (i, j): (usize, usize) = (f[0].parse().expect("i"), f[1].parse().expect("j"));
        let multiplier = adjust_multiplier(&metas[i], &metas[j]);
        let want = f32::from_bits(u32::from_str_radix(f[2], 16).expect("hex"));
        let m = if lj_smart::kt::same_bits_f32(multiplier, want) {
            f[2].to_string()
        } else {
            format!("{:08x}", multiplier.to_bits())
        };
        let shares = if metas[i].shares_language_with(&metas[j]) {
            "1"
        } else {
            "0"
        };
        if m != f[2] || shares != f[3] {
            failures.push(format!(
                "{name} pair {i} {j}: kotlin {} {} rust {m} {shares}",
                f[2], f[3]
            ));
        }
    }
    let refs: Vec<&TrackMeta> = metas.iter().collect();
    for line in read_lines(&dir.join(format!("out/classes_{name}.txt"))) {
        let (seed, paying) = line.split_once('\t').unwrap_or((line.as_str(), ""));
        let row = tracks.iter().position(|t| t.id == seed).expect("seed row");
        let rows = QueueClasses::new(1f32).penalised(&refs, row);
        let mut got: Vec<&str> = (0..rows.len())
            .filter(|&i| rows[i])
            .map(|i| tracks[i].id.as_str())
            .collect();
        got.sort_unstable();
        if got.join(",") != paying {
            failures.push(format!("{name} classes after {seed}"));
        }
    }
    for line in read_lines(&dir.join(format!("out/exclusion_{name}.txt"))) {
        let (n, hidden) = line.split_once('\t').unwrap_or((line.as_str(), ""));
        let n = unesc(n).expect("name");
        let exclusion = text.artist_exclusion(&[&n]);
        let got: Vec<&str> = tracks
            .iter()
            .filter(|t| exclusion.hides(t))
            .map(|t| t.id.as_str())
            .collect();
        if got.join(",") != hidden {
            failures.push(format!(
                "{name} exclusion {n:?}: kotlin {hidden} rust {}",
                got.join(",")
            ));
        }
    }
    failures
}

#[test]
#[ignore = "needs TEXT_ORACLE_DIR, outputs of the Kotlin code"]
fn libraries_match_the_kotlin_engine() {
    let dir = oracle_dir();
    let knowledge = Arc::new(shipped_knowledge());
    let mut names: Vec<String> = std::fs::read_dir(dir.join("in/libs"))
        .expect("libs")
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".tsv"))
                .map(str::to_string)
        })
        .collect();
    names.sort();
    assert!(!names.is_empty());
    let mut failures = Vec::new();
    for name in &names {
        failures.extend(check_library(&dir, name, &knowledge));
    }
    assert!(
        failures.is_empty(),
        "{} mismatches: {:#?}",
        failures.len(),
        &failures[..failures.len().min(20)]
    );
}

#[test]
fn the_unescape_of_the_support_module_is_the_oracle_s() {
    assert_eq!(unescape_field("a\\tb\\\\c"), "a\tb\\c");
    assert_eq!(unesc("a\\tb\\\\c\\r").as_deref(), Some("a\tb\\c\r"));
    assert_eq!(unesc("\\N"), None);
}
