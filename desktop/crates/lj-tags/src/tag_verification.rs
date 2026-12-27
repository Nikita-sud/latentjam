// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagVerification.kt

//! How a write is checked: the file read back must say what [`TagSnapshot::expected_after`]
//! predicts, its audio must be the same bytes, and everything the editor does not own must be
//! unchanged. The comparison rules live here once, so the tests and the save path cannot drift.

use crate::tag_codec::Codec;
use crate::tag_io::Source;
use crate::tag_model::{CoverEdit, TagEdits, TagSnapshot};

/// Inventory entries that belong to the lyrics: removing the lyrics removes every one of them.
pub const LYRICS_ENTRY: &str = "lyrics:";

/// Inventory entries that repeat the genre (ID3 `TXXX:GENRE`): any genre edit removes them.
pub const GENRE_ENTRY: &str = "genre:";

/// The same of the album artist (ID3 `TXXX:ALBUM ARTIST` and its other spellings).
pub const ALBUM_ARTIST_ENTRY: &str = "album artist:";

/// Inventory entries of the original-release date fields, pinned byte for byte except by a write
/// that moves one: then [`TagSnapshot::original_dates`] pins their values instead.
pub const ORIGINAL_ENTRY: &str = "original:";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Check {
    /// The file was not editable to begin with; nothing written to it can verify.
    Editable,
    /// The tag version changed, other than an untagged MP3 gaining its first (ID3v2.3) tag.
    Version,
    /// A field reads back other than the edit predicts.
    ReadBack,
    /// The audio differs, or could not be digested on either side.
    Audio,
    /// Data the editor does not own changed.
    Inventory,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub check: Check,
    pub detail: String,
}

impl Failure {
    fn new(check: Check, detail: String) -> Failure {
        Failure { check, detail }
    }
}

impl std::fmt::Display for Failure {
    /// Kotlin's data-class `toString`, which the writer's messages carry.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Failure(check={:?}, detail={})", self.check, self.detail)
    }
}

/// What a file said before a write: all an in-place check needs, captured before any byte moves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Baseline {
    pub snapshot: TagSnapshot,
    pub inventory: Vec<String>,
}

pub fn baseline(codec: Codec, source: &dyn Source) -> Baseline {
    Baseline {
        snapshot: codec.read_from(source),
        inventory: codec.inventory(source),
    }
}

/// Read-back and inventory checks of `after` against `baseline`, with no audio pass.
pub fn verify_tags(
    codec: Codec,
    baseline: &Baseline,
    after: &dyn Source,
    edits: &TagEdits,
) -> Vec<Failure> {
    if let Some(refusal) = baseline.snapshot.refusal {
        return vec![Failure::new(
            Check::Editable,
            format!("the original was refused: {refusal:?}"),
        )];
    }
    let mut failures = read_back_failures(&baseline.snapshot, edits, &codec.read_from(after));
    let moves_original =
        baseline.snapshot.expected_after(edits).original_dates != baseline.snapshot.original_dates;
    let comparable = |list: Vec<String>| -> Vec<String> {
        if moves_original {
            list.into_iter()
                .filter(|e| !e.starts_with(ORIGINAL_ENTRY))
                .collect()
        } else {
            list
        }
    };
    let expected = comparable(expected_inventory(&baseline.inventory, edits));
    let actual = comparable(codec.inventory(after));
    if expected != actual {
        failures.push(Failure::new(
            Check::Inventory,
            format!("expected {expected:?}\nactual   {actual:?}"),
        ));
    }
    failures
}

/// Every way `after` fails to be a correct write of `edits` onto `before`; empty when it verifies.
pub fn verify(
    codec: Codec,
    before: &dyn Source,
    after: &dyn Source,
    edits: &TagEdits,
) -> Vec<Failure> {
    let mut failures = verify_tags(codec, &baseline(codec, before), after, edits);
    if failures.iter().any(|f| f.check == Check::Editable) {
        return failures;
    }
    let audio_before = codec.audio_digest(before);
    let audio_after = codec.audio_digest(after);
    if !audio_matches(audio_before, audio_after) {
        failures.push(Failure::new(
            Check::Audio,
            format!("digest {audio_before:?} before, {audio_after:?} after"),
        ));
    }
    failures
}

/// `after` against what a correct write of `edits` onto `before` reads back as.
pub fn read_back_failures(
    before: &TagSnapshot,
    edits: &TagEdits,
    after: &TagSnapshot,
) -> Vec<Failure> {
    let mut failures = Vec::new();
    // The only version change allowed: an untagged MP3 that gains its first tag, always ID3v2.3.
    let version_ok =
        after.version == before.version || (before.version == "none" && after.version == "ID3v2.3");
    if !version_ok {
        failures.push(Failure::new(
            Check::Version,
            format!("{} became {}", before.version, after.version),
        ));
    }
    let expected = before.expected_after(edits);
    // After a removal, which picture comes next is not predicted.
    let next_cover = if edits.cover == CoverEdit::Remove {
        None
    } else {
        after.next_cover.clone()
    };
    let comparable = TagSnapshot {
        version: expected.version.clone(),
        next_cover,
        ..after.clone()
    };
    if comparable != expected {
        failures.push(Failure::new(
            Check::ReadBack,
            format!("expected {expected:?}\nactual   {after:?}"),
        ));
    }
    failures
}

/// Equal digests, and never a match when either side could not be digested.
pub fn audio_matches(before: Option<i64>, after: Option<i64>) -> bool {
    before.is_some() && before == after
}

/// The inventory a correct write of `edits` leaves behind a file whose inventory was `before`.
pub fn expected_inventory(before: &[String], edits: &TagEdits) -> Vec<String> {
    let normalized = edits.normalized();
    before
        .iter()
        .filter(|e| {
            !((normalized.lyrics.as_deref() == Some("") && e.starts_with(LYRICS_ENTRY))
                || (normalized.genre.is_some() && e.starts_with(GENRE_ENTRY))
                || (normalized.album_artist.is_some() && e.starts_with(ALBUM_ARTIST_ENTRY)))
        })
        .cloned()
        .collect()
}
