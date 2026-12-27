// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Phrase search in lyrics (`LyricSearchDocument`, `searchLyrics`, LyricsSearch.kt:246-372): whole
//! words, the last one allowed to be unfinished while it is typed, never a fuzzy edit distance
//! over thousands of words. A hit gives the excerpt around it, as the result row shows it.
//!
//! The phone counts a document's offsets in UTF-16 units; so does this port where an offset
//! decides what is shown (the excerpt's 36 units before the match and 124 after). The normalized
//! text holds only letters, digits and marks of the BMP and spaces, so there a character is one
//! unit.

use std::borrow::Borrow;
use std::cell::OnceCell;
use std::collections::HashMap;

use lj_library::kt;

use crate::rank::Cancelled;
use crate::text::{
    before_each_ph, is_combining_mark, is_word_mark, len16, normalize_search_text, written_readings,
};

/// Malformed embedded tags must not keep megabytes per track in the index (`MAX_TEXT_CHARS`).
pub const MAX_TEXT_CHARS: usize = 64 * 1024;

/// Units of text shown before a match.
const EXCERPT_BEFORE: usize = 36;
/// Units from the match's start to the excerpt's end, at least.
const EXCERPT_SPAN: usize = 124;

/// One song's lyrics, normalized for phrase search once.
#[derive(Debug, Clone)]
pub struct LyricSearchDocument {
    text: String,
    normalized: String,
    /// Three numbers a word: where it starts in `normalized` (bytes), and where it starts and
    /// ends in `text` (UTF-16 units).
    words: Vec<u32>,
}

