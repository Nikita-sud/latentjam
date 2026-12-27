// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Where a search query matched inside the ORIGINAL display string (`searchHighlightRanges`,
//! SearchHighlight.kt).
//!
//! The comparison runs in the folded space the search itself uses (lowercase, no accents, Cyrillic
//! transliterated, "ph" collapsed to "f" over the whole field), and the ranges address the unfolded
//! text the row renders: each character is folded on its own, so every folded position knows the
//! character it came from even where transliteration changes lengths (`ю` folds to `yu`). A
//! fuzzy-only match gives no range: bolding text that is not the query would claim a literal
//! match the result does not have.
//!
//! Ranges are inclusive and counted in UTF-16 units, as the phone's are;
//! [`utf16_range_to_bytes`] turns one into a byte range of the Rust string.

use std::ops::{Range, RangeInclusive};

use lj_library::kt;
use lj_playback::search_fold;

/// The inclusive UTF-16 ranges of `text` that `query` matches, in order.
pub fn search_highlight_ranges(text: &str, query: &str) -> Vec<RangeInclusive<usize>> {
    let folded_query: Vec<u16> = kt::trim(&search_fold::fold(query)).encode_utf16().collect();
    if folded_query.is_empty() || text.is_empty() {
        return Vec::new();
    }

    // Each UTF-16 unit folded on its own, with the unit each folded position came from. Kotlin
    // folds a character above U+FFFF one surrogate at a time, and a lone surrogate folds to
    // itself: both units stay, each its own owner.
    let mut folded: Vec<u16> = Vec::with_capacity(text.len());
    let mut folded_owner: Vec<usize> = Vec::with_capacity(text.len());
    let mut unit = 0usize;
    let mut buf = [0u16; 2];
    let mut utf8 = [0u8; 4];
    for c in text.chars() {
        if c.len_utf16() == 2 {
            for (i, u) in c.encode_utf16(&mut buf).iter().enumerate() {
                folded.push(*u);
                folded_owner.push(unit + i);
            }
            unit += 2;
        } else {
            for u in search_fold::fold(c.encode_utf8(&mut utf8)).encode_utf16() {
                folded.push(u);
                folded_owner.push(unit);
            }
            unit += 1;
        }
    }

    // The search folds the WHOLE field, so its "ph" -> "f" collapse also spans characters the
    // per-character fold left no trace of ("p-honk", "ṕhonk"). Rebuild the folded text with the
    // same collapse, keeping the owner of each position and, behind a collapsed "f", the "h"
    // highlighted together with its "p".
    let (p, h, f) = (u16::from(b'p'), u16::from(b'h'), u16::from(b'f'));
    let mut collapsed: Vec<u16> = Vec::with_capacity(folded.len());
    let mut owner: Vec<usize> = Vec::with_capacity(folded.len());
    let mut pair_tail: Vec<Option<usize>> = Vec::with_capacity(folded.len());
    let mut position = 0;
    while position < folded.len() {
        owner.push(folded_owner[position]);
        if folded[position] == p && folded.get(position + 1) == Some(&h) {
            collapsed.push(f);
            pair_tail.push(Some(folded_owner[position + 1]));
            position += 2;
        } else {
            collapsed.push(folded[position]);
            pair_tail.push(None);
            position += 1;
        }
    }

    let mut ranges = Vec::new();
    let mut from = 0;
    while let Some(at) = index_of(&collapsed, &folded_query, from) {
        let end = at + folded_query.len();
        // A character is covered when the match includes a folded position it owns; the "h" of a
        // collapsed "ph" joins whenever the "p" carrying the shared "f" does.
        let first = owner[at];
        let mut last = first;
        for index in at..end {
            last = last.max(owner[index]);
            if let Some(tail) = pair_tail[index] {
                last = last.max(tail);
            }
        }
        ranges.push(first..=last);
        from = end;
    }
    // Typed up to the "p" of a "ph" ("alp" of "Alphaville"), which is one "f" here: the search
    // finds it, and what is typed so far is marked, without the "h".
    if ranges.is_empty() && folded_query.last() == Some(&p) {
        let mut unfinished = folded_query;
        unfinished.pop();
        unfinished.push(f);
        let mut from = 0;
        while let Some(at) = index_of(&collapsed, &unfinished, from) {
            let end = at + unfinished.len();
            if pair_tail[end - 1].is_some() {
                ranges.push(owner[at]..=owner[end - 1]);
            }
            from = end;
        }
    }
    ranges
}

/// `indexOf(needle, startIndex = from)` over UTF-16 units.
fn index_of(haystack: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    if needle.len() > haystack.len() {
        return None;
    }
    (from..=haystack.len() - needle.len()).find(|&at| haystack[at..at + needle.len()] == *needle)
}

/// The byte range of `text` an inclusive UTF-16 range covers; `None` when it does not fall on
/// character boundaries of `text` or runs past its end.
pub fn utf16_range_to_bytes(text: &str, range: &RangeInclusive<usize>) -> Option<Range<usize>> {
    let (first, last) = (*range.start(), *range.end());
    let mut unit = 0usize;
    let mut start = None;
    for (byte, c) in text.char_indices() {
        if unit == first {
            start = Some(byte);
        }
        let next = unit + c.len_utf16();
        if next == last + 1 {
            return start.map(|s| s..byte + c.len_utf8());
        }
        unit = next;
    }
    None
}
