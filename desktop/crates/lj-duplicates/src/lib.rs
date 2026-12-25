// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The phone's audio duplicate finder (`TrackDuplicates.kt`) and its merge of copies
//! (`DuplicateMergeAction.kt`), with no window in it.
//!
//! - [`scan`]: which tracks are copies of one recording, from their stored audio vectors, their
//!   declared lengths and, for the pairs that rule cannot settle, their tags and sound lengths.
//! - [`groups`]: the facts beside each copy, the copy the finder recommends keeping, and the
//!   size labels.
//! - [`merge`]: a merge moves a group's playlist rows, hearts and listens to the kept copy and
//!   hides the others, or hands their files to the caller to delete (the window moves them to
//!   the Trash). It deletes no file itself and writes no music file. The desktop adds what the
//!   phone has not: a [`merge::MergeJournal`] from which [`merge::undo_merge`] puts it all back.
//! - [`pending`]: the record of a merge under way, from which a merge the program did not see to
//!   its end is finished at the next start.
//!
//! The "not duplicates" verdicts and the record of merged copies live in `lj_backup`
//! (`dismissals`, `merges`), because a backup restore reads both.
//!
//! A separate crate rather than part of `lj-library`: a merge rewrites the listening history and
//! the favourites (`lj-history`), which `lj-library` does not depend on, and the finder reads the
//! records a restore keeps (`lj-backup`), which depends on `lj-library` itself.

pub mod groups;
pub mod merge;
pub mod parts;
pub mod pending;
pub mod records;
pub mod scan;

pub use groups::{
    chosen_survivor, copy_format, decimal_separator_for, describe_duplicate_group,
    effective_bitrate_kbps, estimated_bitrate_kbps, megabytes_label, picks_after_choosing,
    picks_after_scan, recommended_copy, DuplicateCopy, DuplicateGroup,
};
pub use merge::{
    can_delete_duplicate_files, carry_smart_exclusions, duplicate_copies_to_remove, has_file,
    journal_without, merge_duplicate_group, merged_membership, perform_duplicate_merge,
    perform_merge_of, undo_merge, MergeError, MergeHooks, MergeJournal, MergeOutcome,
};
pub use parts::ReleaseParts;
pub use scan::{
    audio_duplicate_groups, find_audio_duplicates, is_duplicate_pair, is_duplicate_verdict,
    names_same_recording, same_recording_id, sound_length_ms, DuplicateEvidence, DuplicateScan,
    EvidenceLimits, Gatherers, Scan, ScanError, UndecidedPair, DUPLICATE_LENGTH_TOLERANCE_MS,
    DUPLICATE_MAX_LENGTH_GAP_MS, DUPLICATE_SIMILARITY, MAX_UNDECIDED_DUPLICATE_PAIRS,
    SAME_RECORDING_LENGTH_TOLERANCE_MS, SAME_RECORDING_SIMILARITY_SLACK,
};
