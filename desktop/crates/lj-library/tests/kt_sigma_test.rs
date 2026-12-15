// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The final-sigma rule of `kt::lowercase` against what a JDK 21's `String.toLowerCase(ROOT)` did
// to every capital sigma in 6,000 generated strings (tests/fixtures/jdk_sigma.txt, written by
// oracle/SigmaCasing.java). Every one must agree.

use lj_library::kt;

#[test]
fn every_capital_sigma_lowercases_as_on_the_jdk() {
    let text = include_str!("fixtures/jdk_sigma.txt");
    let mut checked = 0;
    let mut mismatches = Vec::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let (points, marks) = line.split_once(';').expect("input and marks");
        let input: String = points
            .split(' ')
            .map(|h| char::from_u32(u32::from_str_radix(h, 16).unwrap()).unwrap())
            .collect();
        let lower = kt::lowercase(&input);
        // Each input code point lowercases to one code point but U+0130 (two).
        let mut out = lower.chars();
        let mut seen = String::new();
        for c in input.chars() {
            let first = out.next().expect("output");
            if c == '\u{0130}' {
                out.next();
            }
            if c == '\u{03A3}' {
                seen.push(match first {
                    '\u{03C2}' => 'f',
                    '\u{03C3}' => 's',
                    other => panic!("sigma became {other:?}"),
                });
            }
        }
        checked += marks.len();
        if seen != marks {
            mismatches.push(format!("{points}: expected {marks}, got {seen}"));
        }
    }
    assert!(checked > 5_000, "{checked} sigmas");
    assert!(
        mismatches.is_empty(),
        "{} of {checked} differ from the JDK:\n{}",
        mismatches.len(),
        mismatches[..mismatches.len().min(30)].join("\n")
    );
}

#[test]
fn a_sigma_ends_a_word_only_after_a_cased_letter() {
    assert_eq!("οδος", kt::lowercase("ΟΔΟΣ"));
    // The JDK's word iterator keeps "1Σ" and "Α.Σ" in one word, Unicode's context rule not.
    assert_eq!("σ", kt::lowercase("Σ"));
    assert_eq!("ας β", kt::lowercase("ΑΣ Β"));
    assert_eq!("σα", kt::lowercase("ΣΑ"));
}
