// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The language word of the trusted text (`TextLanguage.kt`) and the foreign-script guard on pack
//! entities (`ScriptLanguage.kt`).

use crate::unicode::kotlin_trim;

const WORDS: &[(&str, &str)] = &[
    ("ru", "russian"),
    ("rus", "russian"),
    ("russian", "russian"),
    ("русский", "russian"),
    ("en", "english"),
    ("eng", "english"),
    ("english", "english"),
    ("ro", "romanian"),
    ("ron", "romanian"),
    ("rum", "romanian"),
    ("romanian", "romanian"),
    ("română", "romanian"),
    ("romana", "romanian"),
    ("ja", "japanese"),
    ("jpn", "japanese"),
    ("japanese", "japanese"),
    ("日本語", "japanese"),
    ("ko", "korean"),
    ("kor", "korean"),
    ("korean", "korean"),
    ("de", "german"),
    ("deu", "german"),
    ("ger", "german"),
    ("german", "german"),
    ("deutsch", "german"),
    ("fr", "french"),
    ("fra", "french"),
    ("fre", "french"),
    ("french", "french"),
    ("français", "french"),
    ("es", "spanish"),
    ("spa", "spanish"),
    ("spanish", "spanish"),
    ("español", "spanish"),
    ("it", "italian"),
    ("ita", "italian"),
    ("italian", "italian"),
    ("italiano", "italian"),
    ("uk", "ukrainian"),
    ("ukr", "ukrainian"),
    ("ukrainian", "ukrainian"),
    ("українська", "ukrainian"),
    ("pt", "portuguese"),
    ("por", "portuguese"),
    ("portuguese", "portuguese"),
    ("português", "portuguese"),
    ("tr", "turkish"),
    ("tur", "turkish"),
    ("turkish", "turkish"),
    ("pl", "polish"),
    ("pol", "polish"),
    ("polish", "polish"),
    ("zh", "chinese"),
    ("zho", "chinese"),
    ("chi", "chinese"),
    ("chinese", "chinese"),
    ("中文", "chinese"),
    ("kk", "kazakh"),
    ("kaz", "kazakh"),
    ("kazakh", "kazakh"),
    ("be", "belarusian"),
    ("bel", "belarusian"),
    ("belarusian", "belarusian"),
    ("ar", "arabic"),
    ("ara", "arabic"),
    ("arabic", "arabic"),
    ("hi", "hindi"),
    ("hin", "hindi"),
    ("hindi", "hindi"),
    ("sr", "serbian"),
    ("srp", "serbian"),
    ("serbian", "serbian"),
    ("hr", "croatian"),
    ("hrv", "croatian"),
    ("croatian", "croatian"),
    ("bg", "bulgarian"),
    ("bul", "bulgarian"),
    ("bulgarian", "bulgarian"),
    ("el", "greek"),
    ("ell", "greek"),
    ("gre", "greek"),
    ("greek", "greek"),
    ("he", "hebrew"),
    ("heb", "hebrew"),
    ("hebrew", "hebrew"),
    ("fa", "persian"),
    ("fas", "persian"),
    ("per", "persian"),
    ("persian", "persian"),
    ("nl", "dutch"),
    ("nld", "dutch"),
    ("dut", "dutch"),
    ("dutch", "dutch"),
    ("sv", "swedish"),
    ("swe", "swedish"),
    ("swedish", "swedish"),
    ("fi", "finnish"),
    ("fin", "finnish"),
    ("finnish", "finnish"),
    ("no", "norwegian"),
    ("nor", "norwegian"),
    ("nb", "norwegian"),
    ("nob", "norwegian"),
    ("nn", "norwegian"),
    ("nno", "norwegian"),
    ("norwegian", "norwegian"),
    ("da", "danish"),
    ("dan", "danish"),
    ("danish", "danish"),
    ("cs", "czech"),
    ("ces", "czech"),
    ("cze", "czech"),
    ("czech", "czech"),
    ("hu", "hungarian"),
    ("hun", "hungarian"),
    ("hungarian", "hungarian"),
    ("id", "indonesian"),
    ("ind", "indonesian"),
    ("indonesian", "indonesian"),
    ("th", "thai"),
    ("tha", "thai"),
    ("thai", "thai"),
    ("vi", "vietnamese"),
    ("vie", "vietnamese"),
    ("vietnamese", "vietnamese"),
    ("tl", "tagalog"),
    ("tgl", "tagalog"),
    ("fil", "tagalog"),
    ("tagalog", "tagalog"),
    ("filipino", "tagalog"),
    ("ka", "georgian"),
    ("kat", "georgian"),
    ("geo", "georgian"),
    ("georgian", "georgian"),
    ("hy", "armenian"),
    ("hye", "armenian"),
    ("arm", "armenian"),
    ("armenian", "armenian"),
    ("az", "azerbaijani"),
    ("aze", "azerbaijani"),
    ("azerbaijani", "azerbaijani"),
    ("uz", "uzbek"),
    ("uzb", "uzbek"),
    ("uzbek", "uzbek"),
    ("la", "latin"),
    ("lat", "latin"),
    ("latin", "latin"),
    ("zxx", "instrumental"),
    ("instrumental", "instrumental"),
    ("mul", "multilingual"),
    ("multilingual", "multilingual"),
];

