// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/AlphabetFold.kt
//
// Kotlin walks UTF-16 units; every unit this folds is in the Basic Multilingual Plane, and a
// character above U+FFFF is folded by nothing (its units are surrogates), so walking `char`s
// gives the same result. A combining mark after such a character looks at the unit before it
// (a low surrogate), which is no Latin letter, as the `char` before it is none either.

use crate::text_unicode::{normalize_unicode, UnicodeForm};

/// `text` with each letter in one piece. A file name that came from a Mac or an iPhone has "й" as
/// "и" and a mark, "が" as "か" and a mark, and a Korean syllable as its separate letters. Given
/// back as it is when no character of it can belong to the one before, which is nearly every name.
pub fn compose(text: String) -> String {
    if text.chars().any(joins_previous) {
        normalize_unicode(&text, UnicodeForm::Nfc)
    } else {
        text
    }
}

/// Whether `ch` can be a part of the letter before it: a mark of the Latin, Greek and Cyrillic
/// alphabets, an Arabic hamza or madda, a Korean vowel or final consonant, or a Japanese voicing
/// mark.
pub fn joins_previous(ch: char) -> bool {
    let code = ch as u32;
    code >= MARKS_START
        && matches!(code, MARKS_START..=MARKS_END | 0x653..=0x655 | 0x1161..=0x11C2 | 0x3099 | 0x309A)
}

/// A name as it is filed in an alphabetical list: a Latin letter that carries a mark counts as
/// the letter under it ("Élan" with the E's, "Ștefan" with the S's, "Łódź" with the L's), and the
/// Russian "ё" as "е". So do the accented letters of Greek and the dotted ones of Hindi.
///
/// Not a language's collation. A letter that is a letter of its own in its alphabet is not folded:
/// it keeps its own header, and where its code unit misfiles it, [`placed`] moves it. "й" follows
/// "и" already and stays there; "ї" stood after "я". A letter that two alphabets put in different
/// places ("ә", "қ", the Arabic "آ") is left where its code unit puts it. Names with the same
/// folded form are told apart by their own spelling (see `song_sorting::sort_key`).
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

/// `text`, lower-cased and folded, with each letter that its code unit misfiles written as the
/// letter it follows in its alphabet and U+FFFE: behind every name that goes on from that letter,
/// before the next letter. For comparing only: a header is read from the name before this. `None`
/// when it holds no such letter.
pub fn placed(text: &str) -> Option<String> {
    if !text.chars().any(|c| place_of(c).is_some()) {
        return None;
    }
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match place_of(ch) {
            None => out.push(ch),
            Some(place) => out.push_str(place),
        }
    }
    Some(out)
}

/// Where `ch` is filed when not by its code unit. Letters of different alphabets that follow one
/// letter are told apart by a last character, so that each keeps a run of its own under its own
/// header. U+FFFE is above every character a name can go on with (it is no character itself), and
/// not a whole key as U+FFFF is.
fn place_of(ch: char) -> Option<&'static str> {
    if (ch as u32) < PLACED_START {
        return None;
    }
    Some(match ch {
        // Ukrainian and Belarusian. "й" is above every key that begins with "и", so "і" and "ї"
        // come before it.
        'ґ' => "г\u{FFFE}",
        'є' => "е\u{FFFE}",
        'і' => "и\u{FFFE}\u{1}",
        'ї' => "и\u{FFFE}\u{2}",
        'ў' => "у\u{FFFE}\u{1}",
        // Serbian and Macedonian.
        'ђ' => "д\u{FFFE}\u{1}",
        'ѓ' => "д\u{FFFE}\u{2}",
        'ѕ' => "з\u{FFFE}",
        'ј' => "и\u{FFFE}\u{3}",
        'љ' => "л\u{FFFE}",
        'њ' => "н\u{FFFE}\u{1}",
        'ћ' => "т\u{FFFE}\u{1}",
        'ќ' => "т\u{FFFE}\u{2}",
        'џ' => "ч\u{FFFE}",
        // Kazakh, Kyrgyz, Tatar, Bashkir and Mongolian, where they agree.
        'ң' => "н\u{FFFE}\u{2}",
        'ө' => "о\u{FFFE}",
        'ұ' => "у\u{FFFE}\u{2}",
        'ү' => "у\u{FFFE}\u{3}",
        // Persian, Urdu and Kurdish letters among the Arabic ones.
        'پ' => "ب\u{FFFE}",
        'ٹ' => "ت\u{FFFE}",
        'چ' => "ج\u{FFFE}",
        'ڈ' => "د\u{FFFE}",
        'ڑ' => "ر\u{FFFE}",
        'ژ' => "ز\u{FFFE}",
        'ڤ' => "ف\u{FFFE}",
        'ک' => "ك\u{FFFE}\u{1}",
        'گ' => "ك\u{FFFE}\u{2}",
        'ں' => "ن\u{FFFE}",
        _ => return None,
    })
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
    if ch == '\u{450}' {
        return Some("е");
    }
    if ch == '\u{45D}' {
        return Some("и");
    }
    if (GREEK_START..=GREEK_END).contains(&code) {
        return greek(ch);
    }
    if (DEVANAGARI_START..=DEVANAGARI_END).contains(&code) {
        return devanagari(ch, before);
    }
    if (ADDITIONAL_START..=ADDITIONAL_END).contains(&code) {
        let index = (code - ADDITIONAL_START) as usize;
        return match ADDITIONAL[index] {
            KEEP => None,
            letter => Some(ascii_letter(letter)),
        };
    }
    if (GREEK_EXTENDED_START..=GREEK_EXTENDED_END).contains(&code) {
        return greek_letter(GREEK_EXTENDED[(code - GREEK_EXTENDED_START) as usize]);
    }
    None
}

