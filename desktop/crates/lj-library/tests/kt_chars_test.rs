// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The Kotlin character rules this crate leans on, checked over every code point against what the
// JDK 21 answered (tests/fixtures/jdk_chars.txt, written by oracle/CharTables.java): String
// lowercase, the simple Char lowercase and uppercase, and Kotlin's isWhitespace. A code point the
// fixture does not list maps to itself and is not whitespace.

use std::collections::HashMap;

use lj_library::kt;

struct Expected {
    lower: String,
    lower_char: Option<char>,
    upper_char: Option<char>,
    whitespace: bool,
}

fn parse_hex_char(field: &str) -> Option<char> {
    (field != "-").then(|| char::from_u32(u32::from_str_radix(field, 16).unwrap()).unwrap())
}

fn fixture() -> HashMap<u32, Expected> {
    let text = include_str!("fixtures/jdk_chars.txt");
    let mut out = HashMap::new();
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let fields: Vec<&str> = line.split(';').collect();
        assert_eq!(5, fields.len(), "{line}");
        let cp = u32::from_str_radix(fields[0], 16).unwrap();
        let lower: String = fields[1]
            .split(' ')
            .map(|h| char::from_u32(u32::from_str_radix(h, 16).unwrap()).unwrap())
            .collect();
        out.insert(
            cp,
            Expected {
                lower,
                lower_char: parse_hex_char(fields[2]),
                upper_char: parse_hex_char(fields[3]),
                whitespace: fields[4] == "1",
            },
        );
    }
    out
}

#[test]
fn every_code_point_maps_and_classifies_as_on_the_jdk() {
    let expected = fixture();
    let mut mismatches = Vec::new();
    for cp in (0u32..=0x10FFFF).filter(|c| !(0xD800..=0xDFFF).contains(c)) {
        let c = char::from_u32(cp).unwrap();
        let identity = Expected {
            lower: c.to_string(),
            lower_char: (cp <= 0xFFFF).then_some(c),
            upper_char: (cp <= 0xFFFF).then_some(c),
            whitespace: false,
        };
        let want = expected.get(&cp).unwrap_or(&identity);
        let lower = kt::lowercase(&c.to_string());
        if lower != want.lower {
            mismatches.push(format!("{cp:04X} lowercase {lower:?} != {:?}", want.lower));
        }
        if let Some(l) = want.lower_char {
            if kt::lowercase_char(c) != l {
                mismatches.push(format!(
                    "{cp:04X} lowercaseChar {:?} != {l:?}",
                    kt::lowercase_char(c)
                ));
            }
        }
        if let Some(u) = want.upper_char {
            if kt::uppercase_char(c) != u {
                mismatches.push(format!(
                    "{cp:04X} uppercaseChar {:?} != {u:?}",
                    kt::uppercase_char(c)
                ));
            }
        }
        if cp <= 0xFFFF && kt::is_whitespace(c) != want.whitespace {
            mismatches.push(format!("{cp:04X} isWhitespace {}", kt::is_whitespace(c)));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} differences from the JDK:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}