fn word_of(key: &str) -> Option<&'static str> {
    WORDS.iter().find(|(k, _)| *k == key).map(|(_, w)| *w)
}

/// `TextLanguage.word`: the tag's language (whole, then its first token), else the pack's
/// `artist_language` (an ISO 639-1 code), else the script of title and artist (Cyrillic is
/// Russian, kana/kanji Japanese), else nothing.
pub fn language_word(
    tag: Option<&str>,
    title: Option<&str>,
    artist: Option<&str>,
    artist_language: Option<&str>,
) -> Option<&'static str> {
    let raw = tag
        .map(|t| kotlin_trim(t).to_lowercase())
        .unwrap_or_default();
    if !raw.is_empty() {
        if let Some(w) = word_of(&raw) {
            return Some(w);
        }
        // "eng; rus", "en-US", "ru_RU": the first token is the language.
        let head = raw
            .split([';', ',', '/', '-', '_', ' '])
            .next()
            .unwrap_or("");
        if let Some(w) = word_of(kotlin_trim(head)) {
            return Some(w);
        }
    }
    if let Some(w) = artist_language.and_then(|l| word_of(&l.to_lowercase())) {
        return Some(w);
    }
    let text = format!("{}{}", title.unwrap_or(""), artist.unwrap_or(""));
    script_word(&text)
}

fn script_word(text: &str) -> Option<&'static str> {
    for unit in text.encode_utf16() {
        let code = u32::from(unit);
        if (0x0400..=0x04FF).contains(&code) {
            return Some("russian");
        }
        if (0x3040..=0x30FF).contains(&code) || (0x4E00..=0x9FFF).contains(&code) {
            return Some("japanese");
        }
    }
    None
}

const PACK_LANGS: &[&str] = &[
    "en",
    "ru",
    "ro",
    "uk",
    "ja",
    "ko",
    "zh",
    "es",
    "pt",
    "fr",
    "de",
    "it",
    "tr",
    "pl",
    "ar",
    "hi",
    "kk",
    "be",
    "sr",
    "hr",
    "bg",
    "el",
    "he",
    "fa",
    "nl",
    "sv",
    "fi",
    "no",
    "da",
    "cs",
    "hu",
    "id",
    "th",
    "vi",
    "tl",
    "ka",
    "hy",
    "az",
    "uz",
    "la",
    "instrumental",
];

const GROUP: &[(&str, &str)] = &[
    ("ru", "cyr"),
    ("uk", "cyr"),
    ("kk", "cyr"),
    ("be", "cyr"),
    ("sr", "cyr"),
    ("bg", "cyr"),
    ("ja", "jpn"),
    ("ko", "kor"),
    ("zh", "han"),
    ("el", "grk"),
    ("ar", "ara"),
    ("fa", "ara"),
    ("he", "heb"),
    ("hi", "dev"),
    ("th", "tha"),
    ("ka", "geo"),
    ("hy", "arm"),
];

