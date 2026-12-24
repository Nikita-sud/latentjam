// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! File names made from text the user typed. Windows has the strictest rules, so they apply on
//! every OS: a file saved on Linux or macOS can then be copied to a Windows disk unchanged.

/// Longest name we produce, in bytes of UTF-8. Linux allows 255 bytes per name, Windows and macOS
/// 255 UTF-16 units (never more than the bytes); the rest is room for an extension or a " (2)"
/// the caller may add.
const MAX_BYTES: usize = 240;

/// Names Windows keeps for devices, whatever extension follows them.
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "COM¹", "COM²", "COM³", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8",
    "LPT9", "LPT¹", "LPT²", "LPT³", "CONIN$", "CONOUT$",
];

/// Turns free text (a playlist title, an album name) into a file name that every desktop OS accepts.
pub fn safe_file_name(text: &str) -> String {
    let replaced: String = text
        .chars()
        .map(|c| if is_forbidden(c) { '_' } else { c })
        .collect();
    let mut name = trim_ends(&replaced).to_string();
    if is_reserved(&name) {
        name.insert(0, '_');
    }
    let name = trim_ends(cap_bytes(&name, MAX_BYTES)).to_string();
    if name.is_empty() {
        "_".to_string()
    } else {
        name
    }
}

fn is_forbidden(c: char) -> bool {
    matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c < ' ' || c == '\u{7f}'
}

/// Windows drops trailing dots and spaces silently, so "a." and "a" would be the same file.
/// Leading spaces are easy to miss in a file list and some tools strip them.
fn trim_ends(s: &str) -> &str {
    s.trim_start_matches(' ').trim_end_matches(['.', ' '])
}

/// "nul.txt" opens the null device on Windows: the part before the first dot decides, with its
/// trailing spaces ignored.
fn is_reserved(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    RESERVED.contains(&upper.as_str())
}

