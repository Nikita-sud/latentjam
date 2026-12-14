// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/AlphabetFold.kt
//
// Kotlin walks UTF-16 units; every unit this folds is in the Basic Multilingual Plane, and a
// character above U+FFFF is folded by nothing (its units are surrogates), so walking `char`s
// gives the same result. A combining mark after such a character looks at the unit before it
// (a low surrogate), which is no Latin letter, as the `char` before it is none either.

/// A name as it is filed in an alphabetical list: a Latin letter that carries a mark counts as
/// the letter under it ("Élan" with the E's, "Ștefan" with the S's, "Łódź" with the L's), and the
/// Russian "ё" as "е". Not a language's collation: "й" stays after "и". Names with the same folded
/// form are told apart by their own spelling (see `song_sorting::sort_key`).
///
/// `None` when nothing in `text` folds, which is nearly every name (Kotlin returns the same
/// instance then).
pub fn fold(text: &str) -> Option<String> {
    if text.chars().all(|c| (c as u32) < MICRO) {
        return None;
    }
    let mut out = String::with_capacity(text.len() + 2);
    let mut changed = false;
    for ch in text.chars() {
        match fold_of(ch, &out) {
            None => out.push(ch),
            Some(folded) => {
                out.push_str(folded);
                changed = true;
            }
        }
    }
    changed.then_some(out)
}

/// What `ch` becomes after the letters already in `before`; `None` when it stays itself.
fn fold_of(ch: char, before: &str) -> Option<&'static str> {
    let code = ch as u32;
    if code == MICRO {
        // The micro sign of "µ-Ziq": upper-cased it is the Greek capital mu, which filed the name
        // after Z under a header that only looks like M.
        return Some("m");
    }
    if code < FIRST {
        return None;
    }
    if code <= LATIN_END {
        let index = (code - FIRST) as usize;
        return match LATIN[index] {
            KEEP => letters(ch),
            letter => Some(ascii_letter(letter)),
        };
    }
    if (MARKS_START..=MARKS_END).contains(&code) {
        // A mark written as a character of its own, after the letter it belongs to.
        let base = before.chars().next_back()?;
        return if base.is_ascii_alphabetic() || (code == DIAERESIS && (base == 'е' || base == 'Е'))
        {
            Some("")
        } else {
            None
        };
    }
    if ch == 'ё' {
        return Some("е");
    }
    if ch == 'Ё' {
        return Some("Е");
    }
    if (ADDITIONAL_START..=ADDITIONAL_END).contains(&code) {
        let index = (code - ADDITIONAL_START) as usize;
        return match ADDITIONAL[index] {
            KEEP => None,
            letter => Some(ascii_letter(letter)),
        };
    }
    None
}

/// The one-letter string for an ASCII letter of the tables.
fn ascii_letter(letter: u8) -> &'static str {
    const ALL: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let index = if letter.is_ascii_uppercase() {
        usize::from(letter - b'A')
    } else {
        26 + usize::from(letter - b'a')
    };
    &ALL[index..index + 1]
}

const FIRST: u32 = 0xC0;
const MICRO: u32 = 0xB5;
const LATIN_END: u32 = 0x24F;
const ADDITIONAL_START: u32 = 0x1E00;
const ADDITIONAL_END: u32 = 0x1EFF;
const MARKS_START: u32 = 0x300;
const MARKS_END: u32 = 0x36F;
const DIAERESIS: u32 = 0x308;
const KEEP: u8 = b' ';

/// U+00C0..U+024F (Latin-1 letters, Latin Extended-A and -B): for each, the ASCII letter
/// Unicode's canonical decomposition begins with, a space where it has none. Copied from the
/// Kotlin source, which generated it from the Unicode data.
const LATIN: &[u8; 400] = concat_bytes_400();

/// U+1E00..U+1EFF (Latin Extended Additional: Vietnamese, among others), the same.
const ADDITIONAL: &[u8; 256] = concat_bytes_256();

const LATIN_TEXT: &str = concat!(
    "AAAAAA CEEEEIIII NOOOOO  UUUUY  aaaaaa ceeeeiiii nooooo  uuuuy yAaAaAaCcCcCcCcDd  EeEeEeEeEeGgGgGgGg",
    "Hh  IiIiIiIiI   JjKk LlLlLl    NnNnNn   OoOoOo  RrRrRrSsSsSsSsTtTt  UuUuUuUuUuUuWwYyYZzZzZz         ",
    "                        Oo             Uu                            AaIiOoUuUuUuUuUu AaAa    GgKkOo",
    "Oo  j   Gg  NnAa    AaAaEeEeIiIiOoOoRrRrUuUuSsTt  Hh      AaEeOoOoOoOoYy                            ",
);

const ADDITIONAL_TEXT: &str = concat!(
    "AaBbBbBbCcDdDdDdDdDdEeEeEeEeEeFfGgHhHhHhHhHhIiIiKkKkKkLlLlLlLlMmMmMmNnNnNnNnOoOoOoOoPpPpRrRrRrRrSsSs",
    "SsSsSsTtTtTtTtUuUuUuUuUuVvVvWwWwWwWwWwXxXxYyZzZzZzhtwy      AaAaAaAaAaAaAaAaAaAaAaAaEeEeEeEeEeEeEeEe",
    "IiIiOoOoOoOoOoOoOoOoOoOoOoOoUuUuUuUuUuUuUuYyYyYyYy      ",
);

const fn concat_bytes_400() -> &'static [u8; 400] {
    match LATIN_TEXT.as_bytes().first_chunk::<400>() {
        Some(bytes) if LATIN_TEXT.len() == 400 => bytes,
        _ => panic!("the Latin table must hold 400 letters"),
    }
}

const fn concat_bytes_256() -> &'static [u8; 256] {
    match ADDITIONAL_TEXT.as_bytes().first_chunk::<256>() {
        Some(bytes) if ADDITIONAL_TEXT.len() == 256 => bytes,
        _ => panic!("the additional table must hold 256 letters"),
    }
}

/// Letters with no decomposition that are still filed under plain ones.
fn letters(ch: char) -> Option<&'static str> {
    Some(match ch {
        'Æ' => "AE",
        'æ' => "ae",
        'Œ' => "OE",
        'œ' => "oe",
        'Ø' => "O",
        'ø' => "o",
        'Ł' => "L",
        'ł' => "l",
        'Đ' => "D",
        'đ' => "d",
        'Ð' => "D",
        'ð' => "d",
        'Þ' => "Th",
        'þ' => "th",
        'ß' => "ss",
        'ı' => "i",
        'Ħ' => "H",
        'ħ' => "h",
        'Ŧ' => "T",
        'ŧ' => "t",
        'Ĳ' => "IJ",
        'ĳ' => "ij",
        'Ŋ' => "N",
        'ŋ' => "n",
        'ſ' => "s",
        'Ŀ' => "L",
        'ŀ' => "l",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marked_letters_fold_and_plain_names_stay() {
        assert_eq!(fold("élan").as_deref(), Some("elan"));
        assert_eq!(fold("elan"), None);
        assert_eq!(fold("e\u{301}lan").as_deref(), Some("elan"));
        assert_eq!(fold("ёлка").as_deref(), Some("елка"));
        assert_eq!(fold("е\u{308}").as_deref(), Some("е"));
        assert_eq!(fold("\u{b5}-ziq").as_deref(), Some("m-ziq"));
        assert_eq!(fold("кино"), None, "nothing folds: the same name");
        assert_eq!(fold("łódź").as_deref(), Some("lodz"));
        assert_eq!(fold("×"), None);
    }
}