const LATIN_LANGS: &[&str] = &[
    "en", "ro", "es", "pt", "fr", "de", "it", "tr", "pl", "hr", "nl", "sv", "fi", "no", "da", "cs",
    "hu", "id", "vi", "tl", "az", "uz", "la",
];

/// One UTF-16 unit is in one of ScriptLanguage's non-Latin script ranges.
fn other_script(c: u16) -> bool {
    let r = |a: u16, b: u16| (a..=b).contains(&c);
    r(0x3040, 0x30FF)
        || r(0xAC00, 0xD7AF)
        || r(0x1100, 0x11FF)
        || r(0x4E00, 0x9FFF)
        || r(0x0400, 0x04FF)
        || r(0x0370, 0x03FF)
        || r(0x0600, 0x06FF)
        || r(0x0590, 0x05FF)
        || r(0x0900, 0x097F)
        || r(0x0E00, 0x0E7F)
        || r(0x10A0, 0x10FF)
        || r(0x0530, 0x058F)
}

fn latin_letter(c: u16) -> bool {
    (u16::from(b'A')..=u16::from(b'Z')).contains(&c)
        || (u16::from(b'a')..=u16::from(b'z')).contains(&c)
        || (0x00C0..=0x024F).contains(&c)
}

fn group(code: &str) -> Option<&'static str> {
    if let Some(s) = code.strip_prefix("script:") {
        // Only the groups the table names can come back equal to "lat".
        return Some(if s == "lat" { "lat" } else { "other" });
    }
    let pack = match code.parse::<i32>() {
        Ok(n) => match usize::try_from(n - 1).ok().and_then(|i| PACK_LANGS.get(i)) {
            Some(p) => *p,
            None => code_static(code)?,
        },
        Err(_) => code_static(code)?,
    };
    if let Some((_, g)) = GROUP.iter().find(|(k, _)| *k == pack) {
        return Some(g);
    }
    LATIN_LANGS.contains(&pack).then_some("lat")
}

/// `code` as one of the tables' own strings (nothing else can be in a group).
fn code_static(code: &str) -> Option<&'static str> {
    PACK_LANGS.iter().copied().find(|p| *p == code)
}

/// `ScriptLanguage.foreignEntity`: a pack entity of a Latin-script language is not the artist of a
/// track whose title is mostly in another script (counted in UTF-16 units, as the Kotlin counts).
pub fn foreign_entity(language: Option<&str>, title: Option<&str>) -> bool {
    let (Some(language), Some(title)) = (language, title) else {
        return false;
    };
    if group(language) != Some("lat") {
        return false;
    }
    let other = title.encode_utf16().filter(|&c| other_script(c)).count();
    other > 0 && other > title.encode_utf16().filter(|&c| latin_letter(c)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    // ForeignEntityTest.theRule
    #[test]
    fn the_rule() {
        assert!(foreign_entity(Some("en"), Some("Базовый минимум")));
        assert!(!foreign_entity(Some("en"), Some("Choose Your Fighter")));
        assert!(!foreign_entity(Some("ru"), Some("Базовый минимум")));
        assert!(!foreign_entity(None, Some("Базовый минимум")));
        assert!(!foreign_entity(Some("instrumental"), Some("Колыбельная")));
        assert!(!foreign_entity(Some("en"), Some("Hanami (花見)")));
        assert!(!foreign_entity(
            Some("en"),
            Some("『鯖江市日の出』Sabae Sunrise")
        ));
        assert!(foreign_entity(Some("en"), Some("Пьяный DJ")));
    }

    #[test]
    fn numeric_pack_codes_and_script_groups() {
        // "1" is the pack's first language, English.
        assert!(foreign_entity(Some("1"), Some("Пьяный DJ")));
        assert!(!foreign_entity(Some("2"), Some("Пьяный DJ")));
        assert!(foreign_entity(Some("script:lat"), Some("Пьяный DJ")));
        assert!(!foreign_entity(Some("script:cyr"), Some("Пьяный DJ")));
        assert!(!foreign_entity(Some("xx"), Some("Пьяный DJ")));
    }
}
