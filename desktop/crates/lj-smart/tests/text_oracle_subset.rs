// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The committed subset of the Kotlin oracle's outputs (text_oracle.rs says how they were made):
//! - oracle_strings.tsv.gz: 7,132 generated strings (the curated tokens, a random sample of the
//!   fuzz, every string with a capital sigma) and the 24 values the Kotlin code gives for each;
//! - oracle_triples.tsv.gz: 10,000 `CreditSegments.matches` cases against the shipped pack;
//! - oracle_gelu.tsv.gz: `ArtistAdapter.gelu` bits for 15,000 inputs;
//! - oracle_unicode.tsv.gz: `java.text.Normalizer`'s four forms of every code point it changes,
//!   and the runs of `Character.getType` the text layer reads (letters, numbers, marks).

mod text_support;

use lj_smart::text::adapter::gelu;
use lj_smart::text::credit_segments;
use lj_smart::text::unicode::{
    is_letter, is_letter_number_or_mark, is_nonspacing_mark, is_number, normalize_unicode,
    UnicodeForm,
};
use text_support::gzip_lines;
use text_support::oracle::{check_strings, shipped_knowledge, unesc};

fn fixture(name: &str) -> Vec<String> {
    let path = format!("{}/tests/data/text/{name}", env!("CARGO_MANIFEST_DIR"));
    gzip_lines(&std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}")))
        .into_iter()
        .filter(|l| !l.is_empty())
        .collect()
}

#[test]
fn strings_match_the_kotlin_outputs() {
    let lines = fixture("oracle_strings.tsv.gz");
    let (inputs, outputs): (Vec<String>, Vec<String>) = lines
        .iter()
        .map(|l| {
            let (i, o) = l.split_once('\t').expect("input and outputs");
            (i.to_string(), o.to_string())
        })
        .unzip();
    let failures = check_strings(&inputs, &outputs);
    // The one known difference: Kotlin's lowercase() decides a final capital sigma with the JDK's
    // word BreakIterator, lj_library::kt::lowercase with Unicode's Final_Sigma context. They
    // disagree next to digits, dashes, apostrophes and periods inside a word, or marks.
    let unexplained: Vec<&String> = failures
        .iter()
        .filter(|(s, _)| !s.contains('\u{3A3}'))
        .map(|(_, m)| m)
        .collect();
    assert!(
        unexplained.is_empty(),
        "{} mismatches, first: {:#?}",
        unexplained.len(),
        &unexplained[..unexplained.len().min(20)]
    );
    let mut sigma: Vec<&String> = failures.iter().map(|(s, _)| s).collect();
    sigma.dedup();
    assert!(
        sigma.len() <= 12,
        "sigma strings that differ: {}",
        sigma.len()
    );
}

#[test]
fn credit_segments_match_the_kotlin_outputs() {
    let knowledge = shipped_knowledge();
    let known = knowledge.known_artists();
    let known_whole = |s: &str| {
        use lj_smart::text::KnownArtists;
        known.canonical_of(s).is_some()
    };
    let lines = fixture("oracle_triples.tsv.gz");
    assert_eq!(lines.len(), 10_000);
    for line in lines {
        let f: Vec<String> = line.split('\t').map(|x| unesc(x).expect("field")).collect();
        let want = f[3] == "1";
        assert_eq!(
            credit_segments::matches(&f[0], &f[1], &f[2], &known_whole),
            want,
            "{f:?}"
        );
    }
}

#[test]
fn gelu_matches_the_kotlin_bits() {
    for line in fixture("oracle_gelu.tsv.gz") {
        let (x, want) = line.split_once('\t').expect("pair");
        let x = f32::from_bits(u32::from_str_radix(x, 16).expect("hex"));
        assert_eq!(format!("{:08x}", gelu(x).to_bits()), want, "gelu({x:e})");
    }
}

fn code_points(field: &str, original: &str) -> String {
    if field == "=" {
        return original.to_string();
    }
    field
        .split(' ')
        .map(|h| char::from_u32(u32::from_str_radix(h, 16).expect("hex")).expect("char"))
        .collect()
}

#[test]
fn unicode_tables_match_the_jdk() {
    let forms = [
        UnicodeForm::Nfc,
        UnicodeForm::Nfd,
        UnicodeForm::Nfkc,
        UnicodeForm::Nfkd,
    ];
    let mut changed = std::collections::HashSet::new();
    let mut class = vec![b'o'; 0x110000];
    for line in fixture("oracle_unicode.tsv.gz") {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "n" => {
                let cp = u32::from_str_radix(f[1], 16).expect("hex");
                changed.insert(cp);
                let s = char::from_u32(cp).expect("char").to_string();
                for (k, form) in forms.iter().enumerate() {
                    assert_eq!(
                        normalize_unicode(&s, *form),
                        code_points(f[2 + k], &s),
                        "{cp:x} {form:?}"
                    );
                }
            }
            _ => {
                let a = usize::from_str_radix(f[1], 16).expect("hex");
                let b = usize::from_str_radix(f[2], 16).expect("hex");
                let c = match f[3] {
                    "L" => b'L',
                    "N" => b'N',
                    "Mn" => b'n',
                    _ => b'M',
                };
                class[a..=b].fill(c);
            }
        }
    }
    for cp in (0..0x110000u32).filter(|c| !(0xD800..=0xDFFF).contains(c)) {
        let c = class[cp as usize];
        assert_eq!(is_letter(cp), c == b'L', "{cp:x} letter");
        assert_eq!(is_number(cp), c == b'N', "{cp:x} number");
        assert_eq!(is_nonspacing_mark(cp), c == b'n', "{cp:x} nonspacing");
        assert_eq!(
            is_letter_number_or_mark(cp),
            c != b'o',
            "{cp:x} letter number mark"
        );
        if !changed.contains(&cp) {
            let s = char::from_u32(cp).expect("char").to_string();
            for form in forms {
                assert_eq!(normalize_unicode(&s, form), s, "{cp:x} {form:?} unchanged");
            }
        }
    }
}