/// The small Greek letters with a tonos or a dialytika; [`fold`] is given lower-cased names.
fn greek(ch: char) -> Option<&'static str> {
    Some(match ch {
        'ά' => "α",
        'έ' => "ε",
        'ή' => "η",
        'ί' | 'ϊ' | 'ΐ' => "ι",
        'ό' => "ο",
        'ύ' | 'ϋ' | 'ΰ' => "υ",
        'ώ' => "ω",
        _ => return None,
    })
}

/// A Devanagari letter with a nukta, the dot under it, is the letter: in one character (written
/// here by number, because Unicode's composed form of most of them is the two characters) or with
/// the dot after it.
fn devanagari(ch: char, before: &str) -> Option<&'static str> {
    Some(match ch {
        '\u{929}' => "न",
        '\u{931}' => "र",
        '\u{934}' => "ळ",
        '\u{958}' => "क",
        '\u{959}' => "ख",
        '\u{95A}' => "ग",
        '\u{95B}' => "ज",
        '\u{95C}' => "ड",
        '\u{95D}' => "ढ",
        '\u{95E}' => "फ",
        '\u{95F}' => "य",
        '\u{93C}' if matches!(before.chars().next_back(), Some('क'..='ह')) => "",
        _ => return None,
    })
}

/// The one-letter string for a letter of the Greek table; `None` for its spaces.
fn greek_letter(letter: char) -> Option<&'static str> {
    const ALL: &str = "ΑΕΗΙΟΡΥΩαεηιορυω";
    let at = ALL.find(letter)?;
    ALL.get(at..at + letter.len_utf8())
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
const GREEK_START: u32 = 0x370;
const GREEK_END: u32 = 0x3FF;
const GREEK_EXTENDED_START: u32 = 0x1F00;
const GREEK_EXTENDED_END: u32 = 0x1FFF;
const DEVANAGARI_START: u32 = 0x900;
const DEVANAGARI_END: u32 = 0x97F;
/// The first letter of [`place_of`], "ђ": plain Latin and Russian names need no closer look.
const PLACED_START: u32 = 0x452;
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

/// U+1F00..U+1FFF (Greek Extended: Greek written with all its old accents), the same with the
/// Greek letters.
static GREEK_EXTENDED: [char; 256] = greek_extended();

const GREEK_EXTENDED_TEXT: &str = concat!(
    "ααααααααΑΑΑΑΑΑΑΑεεεεεε  ΕΕΕΕΕΕ  ηηηηηηηηΗΗΗΗΗΗΗΗιιιιιιιιΙΙΙΙΙΙΙΙοοοοοο  ΟΟΟΟΟΟ  υυυυυυυυ Υ Υ Υ Υωωωω",
    "ωωωωΩΩΩΩΩΩΩΩααεεηηιιοουυωω  ααααααααΑΑΑΑΑΑΑΑηηηηηηηηΗΗΗΗΗΗΗΗωωωωωωωωΩΩΩΩΩΩΩΩααααα ααΑΑΑΑΑ ι   ηηη ηη",
    "ΕΕΗΗΗ   ιιιι  ιιΙΙΙΙ    υυυυρρυυΥΥΥΥΡ     ωωω ωωΟΟΩΩΩ   ",
);

/// The text's characters, each a space or a letter of two bytes.
const fn greek_extended() -> [char; 256] {
    let text = GREEK_EXTENDED_TEXT.as_bytes();
    let mut out = [' '; 256];
    let (mut at, mut count) = (0, 0);
    while at < text.len() {
        if text[at] == KEEP {
            at += 1;
        } else {
            let code = ((text[at] as u32 & 0x1F) << 6) | (text[at + 1] as u32 & 0x3F);
            out[count] = match char::from_u32(code) {
                Some(letter) => letter,
                None => panic!("the Greek table must hold letters of two bytes"),
            };
            at += 2;
        }
        count += 1;
    }
    assert!(count == 256, "the Greek table must hold 256 letters");
    out
}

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

/// Letters whose decomposition begins with no plain letter that are still filed under plain ones.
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
        'Ǽ' | 'Ǣ' => "AE",
        'ǽ' | 'ǣ' => "ae",
        'Ǿ' => "O",
        'ǿ' => "o",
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
        assert_eq!(fold("\u{1fd}on").as_deref(), Some("aeon"));
        assert_eq!(fold("\u{1f00}\u{3b3}").as_deref(), Some("αγ"));
        assert_eq!(fold("\u{1ffc}").as_deref(), Some("Ω"));
        assert_eq!(fold("\u{1fff}"), None);
    }

    #[test]
    fn a_name_is_composed_only_where_a_mark_is_apart() {
        assert_eq!(compose("и\u{306}ога".into()), "йога");
        assert_eq!(compose("\u{1100}\u{1161}\u{11a8}".into()), "각");
        // Not in the composed form, but no mark of it is apart: the name as it is.
        assert_eq!(compose("\u{212b}".into()), "\u{212b}");
    }

    #[test]
    fn only_letters_their_code_misfiles_are_placed() {
        assert_eq!(placed("вїзд").as_deref(), Some("ви\u{fffe}\u{2}зд"));
        assert_eq!(placed("ґ").as_deref(), Some("г\u{fffe}"));
        for plain in ["zebra", "йога", "объем", "αγαπη", "가방", "كتاب"] {
            assert_eq!(placed(plain), None);
        }
        // Nothing before the first of them is one.
        assert!((0..PLACED_START)
            .filter_map(char::from_u32)
            .all(|c| place_of(c).is_none()));
        assert!(char::from_u32(PLACED_START).is_some_and(|c| place_of(c).is_some()));
    }
}
