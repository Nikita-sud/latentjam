// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: smart/text/NameKey.kt

//! What the names of artists, genres and albums are compared by.

use crate::kt;
use crate::text_unicode::{normalize_unicode, UnicodeForm};

/// What a name is compared by: its case, its spacing, invisible formatting and the way its marks
/// are written set aside ("é" as one character or as "e" and a mark, as names that came from macOS
/// file names have it). `None` for a name with nothing to read. Never shown: a name is shown as it
/// is tagged.
///
/// The case is folded before the marks are composed, so that a key read again gives itself (a
/// capital J with a caron has no character of its own, a small one has).
pub fn name_key(name: Option<&str>) -> Option<String> {
    let name = name?;
    // Nearly every name needs its case folded and nothing else.
    if is_plain_name(name) {
        return Some(kt::lowercase(name));
    }
    let shown: String = name
        .chars()
        .filter(|c| !matches!(c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'))
        .collect();
    let trimmed = kt::trim(&shown);
    let mut spaced = String::with_capacity(trimmed.len());
    let mut in_run = false;
    for c in trimmed.chars() {
        if is_key_space(c) {
            if !in_run {
                spaced.push(' ');
                in_run = true;
            }
        } else {
            spaced.push(c);
            in_run = false;
        }
    }
    let key = normalize_unicode(&kt::lowercase(&spaced), UnicodeForm::Nfc);
    (!key.is_empty()).then_some(key)
}

/// Whether two spellings name one artist, genre or album: by [`name_key`], or by case alone.
pub fn is_same_name(a: &str, b: &str) -> bool {
    lj_tags::kt::equals_ignore_case(a, b) || name_key(Some(a)) == name_key(Some(b))
}

/// Whether `name` is already single-spaced, trimmed and composed, by characters that are each
/// known to be.
fn is_plain_name(name: &str) -> bool {
    let mut after_space = true;
    for c in name.chars() {
        if c == ' ' {
            if after_space {
                return false;
            }
            after_space = true;
        } else if is_composed_letter(c) {
            after_space = false;
        } else {
            return false;
        }
    }
    !after_space
}

/// Characters that are no space, stand as they are in NFC whatever is beside them, and are never a
/// mark on the one before: printable ASCII, the Latin letters up to the combining marks, Cyrillic,
/// kana, Chinese characters and Korean syllables. Anything else takes the long way in
/// [`name_key`], which gives the same key.
fn is_composed_letter(c: char) -> bool {
    matches!(
        c,
        '\u{21}'..='\u{7E}'
            | '\u{A1}'..='\u{2FF}'
            | '\u{400}'..='\u{482}'
            | '\u{48A}'..='\u{52F}'
            | '\u{3041}'..='\u{3096}'
            | '\u{30A0}'..='\u{30FF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7A3}'
    )
}

/// Tab, line feed, vertical tab, form feed, carriage return, and Unicode's separators (Zs, Zl,
/// Zp), as the phone reads an album's title since 0.9.9 (`isKeySpace`): one spaced with a no-break
/// space is the same album.
fn is_key_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_of_one_name_have_one_key() {
        let key = |s| name_key(Some(s)).unwrap();
        assert_eq!(key("BEYONCE\u{301} "), "beyonc\u{e9}");
        assert_eq!(key("Mi\u{200C}  Ami"), "mi ami");
        assert_eq!(key("Beyonce"), "beyonce");
        assert_eq!((name_key(None), name_key(Some(" \u{200B}"))), (None, None));
        assert!(is_same_name("Daft\u{a0}Punk", "daft punk"));
        assert!(!is_same_name("Beyonce", "Beyonc\u{e9}"));
    }

    /// The short way gives what the long way does, and a key is its own key.
    #[test]
    fn a_plain_name_and_a_key_read_again_give_the_same_key() {
        for c in (0x20..0x1_0000).filter_map(char::from_u32) {
            let name = format!("a{c}b");
            let key = name_key(Some(&name)).unwrap();
            // A tab before it sends the name the long way.
            assert_eq!(name_key(Some(&format!("\t{name}"))).unwrap(), key, "{c:?}");
            assert_eq!(name_key(Some(&key)).unwrap(), key, "{c:?}");
        }
    }
}