impl LyricSearchDocument {
    /// `LyricSearchDocument.build(raw)`: `None` for text without a word.
    pub fn build(raw: &str) -> Option<LyricSearchDocument> {
        let taken = lj_tags::kt::take16(raw, MAX_TEXT_CHARS);
        // `replace(Regex("\\s+"), " ")`: Java's `\s` is the ASCII whitespace only.
        let mut spaced = String::with_capacity(taken.len());
        let mut in_space = false;
        for c in taken.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r') {
                if !in_space {
                    spaced.push(' ');
                }
                in_space = true;
            } else {
                spaced.push(c);
                in_space = false;
            }
        }
        let text = kt::trim(&spaced).to_owned();
        if text.is_empty() {
            return None;
        }
        let mut words: Vec<u32> = Vec::with_capacity(3 * 64);
        let mut normalized = String::with_capacity(text.len());
        for range in lyric_word_ranges(&text) {
            let word = normalize_search_text(&text[range.bytes.clone()]);
            if !word.is_empty() {
                if !normalized.is_empty() {
                    normalized.push(' ');
                }
                words.push(normalized.len() as u32);
                words.push(range.units.start as u32);
                words.push(range.units.end as u32);
                normalized.push_str(&word);
            }
        }
        if normalized.is_empty() {
            return None;
        }
        words.shrink_to_fit();
        Some(LyricSearchDocument {
            text,
            normalized,
            words,
        })
    }

    /// The lyrics as indexed (whitespace runs as one space).
    pub fn text(&self) -> &str {
        &self.text
    }

    fn word_count(&self) -> usize {
        self.words.len() / 3
    }

    fn normalized_start(&self, word: usize) -> usize {
        self.words[word * 3] as usize
    }

    fn source_start(&self, word: usize) -> usize {
        self.words[word * 3 + 1] as usize
    }

    fn source_end(&self, word: usize) -> usize {
        self.words[word * 3 + 2] as usize
    }

    /// The last word that starts at or before `position` in the normalized text.
    fn word_at(&self, position: usize) -> Option<usize> {
        let (mut low, mut high) = (0, self.word_count());
        while low < high {
            let middle = (low + high) / 2;
            if self.normalized_start(middle) <= position {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        low.checked_sub(1)
    }

    /// The excerpt around the first place `query` is, whole words with the last unfinished;
    /// `None` where it is not.
    pub fn snippet(&self, query: &str) -> Option<String> {
        self.snippet_normalized(&normalize_lyric_query(query))
    }

    pub(crate) fn snippet_normalized(&self, needle: &str) -> Option<String> {
        self.snippet_of(needle, &|_| true)
            .or_else(|| self.unfinished_ph_snippet(needle))
    }

    /// The same for a line typed as far as the "p" of a "ph", as in a name
    /// (`unfinishedPhSnippet`): "telephone" is held as "telefone", so "telep" stands nowhere. Only
    /// where the word itself is written with a "ph".
    fn unfinished_ph_snippet(&self, needle: &str) -> Option<String> {
        let begun = needle.strip_suffix('p')?;
        let begun_last = begun.rsplit(' ').next().unwrap_or(begun);
        let units: OnceCell<Vec<u16>> = OnceCell::new();
        self.snippet_of(&format!("{begun}f"), &|word| {
            let text = units.get_or_init(|| self.text.encode_utf16().collect());
            let written = &text[self.source_start(word)..self.source_end(word)];
            written_readings(&String::from_utf16_lossy(written))
                .iter()
                .any(|reading| before_each_ph(reading).any(|before| before == begun_last))
        })
    }

    /// `accepts` is asked about the last word of a match.
    fn snippet_of(&self, needle: &str, accepts: &dyn Fn(usize) -> bool) -> Option<String> {
        let unspaced_script = needle.chars().any(|c| {
            ('\u{3040}'..='\u{30ff}').contains(&c)
                || ('\u{3400}'..='\u{9fff}').contains(&c)
                || ('\u{ac00}'..='\u{d7af}').contains(&c)
        });
        if len16(needle) < if unspaced_script { 2 } else { 3 } {
            return None;
        }
        let normalized = self.normalized.as_str();
        let mut from = 0;
        while from < normalized.len() {
            let at = from + normalized[from..].find(needle)?;
            if unspaced_script || at == 0 || normalized.as_bytes()[at - 1] == b' ' {
                let end = at + needle.len();
                let found = self.word_at(at).map(|first| {
                    let mut last = first;
                    while last + 1 < self.word_count() && self.normalized_start(last + 1) < end {
                        last += 1;
                    }
                    (first, last)
                });
                if let Some((first, last)) = found.filter(|&(_, last)| accepts(last)) {
                    let text: Vec<u16> = self.text.encode_utf16().collect();
                    let into_word = if unspaced_script {
                        normalized[self.normalized_start(first)..at].chars().count()
                    } else {
                        0
                    };
                    let start_char = self.source_start(first)
                        + into_word.min(self.source_end(first) - self.source_start(first));
                    let end_char = if unspaced_script {
                        (start_char + len16(needle)).min(text.len())
                    } else {
                        self.source_end(last)
                    };
                    let excerpt_start = start_char.saturating_sub(EXCERPT_BEFORE);
                    let excerpt_end = end_char.max(start_char + EXCERPT_SPAN).min(text.len());
                    let mut out = String::new();
                    if excerpt_start > 0 {
                        out.push('…');
                    }
                    out.push_str(kt::trim(&excerpt_between_characters(
                        &text,
                        excerpt_start,
                        excerpt_end,
                    )));
                    if excerpt_end < text.len() {
                        out.push('…');
                    }
                    return Some(out);
                }
            }
            from = at + normalized[at..].chars().next().map_or(1, char::len_utf8);
        }
        None
    }
}

/// `excerptBetweenCharacters` (TextInput.kt): the text between two UTF-16 offsets, never starting
/// on the second half of a pair or a mark, never ending between a pair's halves or before a mark
/// of the last character.
fn excerpt_between_characters(text: &[u16], from: usize, to: usize) -> String {
    let is_mark = |u: u16| char::from_u32(u32::from(u)).is_some_and(is_combining_mark);
    let mut start = from.min(text.len());
    let mut end = to.clamp(start, text.len());
    while start < end && ((0xDC00..=0xDFFF).contains(&text[start]) || is_mark(text[start])) {
        start += 1;
    }
    if end < text.len() && end > start && (0xD800..=0xDBFF).contains(&text[end - 1]) {
        end += 1;
    }
    while end < text.len() && is_mark(text[end]) {
        end += 1;
    }
    String::from_utf16_lossy(&text[start..end])
}

/// A word of a lyric text: its byte range and its UTF-16 range.
struct WordRange {
    bytes: std::ops::Range<usize>,
    units: std::ops::Range<usize>,
}

/// `lyricWordRanges`: apostrophes stay inside contractions, a vowel sign (a spacing mark) inside
/// its word; punctuation and line breaks separate words. A character above U+FFFF is two
/// surrogate units in Kotlin, neither part of a word.
fn lyric_word_ranges(text: &str) -> Vec<WordRange> {
    let mut out = Vec::new();
    let mut start: Option<(usize, usize)> = None;
    let mut unit = 0usize;
    for (byte, c) in text.char_indices() {
        let part_of_word = (c as u32) <= 0xFFFF
            && (kt::is_letter_or_digit(c)
                || matches!(c, '\'' | '’' | '‘' | 'ʼ')
                || is_word_mark(c));
        if part_of_word && start.is_none() {
            start = Some((byte, unit));
        }
        if !part_of_word {
            if let Some((b, u)) = start.take() {
                out.push(WordRange {
                    bytes: b..byte,
                    units: u..unit,
                });
            }
        }
        unit += c.len_utf16();
    }
    if let Some((b, u)) = start {
        out.push(WordRange {
            bytes: b..text.len(),
            units: u..unit,
        });
    }
    out
}

/// A query read as lyric words.
pub fn normalize_lyric_query(query: &str) -> String {
    lyric_word_ranges(query)
        .into_iter()
        .map(|r| normalize_search_text(&query[r.bytes]))
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `searchLyrics(documents, query)`: the excerpt of every document that holds `query`, by track
/// id.
pub fn search_lyrics<D: Borrow<LyricSearchDocument>>(
    documents: &HashMap<String, D>,
    query: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<HashMap<String, String>, Cancelled> {
    let needle = normalize_lyric_query(query);
    let mut out = HashMap::new();
    for (id, document) in documents {
        if cancelled() {
            return Err(Cancelled);
        }
        if let Some(s) = document.borrow().snippet_normalized(&needle) {
            out.insert(id.clone(), s);
        }
    }
    Ok(out)
}