/// The longest prefix of `s` that fits in `max` bytes, cut between chars.
pub(crate) fn cap_bytes(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forbidden_characters_become_underscores() {
        assert_eq!(
            safe_file_name(r#"a<b>c:d"e/f\g|h?i*j"#),
            "a_b_c_d_e_f_g_h_i_j"
        );
        assert_eq!(safe_file_name("AC/DC: Live?"), "AC_DC_ Live_");
    }

    #[test]
    fn control_characters_become_underscores() {
        assert_eq!(safe_file_name("a\0b\tc\nd\u{1f}e\u{7f}f"), "a_b_c_d_e_f");
        // U+0080 is not in the list and stays.
        assert_eq!(safe_file_name("a\u{80}b"), "a\u{80}b");
    }

    #[test]
    fn trailing_dots_and_spaces_are_removed() {
        assert_eq!(safe_file_name("Best of..."), "Best of");
        assert_eq!(safe_file_name("Mix . . "), "Mix");
        assert_eq!(safe_file_name("  Road trip  "), "Road trip");
        // Leading dots and inner spaces stay.
        assert_eq!(safe_file_name(".hidden mix"), ".hidden mix");
        assert_eq!(safe_file_name("a  b"), "a  b");
    }

    #[test]
    fn empty_or_only_dots_and_spaces_become_underscore() {
        assert_eq!(safe_file_name(""), "_");
        assert_eq!(safe_file_name("."), "_");
        assert_eq!(safe_file_name(".."), "_");
        assert_eq!(safe_file_name(" . . "), "_");
    }

    #[test]
    fn reserved_device_names_get_a_prefix() {
        assert_eq!(safe_file_name("nul.txt"), "_nul.txt");
        assert_eq!(safe_file_name("COM1"), "_COM1");
        assert_eq!(safe_file_name("con"), "_con");
        assert_eq!(safe_file_name("Prn.tar.gz"), "_Prn.tar.gz");
        assert_eq!(safe_file_name("aux .mp3"), "_aux .mp3");
        assert_eq!(safe_file_name("lpt9"), "_lpt9");
        assert_eq!(safe_file_name("com¹"), "_com¹");
        assert_eq!(safe_file_name("LPT³.m3u"), "_LPT³.m3u");
        assert_eq!(safe_file_name("conin$"), "_conin$");
        assert_eq!(safe_file_name("CONOUT$.log"), "_CONOUT$.log");
        // Trailing dots go first, then the name is still a device.
        assert_eq!(safe_file_name("NUL."), "_NUL");
        assert_eq!(safe_file_name("  CON  "), "_CON");
    }

    #[test]
    fn names_that_only_look_reserved_stay() {
        for s in [
            "COM0", "COM10", "console", "LPT", "CONIN", "nul2", "my nul", "x.nul", "COM⁴",
        ] {
            assert_eq!(safe_file_name(s), s);
        }
    }

    #[test]
    fn other_text_stays_unchanged() {
        for s in [
            "Ziua în care",
            "Кино — Группа крови",
            "東京事変",
            "🎵 Chill 🎶",
            "a.b.c",
        ] {
            assert_eq!(safe_file_name(s), s);
        }
    }

    #[test]
    fn long_names_are_cut_to_240_bytes() {
        let long = "a".repeat(300);
        assert_eq!(safe_file_name(&long), "a".repeat(240));
        assert_eq!(safe_file_name(&"a".repeat(240)), "a".repeat(240));
    }

    #[test]
    fn cut_never_splits_a_character() {
        // 239 bytes, then an emoji of 4 that would end at 243.
        let s = format!("{}🎵tail", "a".repeat(239));
        let out = safe_file_name(&s);
        assert_eq!(out, "a".repeat(239));
        // Emoji only: 60 fit exactly in 240 bytes.
        let emoji = "🎵".repeat(130);
        let out = safe_file_name(&emoji);
        assert_eq!(out, "🎵".repeat(60));
        assert_eq!(out.len(), 240);
    }

    #[test]
    fn cut_removes_dots_and_spaces_it_leaves_at_the_end() {
        let s = format!("{} . more", "a".repeat(237));
        assert_eq!(safe_file_name(&s), "a".repeat(237));
        // Only dots after a short start: the cut leaves nothing but the start.
        let s = format!("x{}", ".".repeat(300));
        assert_eq!(safe_file_name(&s), "x");
        let s = format!("{}x", ".".repeat(300));
        assert_eq!(safe_file_name(&s), "_");
    }

    #[test]
    fn prefixed_reserved_name_still_fits() {
        let s = format!("nul.{}", "a".repeat(300));
        let out = safe_file_name(&s);
        assert!(out.starts_with("_nul."));
        assert_eq!(out.len(), 240);
    }

    #[test]
    fn applying_twice_changes_nothing() {
        let nasty = [
            String::new(),
            ".".into(),
            "..".into(),
            "   ".into(),
            " . ".into(),
            "nul".into(),
            "NUL.txt".into(),
            "_nul".into(),
            "con .x".into(),
            "COM¹".into(),
            "CONOUT$".into(),
            "a<>:\"/\\|?*b".into(),
            "\0\u{1f}\u{7f}".into(),
            "trailing. . .".into(),
            "  leading".into(),
            ".leading dot".into(),
            "a".repeat(500),
            format!("{} . x", "a".repeat(237)),
            format!("{}🎵", "a".repeat(239)),
            "🎵".repeat(300),
            format!("nul.{}", "b".repeat(400)),
            format!("{}x", ".".repeat(300)),
            format!(" {}", " .".repeat(200)),
        ];
        for s in &nasty {
            let once = safe_file_name(s);
            assert_eq!(safe_file_name(&once), once, "input {s:?}");
            assert!(!once.is_empty());
            assert!(once.len() <= MAX_BYTES);
        }
    }

    /// Linux counts bytes, 255 a name, and a Cyrillic letter is two of them, a Chinese one three.
    #[test]
    fn long_names_leave_room_for_an_ending_in_bytes_too() {
        for s in ["п", "東", "🎵"] {
            let out = safe_file_name(&s.repeat(200));
            assert!(out.len() <= 240, "{} bytes", out.len());
            assert!(out.len() > 236 && out.replace(s, "").is_empty());
        }
    }
}
