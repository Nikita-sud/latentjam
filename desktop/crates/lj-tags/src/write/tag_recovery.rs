// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: write/TagRecovery.kt

//! Finishes saves a crash interrupted: an interrupted patch is rolled back from its saved bytes, an
//! interrupted rewrite finished forward from its verified staged copy or put back from its verified
//! backup. Every action amounts to "make the file equal these checksummed bytes", so a crash during
//! recovery is recovered by running recovery again. A file someone else has since changed is left
//! exactly as found.
//!
//! Preconditions the caller enforces: [`TagRecovery::recover`] never runs on a record whose file
//! has a save in flight, and [`TagRecovery::sweep`] never runs while any save is in flight on the
//! same store.

use std::collections::HashSet;
use std::io;

use super::journal::{Journal, JournalRecord, JournalState};
use super::patch_backup::{HeldBytes, PatchBackup, Whose};
use super::write_files::{length, read, AtomicReplacer, FileOps, RecoveryDirectory, TargetFile};
use crate::kt;
use crate::tag_io::RandomAccessSource;
use crate::write_plan::COPY_CHUNK;

/// One byte in this many may fit neither of a save's own files before the file is taken for another one.
const FOREIGN_SHARE: i64 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The edit is in the file, verified.
    Completed,
    /// The file is its original again; the edit was not saved.
    RolledBack,
    /// The original was copied back from its backup; the edit was not saved.
    Restored,
    /// Someone else changed the file after the crash. It was left exactly as found.
    Foreign,
    /// Neither finished nor undone: the store or the file could not be read or written.
    Stuck,
}

/// Whether a track with an open record is whole ([`TagRecovery::condition`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackCondition {
    /// Its original or the finished edit, proven by its bytes or by the journal.
    Whole,
    /// It may hold part old bytes and part new, or could not be checked.
    MayBeTorn,
}

/// What [`TagRecovery::keep_whole_copy`] wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeptCopy {
    /// The song as it was before the save.
    Original,
    /// The song with the save's new tags (only when no copy of the original verified).
    Edited,
}

pub struct TagRecovery<'a> {
    directory: &'a dyn RecoveryDirectory,
    replacer: Option<&'a dyn AtomicReplacer>,
    journal: Journal<'a>,
}

