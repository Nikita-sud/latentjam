// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The Windows path rules as plain functions over UTF-16 units. Nothing here calls Windows, so this
// file is compiled, and its tests run, on every OS; `windows.rs` only converts to and from `OsStr`.
#![cfg_attr(not(windows), allow(dead_code))]

const SEP: u16 = b'\\' as u16;
const SLASH: u16 = b'/' as u16;

/// Text form of a Windows path: real characters stay, `%` becomes `%25`, a surrogate without its
/// pair (Windows allows them in names) becomes `%uXXXX`.
pub fn encode(units: impl IntoIterator<Item = u16>) -> String {
    let mut out = String::new();
    for r in char::decode_utf16(units) {
        match r {
            Ok('%') => out.push_str("%25"),
            Ok(c) => out.push(c),
            Err(e) => out.push_str(&format!("%u{:04X}", e.unpaired_surrogate())),
        }
    }
    out
}

/// Reverses [`encode`]. `None` for an escape that `encode` never writes.
pub fn decode(text: &str) -> Option<Vec<u16>> {
    let mut units: Vec<u16> = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('%') {
        units.extend(rest[..pos].encode_utf16());
        let tail = &rest[pos + 1..];
        if let Some(after) = tail.strip_prefix("25") {
            units.push(u16::from(b'%'));
            rest = after;
        } else {
            let hex = tail.strip_prefix('u')?.get(..4)?;
            // from_str_radix alone would also take a sign.
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let unit = u16::from_str_radix(hex, 16).ok()?;
            if !(0xD800..=0xDFFF).contains(&unit) {
                return None;
            }
            units.push(unit);
            rest = &tail[5..];
        }
    }
    units.extend(rest.encode_utf16());
    Some(units)
}

/// One spelling for the spellings Windows itself reads as the same file: `/` is `\`, the `\\?\`
/// long-path prefix is dropped, and letters are compared without case.
///
/// The case rule is the file system's kind of rule, not a language's: a character is replaced only
/// when its upper case is one single character, so `ß` stays `ß` and no two different names are
/// folded together by a locale. NTFS keeps its own table of such pairs; this follows Unicode and
/// can differ from it for rare letters, where two spellings of one file then stay two keys.
///
/// Not resolved here: `.` and `..`, 8.3 short names, and two routes to one folder (a mapped drive
/// and its `\\server\share`).
pub fn key_units(units: &[u16]) -> Vec<u16> {
    let mut path: Vec<u16> = units
        .iter()
        .map(|&u| if u == SLASH { SEP } else { u })
        .collect();
    strip_verbatim(&mut path);
    for u in &mut path {
        *u = upper(*u);
    }
    path
}

/// `\\?\C:\x` → `C:\x`, `\\?\UNC\server\share\x` → `\\server\share\x`. Any other `\\?\…` form
/// (a volume GUID) has no short spelling and stays.
pub fn strip_verbatim(path: &mut Vec<u16>) {
    const VERBATIM: [u16; 4] = [SEP, SEP, b'?' as u16, SEP];
    if !path.starts_with(&VERBATIM) {
        return;
    }
    let rest = &path[4..];
    let is = |i: usize, c: u8| rest.get(i).is_some_and(|&u| upper(u) == u16::from(c));
    if is(0, b'U') && is(1, b'N') && is(2, b'C') && is(3, b'\\') {
        // `\\?\UNC\` → `\\`: the two leading separators stay, `?\UNC\` goes.
        path.drain(2..8);
    } else if rest.first().is_some_and(|&u| is_ascii_letter(u)) && is(1, b':') {
        path.drain(..4);
    }
}

fn is_ascii_letter(u: u16) -> bool {
    u8::try_from(u).is_ok_and(|b| b.is_ascii_alphabetic())
}

fn upper(u: u16) -> u16 {
    let Some(c) = char::from_u32(u32::from(u)) else {
        return u; // half of a surrogate pair: characters outside the first plane keep their case
    };
    let mut up = c.to_uppercase();
    match (up.next(), up.next()) {
        (Some(one), None) => u16::try_from(u32::from(one)).unwrap_or(u),
        _ => u,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn key(s: &str) -> String {
        String::from_utf16(&key_units(&w(s))).unwrap()
    }

    #[test]
    fn text_round_trips_and_stays_readable() {
        for p in [
            r"C:\Music\Кино\Группа крови.mp3",
            r"\\nas\音楽\曲.flac",
            "😀.ogg",
        ] {
            assert_eq!(encode(w(p)), p);
            assert_eq!(decode(p).unwrap(), w(p));
        }
        assert_eq!(encode(w("100%.mp3")), "100%25.mp3");
        assert_eq!(decode("100%25.mp3").unwrap(), w("100%.mp3"));
        // A name that looks like an escape is still only a name.
        assert_eq!(decode(&encode(w("%uD800 %25"))).unwrap(), w("%uD800 %25"));
    }

    #[test]
    fn lone_surrogates_round_trip() {
        let raw = [0x0061, 0xD800, 0x005C, 0xDC00, 0x0025];
        let text = encode(raw);
        assert_eq!(text, r"a%uD800\%uDC00%25");
        assert_eq!(decode(&text).unwrap(), raw);
    }

    #[test]
    fn decode_refuses_what_encode_never_writes() {
        for bad in [
            "%", "%2", "%41", "%u", "%uD80", "%u0041", "%u+D80", "%uD8é", "a%zz",
        ] {
            assert_eq!(decode(bad), None, "{bad}");
        }
    }

    #[test]
    fn key_ignores_case_and_slash_direction() {
        assert_eq!(
            key(r"c:\music\Кино\song.MP3"),
            key("C:/Music/кино/Song.mp3")
        );
        assert_ne!(key(r"C:\Music\a.mp3"), key(r"D:\Music\a.mp3"));
        assert_ne!(key(r"C:\Music\a.mp3"), key(r"C:\Music\b.mp3"));
    }

    #[test]
    fn key_keeps_names_apart_that_only_a_language_rule_would_join() {
        assert_ne!(key("straße.mp3"), key("STRASSE.mp3"));
        assert_eq!(key("ß"), "ß");
        // Outside the first plane nothing is folded.
        assert_ne!(key("𐐨"), key("𐐀"));
    }

    #[test]
    fn key_drops_the_long_path_prefix() {
        assert_eq!(key(r"\\?\C:\Music\a.mp3"), key(r"C:\Music\a.mp3"));
        assert_eq!(key(r"\\?\UNC\nas\share\a.mp3"), key(r"\\nas\share\a.mp3"));
        assert_eq!(key(r"\\?\unc\nas\share\a.mp3"), key(r"\\nas\share\a.mp3"));
        let guid = r"\\?\Volume{11111111-2222-3333-4444-555555555555}\a.mp3";
        assert_eq!(key(guid), guid.to_uppercase());
        assert_eq!(key(r"\\?\"), r"\\?\");
    }

    #[test]
    fn key_keeps_lone_surrogates() {
        let raw = [0x0061, 0xD800, 0x0062];
        assert_eq!(key_units(&raw), [0x0041, 0xD800, 0x0042]);
    }
}
