// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The copies of a duplicate group, the facts beside each, and the copy the finder recommends
//! keeping (`TrackDuplicates.kt`, lines 544–691 and 938–966).

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use lj_library::{kt, TrackDescriptor};

/// One copy of a recording, with the facts that decide which copy deserves to stay.
#[derive(Clone, Debug, PartialEq)]
pub struct DuplicateCopy {
    pub track: TrackDescriptor,
    /// Upper-case container/codec label from the file name ("FLAC", "MP3"); `None` when unknown.
    pub format: Option<String>,
    pub lossless: bool,
    /// Whole-file bitrate estimated from size and duration.
    pub bitrate_kbps: Option<i32>,
    /// The play count the listener sees everywhere else (`TrackStats.listens`).
    pub plays: i32,
    pub favorite: bool,
    pub playlists: usize,
}

/// A duplicate group with the copy the finder would keep.
#[derive(Clone, Debug, PartialEq)]
pub struct DuplicateGroup {
    pub copies: Vec<DuplicateCopy>,
    pub recommended: DuplicateCopy,
}

impl DuplicateGroup {
    pub fn new(copies: Vec<DuplicateCopy>, recommended: DuplicateCopy) -> DuplicateGroup {
        DuplicateGroup {
            copies,
            recommended,
        }
    }

    /// The sorted ids, each length-prefixed: imported file names may themselves hold newlines.
    pub fn key(&self) -> String {
        let mut ids: Vec<&str> = self.copies.iter().map(|c| c.track.id.0.as_str()).collect();
        ids.sort_by(|a, b| kt::compare_utf16(a, b));
        ids.iter()
            .map(|id| format!("{}:{id}", kt::len16(id)))
            .collect()
    }

    pub fn ids(&self) -> Vec<String> {
        self.copies.iter().map(|c| c.track.id.0.clone()).collect()
    }

    /// What keeping the recommended copy frees.
    pub fn reclaimable_bytes(&self) -> i64 {
        self.reclaimable_bytes_keeping(&self.recommended.track.id.0)
    }

    pub fn reclaimable_bytes_keeping(&self, survivor: &str) -> i64 {
        self.copies
            .iter()
            .filter(|c| c.track.id.0 != survivor)
            .map(|c| c.track.size_bytes.unwrap_or(0))
            .sum()
    }

    pub fn copy(&self, id: &str) -> Option<&DuplicateCopy> {
        self.copies.iter().find(|c| c.track.id.0 == id)
    }
}

const LOSSLESS_FORMATS: [&str; 10] = [
    "FLAC", "ALAC", "WAV", "AIFF", "AIF", "APE", "WV", "TTA", "DSF", "DFF",
];

/// Kotlin's `Double.roundToInt()`: half up, clamped.
fn round_to_int(value: f64) -> i32 {
    let rounded = (value + 0.5).floor();
    if rounded.is_nan() {
        0
    } else {
        rounded.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    }
}

/// The format label comes from the file name, or from a file URI when the source has no name.
pub fn copy_format(track: &TrackDescriptor) -> Option<String> {
    let name = match &track.file_name {
        Some(name) => name.as_str(),
        None => {
            let uri = track
                .audio_uri
                .as_deref()
                .filter(|u| u.starts_with("file:"))?;
            kt::substring_after_last(uri, '/')
        }
    };
    let extension = name.rfind('.').map_or("", |i| &name[i + 1..]);
    // Kotlin looks at UTF-16 chars: one outside the basic plane is a surrogate, no letter.
    if lj_tags::kt::is_blank(extension)
        || kt::len16(extension) > 5
        || extension
            .chars()
            .any(|c| u32::from(c) > 0xFFFF || !kt::is_letter_or_digit(c))
    {
        return None;
    }
    Some(lj_tags::kt::uppercase(extension))
}

/// Bits per millisecond equals kilobits per second.
pub fn estimated_bitrate_kbps(track: &TrackDescriptor) -> Option<i32> {
    let size = track.size_bytes.filter(|s| *s > 0)?;
    let duration = track.duration_ms.filter(|d| *d > 0)?;
    Some(round_to_int(size as f64 * 8.0 / duration as f64)).filter(|b| *b > 0)
}

/// Every lossy copy on the MP3 scale: Opus at 128 kbps sounds like MP3 at roughly 190.
fn codec_efficiency(format: Option<&str>) -> f64 {
    match format {
        Some("OPUS") => 1.5,
        Some("AAC" | "M4A" | "MP4") => 1.3,
        Some("OGG" | "OGA") => 1.25,
        Some("WMA") => 0.9,
        _ => 1.0,
    }
}

pub fn effective_bitrate_kbps(copy: &DuplicateCopy) -> Option<i32> {
    let bitrate = copy.bitrate_kbps?;
    Some(round_to_int(
        f64::from(bitrate) * codec_efficiency(copy.format.as_deref()),
    ))
}

