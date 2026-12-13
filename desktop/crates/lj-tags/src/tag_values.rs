// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagValues.kt (cleanGenre, parseYear, JoinedValues)

use crate::kt;

/// The two non-numeric codes ID3v2.3 defines for TCON.
fn special_genre_code(code: &str) -> Option<&'static str> {
    match code {
        "RX" => Some("Remix"),
        "CR" => Some("Cover"),
        _ => None,
    }
}

/// The leading `(…)` group: the text inside and the length of the whole match (`^\(([^)]*)\)`).
fn leading_parenthesised(s: &str) -> Option<(&str, usize)> {
    let rest = s.strip_prefix('(')?;
    let close = rest.find(')')?;
    Some((&rest[..close], close + 2))
}

/// Normalises the shapes ID3's genre frame (TCON) legally takes. A bare index with no refinement
/// gives `None`; the ID3v1 table is deliberately not used here.
pub fn clean_genre(raw: &str) -> Option<String> {
    let mut rest = kt::trim(raw);
    if rest.is_empty() {
        return None;
    }
    let mut last_code: Option<&str> = None;
    while let Some((code, length)) = leading_parenthesised(rest) {
        last_code = Some(code);
        rest = rest.get(length..).unwrap_or("");
    }
    let refinement = kt::trim(rest);
    if !refinement.is_empty() {
        // "17" on its own is an index, not a name; "(17)Rock" already gave the name.
        return if last_code.is_none() && refinement.chars().all(kt::is_digit) {
            None
        } else {
            Some(refinement.to_string())
        };
    }
    last_code.and_then(special_genre_code).map(str::to_string)
}

/// A four-digit year from a bare year, an ISO date or an annotated year; `None` otherwise.
pub fn parse_year(raw: &str) -> Option<i32> {
    let digits: String = kt::trim(raw)
        .chars()
        .take_while(|&c| kt::is_digit(c))
        .collect();
    if kt::len16(&digits) != 4 {
        return None;
    }
    kt::to_int_or_null(&digits).filter(|y| (1000..=9999).contains(y))
}

/// A field that holds several values reads as those values joined with "; ".
pub struct JoinedValues;

impl JoinedValues {
    /// The values `text` names, or `None` when it is to be written as one text.
    pub fn of(text: &str) -> Option<Vec<String>> {
        let values: Vec<String> = text.split("; ").map(str::to_string).collect();
        if values.len() < 2 {
            return None;
        }
        values
            .iter()
            .all(|v| !v.is_empty() && v.as_str() == kt::trim(v) && !v.contains('\0'))
            .then_some(values)
    }
}
