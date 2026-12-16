// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Whether a capital sigma lowercases to the final U+03C2, as `String.toLowerCase(Locale.ROOT)`
// answers on a JDK 21 (Kotlin's `String.lowercase()` on the JVM and Android's text keys).
//
// The rule is learned from that answer alone, through public API (oracle/FinalSigma.java): code
// points fall into 17 classes that toLowerCase cannot tell apart, and a 14-state automaton reads a
// string's classes left to right, with the sigma being decided as an 18th symbol, and ends in an
// accepting state exactly when that sigma becomes U+03C2. Read as behaviour, it says: the sigma is
// final when its word holds a cased letter before it and none after it, where
// - a word is a run of letters (cased or not), digits, combining marks and format characters;
//   one . ' " or hyphen-like connector between two letters keeps the word whole, as does one
//   . ' " , between two digits, while two in a row, or one at an end, split it;
// - cased are the letters with an upper/lower/title case of their own (the sigma itself
//   included), a few modifier letters, and the Roman numerals U+2160..U+217F, which join words as
//   digits do; U+0345 counts as cased after the sigma only;
// - a letter, digit or mark above U+FFFF before the sigma hides the cased letters before it (but
//   a cased one at the very start of the string, or after U+FFFF, counts as cased); after the
//   sigma a cased letter above U+FFFF makes it non-final, any other letter, digit or mark there
//   ends the word.
// The tables in kt_sigma_table.rs are the authority; the fixture and the differential test in
// tests/kt_sigma_test.rs hold them to the JDK.

use crate::kt_sigma_table::{
    CLASS_RUNS, FINAL_STATES, MARK, NEXT, RESTART, SETTLED_FINAL, SETTLED_NOT_FINAL,
};

/// Whether the capital sigma starting at byte `at` of `s` lowercases to the final U+03C2.
pub(crate) fn is_final_sigma(s: &str, at: usize) -> bool {
    // The automaton runs from the start of `s`, but after some classes (a space, a cased letter,
    // ...) its state no longer depends on what came before: begin after the last such character.
    let (mut from, mut state) = (0, 0u8);
    for (i, c) in s[..at].char_indices().rev() {
        let restart = RESTART[usize::from(class_of(c))];
        if restart != u8::MAX {
            (from, state) = (i + c.len_utf8(), restart);
            break;
        }
    }
    for (i, c) in s[from..].char_indices() {
        let symbol = if from + i == at { MARK } else { class_of(c) };
        state = NEXT[usize::from(state)][usize::from(symbol)];
        if state == SETTLED_FINAL || state == SETTLED_NOT_FINAL {
            break;
        }
    }
    FINAL_STATES >> state & 1 == 1
}

/// The behavioural class of `c`: the run of `CLASS_RUNS` that holds it.
fn class_of(c: char) -> u8 {
    if c.is_ascii() {
        return ASCII_CLASSES[c as usize];
    }
    let key = (c as u32) << 5 | 31;
    let run = CLASS_RUNS.partition_point(|&r| r <= key) - 1;
    (CLASS_RUNS[run] & 31) as u8
}

/// `class_of` for U+0000..U+007F, read from the runs at compile time.
static ASCII_CLASSES: [u8; 128] = {
    let mut out = [0u8; 128];
    let mut run = 0;
    let mut c = 0;
    while c < 128 {
        while run + 1 < CLASS_RUNS.len() && CLASS_RUNS[run + 1] >> 5 <= c {
            run += 1;
        }
        out[c as usize] = (CLASS_RUNS[run] & 31) as u8;
        c += 1;
    }
    out
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_start_at_zero_and_ascend() {
        assert_eq!(CLASS_RUNS[0] >> 5, 0);
        assert!(CLASS_RUNS.windows(2).all(|w| w[0] >> 5 < w[1] >> 5));
        assert!(CLASS_RUNS.iter().all(|&r| (r & 31) < u32::from(MARK)));
        assert!(NEXT.iter().flatten().all(|&q| usize::from(q) < NEXT.len()));
    }

    #[test]
    fn settled_states_stay_settled() {
        for symbol in 0..MARK {
            assert_eq!(
                NEXT[usize::from(SETTLED_FINAL)][usize::from(symbol)],
                SETTLED_FINAL
            );
            assert_eq!(
                NEXT[usize::from(SETTLED_NOT_FINAL)][usize::from(symbol)],
                SETTLED_NOT_FINAL
            );
        }
        assert_eq!(FINAL_STATES >> SETTLED_FINAL & 1, 1);
        assert_eq!(FINAL_STATES >> SETTLED_NOT_FINAL & 1, 0);
    }

    #[test]
    fn ascii_classes_match_the_runs() {
        for c in (0u8..128).map(char::from) {
            let key = (c as u32) << 5 | 31;
            let run = CLASS_RUNS.partition_point(|&r| r <= key) - 1;
            assert_eq!(class_of(c), (CLASS_RUNS[run] & 31) as u8, "{c:?}");
        }
    }
}