/// Numeric ids order as numbers, so the copy scanned first wins a tie; path ids order as text.
fn id_order(a: &str, b: &str) -> Ordering {
    match (kt::to_long_or_null(a), kt::to_long_or_null(b)) {
        (Some(x), Some(y)) => x.cmp(&y).then_with(|| kt::compare_utf16(a, b)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => kt::compare_utf16(a, b),
    }
}

/// Which of two copies the finder keeps first: lossless, then the codec-adjusted bitrate, then
/// the bigger file, then what the listener loves (favourite, plays, playlists), then the older
/// file, then the id.
fn keep_order(a: &DuplicateCopy, b: &DuplicateCopy) -> Ordering {
    b.lossless
        .cmp(&a.lossless)
        .then_with(|| {
            effective_bitrate_kbps(b)
                .unwrap_or(-1)
                .cmp(&effective_bitrate_kbps(a).unwrap_or(-1))
        })
        .then_with(|| {
            b.track
                .size_bytes
                .unwrap_or(-1)
                .cmp(&a.track.size_bytes.unwrap_or(-1))
        })
        .then_with(|| b.favorite.cmp(&a.favorite))
        .then_with(|| b.plays.cmp(&a.plays))
        .then_with(|| b.playlists.cmp(&a.playlists))
        .then_with(|| {
            a.track
                .added_at_ms
                .unwrap_or(i64::MAX)
                .cmp(&b.track.added_at_ms.unwrap_or(i64::MAX))
        })
        .then_with(|| id_order(&a.track.id.0, &b.track.id.0))
}

/// The copy to keep (`recommendedCopy`, TrackDuplicates.kt:642); the first of equals. Panics on
/// an empty list, as Kotlin's `first()`.
pub fn recommended_copy(copies: &[DuplicateCopy]) -> DuplicateCopy {
    copies
        .iter()
        .min_by(|a, b| keep_order(a, b))
        .cloned()
        .expect("a duplicate group has copies")
}

/// The copy of `group` to keep: the one the listener picked, else the recommended one.
pub fn chosen_survivor<'a>(
    group: &'a DuplicateGroup,
    picks: &HashSet<String>,
) -> &'a DuplicateCopy {
    let mut picked = group
        .copies
        .iter()
        .filter(|c| picks.contains(&c.track.id.0));
    match (picked.next(), picked.next()) {
        (Some(only), None) => only,
        _ => &group.recommended,
    }
}

/// `picks` after the listener chose `chosen` in `group`: that copy, and no other of the group.
pub fn picks_after_choosing(
    picks: &HashSet<String>,
    group: &DuplicateGroup,
    chosen: &str,
) -> HashSet<String> {
    let members: HashSet<&str> = group.copies.iter().map(|c| c.track.id.0.as_str()).collect();
    let mut out: HashSet<String> = picks
        .iter()
        .filter(|p| !members.contains(p.as_str()))
        .cloned()
        .collect();
    out.insert(chosen.to_owned());
    out
}

/// `picks` after the page read its `groups` again: those whose copy is still listed.
pub fn picks_after_scan(picks: &HashSet<String>, groups: &[DuplicateGroup]) -> HashSet<String> {
    let listed: HashSet<&str> = groups
        .iter()
        .flat_map(|g| g.copies.iter().map(|c| c.track.id.0.as_str()))
        .collect();
    picks
        .iter()
        .filter(|p| listed.contains(p.as_str()))
        .cloned()
        .collect()
}

/// A group's copies with their facts and the recommendation (`describeDuplicateGroup`). `plays`
/// is each track's listens, `favorites` the hearted ids, `playlist_counts` how many playlists
/// hold each.
pub fn describe_duplicate_group(
    group: &[TrackDescriptor],
    plays: &dyn Fn(&str) -> i32,
    favorites: &HashSet<String>,
    playlist_counts: &HashMap<String, usize>,
) -> DuplicateGroup {
    let copies: Vec<DuplicateCopy> = group
        .iter()
        .map(|track| {
            let format = copy_format(track);
            DuplicateCopy {
                lossless: format
                    .as_deref()
                    .is_some_and(|f| LOSSLESS_FORMATS.contains(&f)),
                format,
                bitrate_kbps: estimated_bitrate_kbps(track),
                plays: plays(&track.id.0),
                favorite: favorites.contains(&track.id.0),
                playlists: playlist_counts.get(&track.id.0).copied().unwrap_or(0),
                track: track.clone(),
            }
        })
        .collect();
    let recommended = recommended_copy(&copies);
    DuplicateGroup {
        copies,
        recommended,
    }
}

/// "34.2" for 34 200 000 bytes; whole numbers from 100 MB up, where a decimal is noise.
pub fn megabytes_label(bytes: i64, separator: char) -> String {
    let megabytes = bytes as f64 / 1_000_000.0;
    let tenths = round_to_int(megabytes * 10.0);
    // By the rounded figure: 99.96 MB is "100", not "100.0".
    if tenths >= 1_000 {
        return round_to_int(megabytes).to_string();
    }
    format!("{}{separator}{}", tenths / 10, tenths % 10)
}

/// The decimal separator CLDR gives an ISO 639 language code.
pub fn decimal_separator_for(language: &str) -> char {
    match lj_tags::kt::lowercase(language).as_str() {
        "ar" => '\u{066B}',
        "de" | "es" | "fr" | "id" | "in" | "it" | "pl" | "pt" | "ro" | "ru" | "tr" | "uk" => ',',
        _ => '.',
    }
}

#[cfg(test)]
#[path = "groups_tests.rs"]
mod tests;
