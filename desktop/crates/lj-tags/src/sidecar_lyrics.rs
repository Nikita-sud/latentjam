// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: SidecarLyrics.kt

use crate::embedded_lyrics::{self, Lyrics};
use crate::id3_text;
use crate::kt;
use crate::text_repair::TextRepair;

/// A lyrics file is a few kilobytes; anything past this is declined.
pub const MAX_BYTES: usize = 1024 * 1024;

const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
const UTF16_LE_BOM: &[u8] = &[0xFF, 0xFE];
const UTF16_BE_BOM: &[u8] = &[0xFE, 0xFF];

/// The names to look for beside `audio_file_name`: its extension replaced by `.lrc`, both spellings.
pub fn candidate_names(audio_file_name: &str) -> Vec<String> {
    if kt::is_blank(audio_file_name) {
        return Vec::new();
    }
    let dot = audio_file_name.rfind('.').filter(|&d| d > 0);
    if let Some(d) = dot {
        if kt::equals_ignore_case(&audio_file_name[d + 1..], "lrc") {
            return Vec::new();
        }
    }
    let stem = dot.map_or(audio_file_name, |d| &audio_file_name[..d]);
    vec![format!("{stem}.lrc"), format!("{stem}.LRC")]
}

/// The file's lyrics, or `None`. A byte order mark names the encoding; without one only strict
/// UTF-8 is accepted. Text holding NUL is declined.
pub fn decode(bytes: &[u8]) -> Option<Lyrics> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    let text = if bytes.starts_with(UTF8_BOM) {
        // The BOM settles the encoding: a stray bad byte is damage, not a code page.
        Some(kt::decode_utf8(&bytes[UTF8_BOM.len()..]))
    } else if bytes.starts_with(UTF16_LE_BOM) || bytes.starts_with(UTF16_BE_BOM) {
        id3_text::decode(id3_text::UTF_16_WITH_BOM, bytes, 0, bytes.len())
    } else {
        TextRepair::decode_utf8_strict(bytes)
    }?;
    if text.contains('\0') {
        return None;
    }
    embedded_lyrics::parse(&text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Timed lyrics beat plain ones; between two of a kind the sidecar wins.
pub fn choose(embedded: Option<Lyrics>, sidecar: Option<Lyrics>) -> Option<Lyrics> {
    match (embedded, sidecar) {
        (embedded, None) => embedded,
        (None, sidecar) => sidecar,
        (Some(e), Some(s)) => {
            if e.synced() && !s.synced() {
                Some(e)
            } else {
                Some(s)
            }
        }
    }
}
