// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/NaturalOrder.kt
//
// Kotlin walks UTF-16 units. A character above U+FFFF is two units there; the walk below takes
// it as one `char` and compares it unit by unit, which gives the same answer: such a unit is
// never an ASCII digit and has no case.

use std::cmp::Ordering;

use crate::kt;

/// Compares names the way a file explorer lists them: runs of ASCII digits by their value, so
/// "2 Intro" comes before "10 Outro", everything else letter by letter ignoring case. Leading
/// zeros do not count ("02" equals "2"); when two names are otherwise equal the plain comparison
/// decides, so the order is total.
pub fn compare_natural(left: &str, right: &str) -> Ordering {
    let (l, r) = (left.as_bytes(), right.as_bytes());
    let (mut i, mut j) = (0usize, 0usize);
    while i < l.len() && j < r.len() {
        if l[i].is_ascii_digit() && r[j].is_ascii_digit() {
            let mut a_end = i;
            while a_end < l.len() && l[a_end].is_ascii_digit() {
                a_end += 1;
            }
            let mut b_end = j;
            while b_end < r.len() && r[b_end].is_ascii_digit() {
                b_end += 1;
            }
            let mut a_start = i;
            while a_start < a_end - 1 && l[a_start] == b'0' {
                a_start += 1;
            }
            let mut b_start = j;
            while b_start < b_end - 1 && r[b_start] == b'0' {
                b_start += 1;
            }
            let (a_len, b_len) = (a_end - a_start, b_end - b_start);
            if a_len != b_len {
                return a_len.cmp(&b_len);
            }
            let digits = l[a_start..a_end].cmp(&r[b_start..b_end]);
            if digits != Ordering::Equal {
                return digits;
            }
            i = a_end;
            j = b_end;
        } else {
            // Both indices sit on character boundaries: digits are single bytes.
            let a = left[i..].chars().next().unwrap_or('\0');
            let b = right[j..].chars().next().unwrap_or('\0');
            let letter = compare_units(a, b);
            if letter != Ordering::Equal {
                return letter;
            }
            i += a.len_utf8();
            j += b.len_utf8();
        }
    }
    let rest = kt::len16(&left[i..]).cmp(&kt::len16(&right[j..]));
    if rest != Ordering::Equal {
        rest
    } else {
        kt::compare_utf16(left, right)
    }
}

/// `a.lowercaseChar().compareTo(b.lowercaseChar())` over the UTF-16 units of two characters, as
/// many units as Kotlin would walk before the first difference.
fn compare_units(a: char, b: char) -> Ordering {
    let mut ua = [0u16; 2];
    let mut ub = [0u16; 2];
    let ua = a.encode_utf16(&mut ua);
    let ub = b.encode_utf16(&mut ub);
    for (&x, &y) in ua.iter().zip(ub.iter()) {
        let lx = lower_unit(x);
        let ly = lower_unit(y);
        if lx != ly {
            return lx.cmp(&ly);
        }
    }
    // Equal so far: both are the same length here, or a pair met a single unit that differs.
    ua.len().cmp(&ub.len())
}

fn lower_unit(unit: u16) -> u32 {
    match char::from_u32(u32::from(unit)) {
        Some(c) => kt::lowercase_char(c) as u32,
        None => u32::from(unit), // a surrogate half: no case
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digit_runs_count_by_value() {
        assert_eq!(compare_natural("2 Intro", "10 Outro"), Ordering::Less);
        assert_eq!(
            compare_natural("02", "2"),
            Ordering::Less,
            "the plain comparison decides"
        );
        assert_eq!(compare_natural("a10", "a9"), Ordering::Greater);
        assert_eq!(compare_natural("", ""), Ordering::Equal);
        assert_eq!(
            compare_natural("\u{1F600}b", "\u{1F600}a"),
            Ordering::Greater
        );
    }
}