impl<'a> TagRecovery<'a> {
    pub fn new(
        directory: &'a dyn RecoveryDirectory,
        replacer: Option<&'a dyn AtomicReplacer>,
    ) -> TagRecovery<'a> {
        TagRecovery {
            directory,
            replacer,
            journal: Journal::new(directory),
        }
    }

    pub fn pending(&self) -> io::Result<Vec<JournalRecord>> {
        self.journal.open()
    }

    /// Finishes `record` on `target`, which must be the file the record names, opened for writing.
    pub fn recover(&self, record: &JournalRecord, target: &dyn TargetFile) -> Outcome {
        if !self.forced(record) {
            return Outcome::Stuck;
        }
        self.recover_forced(record, target)
    }

    /// Finishes `record` on `target` for the user's "Finish now": as [`TagRecovery::recover`],
    /// except that a patch cut off before its `Done` whose every write landed is kept, not rolled
    /// back. Not a Kotlin port: the phone undoes such a patch, and the user's edit with it.
    ///
    /// Kept only on the evidence [`TagRecovery::settle`] keeps it on: the track is not its
    /// original ([`PatchBackup::matches`]), it is the complete patch ([`PatchBackup::applied`]:
    /// the planned length, every write read back, the bytes outside them unchanged) and a tag
    /// codec reads it. A patch the writer had begun to roll back (`RollingBack`) found its edit
    /// wrong and is rolled back whatever its bytes; a rewrite is finished forward or put back as
    /// `recover` does, never dropped. Anything else, a patch cut off partway or a track another
    /// program has changed since, goes exactly as `recover` takes it.
    pub fn finish(&self, record: &JournalRecord, target: &dyn TargetFile) -> Outcome {
        if !self.forced(record) {
            return Outcome::Stuck;
        }
        let complete = (|| -> io::Result<bool> {
            if record.state != JournalState::PatchPrepared {
                return Ok(false);
            }
            target.force()?; // What is read next must be what storage holds.
            let Some(backup) = self.patch_backup(record)? else {
                return Ok(false);
            };
            Ok(!backup.matches(target)? && backup.applied(target)? && reads(target)?)
        })();
        match complete {
            Ok(true) => self
                .close(record, JournalState::Done, Outcome::Completed)
                .unwrap_or(Outcome::Stuck),
            Ok(false) => self.recover_forced(record, target),
            Err(_) => Outcome::Stuck,
        }
    }

    /// Finishes `record` on `target` the way its bytes already are, for a new save of the track:
    /// what the library and the editor read from a whole track is what stays in it. Not a Kotlin
    /// port.
    ///
    /// A track that is its original is closed as rolled back: a prepared or begun rewrite is
    /// dropped, not finished forward into an edit the editor never showed. A track that is the
    /// complete patch ([`PatchBackup::applied`], and its tags read) or the rewrite's new file is
    /// closed as done: not undone under an editor that shows the edit. Not one byte of the track
    /// is written for either. A patch the writer had begun to roll back (`RollingBack`) found its
    /// edit wrong, so it is rolled back even when every write landed; that, and a track that is
    /// neither, goes as [`TagRecovery::recover`] does, which changes the track: the caller then
    /// compares what it reads with what the editor showed.
    pub fn settle(&self, record: &JournalRecord, target: &dyn TargetFile) -> Outcome {
        if !self.forced(record) {
            return Outcome::Stuck;
        }
        let found = (|| -> io::Result<Option<Outcome>> {
            target.force()?; // What is read next must be what storage holds.
            Ok(match record.state {
                JournalState::PatchPrepared => match self.patch_backup(record)? {
                    Some(b) if b.matches(target)? => Some(Outcome::RolledBack),
                    Some(b) if b.applied(target)? && reads(target)? => Some(Outcome::Completed),
                    _ => None,
                },
                JournalState::ReplacePrepared | JournalState::Replacing => {
                    if matches(target, record.final_length, record.staged_crc)? {
                        Some(Outcome::Completed)
                    } else if matches(target, record.original_length, record.original_crc)? {
                        Some(Outcome::RolledBack)
                    } else {
                        None
                    }
                }
                _ => None,
            })
        })();
        match found {
            Ok(Some(Outcome::Completed)) => self
                .close(record, JournalState::Done, Outcome::Completed)
                .unwrap_or(Outcome::Stuck),
            Ok(Some(_)) => self
                .close(record, JournalState::RolledBack, Outcome::RolledBack)
                .unwrap_or(Outcome::Stuck),
            Ok(None) => self.recover_forced(record, target),
            Err(_) => Outcome::Stuck,
        }
    }

    /// A killed process leaves its last record readable before it is on storage: forced, and its
    /// file listed durably, before anything is done on its word.
    fn forced(&self, record: &JournalRecord) -> bool {
        let forced = (|| -> io::Result<bool> {
            let Some(file) = self.directory.open(&record.journal_name())? else {
                return Ok(false);
            };
            file.force()?;
            drop(file);
            self.directory.sync()?;
            Ok(true)
        })();
        matches!(forced, Ok(true))
    }

    fn recover_forced(&self, record: &JournalRecord, target: &dyn TargetFile) -> Outcome {
        match record.state {
            JournalState::PatchPrepared | JournalState::RollingBack => {
                self.roll_back_patch(record, target, None)
            }
            JournalState::ReplacePrepared | JournalState::Replacing => {
                if record.atomic {
                    self.finish_atomic(record, target)
                } else {
                    self.finish_copy_over(record, target, false)
                }
            }
            _ => Outcome::Completed,
        }
    }

    /// Gives up on `record`: journals `Abandoned` and deletes the save's files. Only for an
    /// explicit user action. A failure leaves the record open for another try.
    pub fn abandon(&self, record: &JournalRecord) {
        let _ = self.close(record, JournalState::Abandoned, Outcome::Foreign);
    }

    /// Whether the track `record` names is whole, looked at without writing (`target`: the track
    /// opened read-only, `None` when it could not be opened). Not a Kotlin port.
    ///
    /// `Whole` only when the bytes, or the journal, prove it: a patch's file is its original or
    /// the complete patch ([`PatchBackup::matches`], [`PatchBackup::applied`]); a rewrite caught
    /// copying over the track is its original or its new file by length and checksum; a rewrite
    /// that only got as far as `ReplacePrepared` never wrote a byte of the track (the writer
    /// journals `Replacing` first), and an atomic one replaces it in one rename. Anything that
    /// cannot be read or checked may be torn.
    pub fn condition(
        &self,
        record: &JournalRecord,
        target: Option<&dyn RandomAccessSource>,
    ) -> TrackCondition {
        let whole = || -> io::Result<bool> {
            match record.state {
                JournalState::ReplacePrepared => Ok(true),
                JournalState::PatchPrepared | JournalState::RollingBack => {
                    let Some(target) = target else {
                        return Ok(false);
                    };
                    let Some(backup) = self.patch_backup(record)? else {
                        return Ok(false);
                    };
                    Ok(backup.matches(target)? || backup.applied(target)?)
                }
                JournalState::Replacing => {
                    let Some(target) = target else {
                        return Ok(false);
                    };
                    Ok(matches(target, record.final_length, record.staged_crc)?
                        || matches(target, record.original_length, record.original_crc)?)
                }
                _ => Ok(true),
            }
        };
        if whole().unwrap_or(false) {
            TrackCondition::Whole
        } else {
            TrackCondition::MayBeTorn
        }
    }

    /// Writes a whole copy of the song from what `record`'s save kept into `out`, forced and read
    /// back, for a Forget of a track that may be torn: the verified backup of the original, else
    /// the original rebuilt from the track and the saved bytes of a patch, else the verified
    /// staged new file. `Ok(None)` when the store holds no copy that verifies (`out` may then hold
    /// part of one). Nothing in the store or the track is changed. Not a Kotlin port.
    pub fn keep_whole_copy(
        &self,
        record: &JournalRecord,
        target: Option<&dyn RandomAccessSource>,
        out: &dyn TargetFile,
    ) -> io::Result<Option<KeptCopy>> {
        if self.copy_store_file(
            &record.backup_name(),
            record.original_length,
            record.original_crc,
            out,
        )? {
            return Ok(Some(KeptCopy::Original));
        }
        // Whoever left the track as it is, the copy is the original exactly when it reads back as
        // one: the track itself is only read.
        if let (Some(target), Some(backup)) = (target, self.patch_backup(record)?) {
            FileOps::copy_over(target, out)?;
            backup.restore(out)?;
            if backup.matches(out)? {
                return Ok(Some(KeptCopy::Original));
            }
        }
        if self.copy_store_file(
            &record.staged_name(),
            record.final_length,
            record.staged_crc,
            out,
        )? {
            return Ok(Some(KeptCopy::Edited));
        }
        Ok(None)
    }

    fn patch_backup(&self, record: &JournalRecord) -> io::Result<Option<PatchBackup>> {
        Ok(match self.directory.open(&record.patch_name())? {
            Some(file) => FileOps::read_all(&*file)?.and_then(|b| PatchBackup::decode(&b)),
            None => None,
        })
    }

    /// What the writer read back before its roll-back, when it kept it whole.
    fn held(&self, record: &JournalRecord) -> io::Result<Option<HeldBytes>> {
        Ok(match self.directory.open(&record.held_name())? {
            Some(file) => FileOps::read_all(&*file)?.and_then(|b| HeldBytes::decode(&b)),
            None => None,
        })
    }

    /// Copies store file `name` into `out` if it is what the record says; `true` once `out`
    /// reads back as it.
    fn copy_store_file(
        &self,
        name: &str,
        length: i64,
        crc: i64,
        out: &dyn TargetFile,
    ) -> io::Result<bool> {
        let Some(source) = self.directory.open(name)? else {
            return Ok(false);
        };
        if !matches(&*source, length, crc)? {
            return Ok(false);
        }
        FileOps::copy_over(&*source, out)?;
        out.force()?;
        matches(out, length, crc)
    }

    /// Deletes every store file that no open save needs, from one listing. A listing that fails
    /// deletes nothing.
    pub fn sweep(&self) {
        let _ = (|| -> io::Result<()> {
            let names = self.directory.names()?;
            let open: HashSet<String> = self
                .journal
                .open_among(&names)?
                .into_iter()
                .map(|r| r.write_id)
                .collect();
            for name in &names {
                if open.contains(kt::substring_before(name, '.')) {
                    continue;
                }
                // One file that will not go must not keep the others, or the sync, from happening.
                let _ = self.directory.delete(name);
            }
            // Even with nothing to delete: a killed process may have left a delete that is not durable.
            self.directory.sync()
        })();
    }

    pub(crate) fn roll_back_patch(
        &self,
        record: &JournalRecord,
        target: &dyn TargetFile,
        known: Option<&PatchBackup>,
    ) -> Outcome {
        let attempt = || -> io::Result<Outcome> {
            target.force()?; // What is read next must be what storage holds.
            let loaded;
            let backup = match known {
                Some(b) => Some(b),
                None => {
                    loaded = match self.directory.open(&record.patch_name())? {
                        Some(file) => {
                            FileOps::read_all(&*file)?.and_then(|b| PatchBackup::decode(&b))
                        }
                        None => None,
                    };
                    loaded.as_ref()
                }
            };
            let Some(backup) = backup else {
                return Ok(Outcome::Stuck);
            };
            if backup.matches(target)? {
                return self.close(record, JournalState::RolledBack, Outcome::RolledBack);
            }
            // Only the writer's in-process roll-back (`known` given) skips the question of whose
            // change this is: it undoes what it has just written.
            if known.is_none() {
                match backup.judge(target, self.held(record)?.as_ref())? {
                    Whose::Ours => {}
                    Whose::Theirs => {
                        return self.close(record, JournalState::Abandoned, Outcome::Foreign)
                    }
                    // Left exactly as found, and so is the store: closing would delete the only
                    // copy of the original if storage, not a person, put that byte there.
                    // Forget keeps a whole copy beside the file before it gives the save up.
                    Whose::Unsure => return Ok(Outcome::Stuck),
                }
            }
            backup.restore(target)?;
            if backup.matches(target)? {
                self.close(record, JournalState::RolledBack, Outcome::RolledBack)
            } else {
                Ok(Outcome::Stuck)
            }
        };
        attempt().unwrap_or(Outcome::Stuck)
    }

    /// Finish forward from the staged copy, else put the backup back.
    pub(crate) fn finish_copy_over(
        &self,
        record: &JournalRecord,
        target: &dyn TargetFile,
        own_copy: bool,
    ) -> Outcome {
        let attempt = || -> io::Result<Outcome> {
            target.force()?;
            if matches(target, record.final_length, record.staged_crc)? {
                return self.close(record, JournalState::Done, Outcome::Completed);
            }
            // Not one byte of ours was written before REPLACING; a different file is someone else's.
            if record.state == JournalState::ReplacePrepared
                && !matches(target, record.original_length, record.original_crc)?
            {
                return self.close(record, JournalState::Abandoned, Outcome::Foreign);
            }
            // Mid-replace the file is part new copy, part original. One that is neither is not the
            // file this save was writing: nothing is copied over it.
            if record.state == JournalState::Replacing
                && !own_copy
                && self.not_left_by_this_copy(record, target)?
            {
                return Ok(Outcome::Stuck);
            }
            if self.copy_verified(
                &record.staged_name(),
                record.final_length,
                record.staged_crc,
                record,
                target,
            ) {
                return self.close(record, JournalState::Done, Outcome::Completed);
            }
            if matches(target, record.original_length, record.original_crc)? {
                return self.close(record, JournalState::RolledBack, Outcome::RolledBack);
            }
            if self.copy_verified(
                &record.backup_name(),
                record.original_length,
                record.original_crc,
                record,
                target,
            ) {
                return self.close(record, JournalState::Restored, Outcome::Restored);
            }
            Ok(Outcome::Stuck)
        };
        attempt().unwrap_or(Outcome::Stuck)
    }

    /// An atomic replace: the rename either happened or it did not.
    pub(crate) fn finish_atomic(&self, record: &JournalRecord, target: &dyn TargetFile) -> Outcome {
        let attempt = || -> io::Result<Outcome> {
            target.force()?;
            if matches(target, record.final_length, record.staged_crc)? {
                return self.close(record, JournalState::Done, Outcome::Completed);
            }
            if !matches(target, record.original_length, record.original_crc)? {
                return self.close(record, JournalState::Abandoned, Outcome::Foreign);
            }
            if let Some(replacer) = self.replacer {
                if self.store_file_matches(
                    &record.staged_name(),
                    record.final_length,
                    record.staged_crc,
                )? {
                    let replaced = replacer.replace(&record.target, &record.staged_name())?;
                    return if matches(&*replaced, record.final_length, record.staged_crc)? {
                        drop(replaced);
                        self.close(record, JournalState::Done, Outcome::Completed)
                    } else {
                        Ok(Outcome::Stuck)
                    };
                }
            }
            self.close(record, JournalState::RolledBack, Outcome::RolledBack)
        };
        attempt().unwrap_or(Outcome::Stuck)
    }

    /// Journals `state`, then deletes the save's files and its journal under one directory sync.
    /// The append's error is the error; the deletes are best effort (sweep removes what is left).
    pub(crate) fn close(
        &self,
        record: &JournalRecord,
        state: JournalState,
        outcome: Outcome,
    ) -> io::Result<Outcome> {
        self.journal.append(&record.with_state(state))?;
        let _ = (|| -> io::Result<()> {
            let names = self.directory.names()?;
            for name in [
                record.patch_name(),
                record.held_name(),
                record.staged_name(),
                record.backup_name(),
                record.journal_name(),
            ] {
                if names.contains(&name) {
                    self.directory.delete(&name)?;
                }
            }
            self.directory.sync()
        })();
        Ok(outcome)
    }

    fn store_file_matches(&self, name: &str, length: i64, crc: i64) -> io::Result<bool> {
        match self.directory.open(name)? {
            Some(file) => matches(&*file, length, crc),
            None => Ok(false),
        }
    }

    /// Whether `target` cannot be what a copy-over of this save left behind, cut off anywhere:
    /// judged by the share of bytes, over the part all three files share, that are neither the
    /// staged copy's, the original's, nor zero. Only while both store files are what the record says.
    fn not_left_by_this_copy(
        &self,
        record: &JournalRecord,
        target: &dyn RandomAccessSource,
    ) -> io::Result<bool> {
        let Some(staged) = self.directory.open(&record.staged_name())? else {
            return Ok(false);
        };
        let Some(backup) = self.directory.open(&record.backup_name())? else {
            return Ok(false);
        };
        if !matches(&*staged, record.final_length, record.staged_crc)? {
            return Ok(false);
        }
        if !matches(&*backup, record.original_length, record.original_crc)? {
            return Ok(false);
        }
        let common = length(target).min(length(&*staged)).min(length(&*backup));
        let allowed = common / FOREIGN_SHARE;
        let mut unexplained = 0i64;
        let mut position = 0i64;
        while position < common {
            let count = i64::from(COPY_CHUNK).min(common - position);
            let (Some(bytes), Some(from_staged), Some(from_backup)) = (
                read(target, position, count)?,
                read(&*staged, position, count)?,
                read(&*backup, position, count)?,
            ) else {
                return Ok(false);
            };
            for i in 0..count as usize {
                let byte = bytes[i];
                if byte != 0 && byte != from_staged[i] && byte != from_backup[i] {
                    unexplained += 1;
                }
            }
            if unexplained > allowed {
                return Ok(true);
            }
            position += count;
        }
        Ok(false)
    }

    /// Copies store file `name` over `target` if it still is what the record says, and checks the
    /// result. Any failure is `false`.
    fn copy_verified(
        &self,
        name: &str,
        length: i64,
        crc: i64,
        record: &JournalRecord,
        target: &dyn TargetFile,
    ) -> bool {
        let attempt = || -> io::Result<bool> {
            let Some(source) = self.directory.open(name)? else {
                return Ok(false);
            };
            if !matches(&*source, length, crc)? {
                return Ok(false);
            }
            if record.state != JournalState::Replacing {
                self.journal
                    .append(&record.with_state(JournalState::Replacing))?;
            }
            FileOps::copy_over(&*source, target)?;
            target.force()?;
            matches(target, length, crc)
        };
        attempt().unwrap_or(false)
    }
}

/// Whether a tag codec reads `file` and takes its tags for editable.
fn reads(file: &dyn RandomAccessSource) -> io::Result<bool> {
    Ok(crate::tag_codec::read(file)?.is_some_and(|t| t.editable()))
}

fn matches(file: &dyn RandomAccessSource, size: i64, crc: i64) -> io::Result<bool> {
    Ok(crc >= 0 && length(file) == size && FileOps::crc(file)? == Some(crc))
}
