// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: write/DurableWriter.kt
//
// Where Kotlin lets an exception escape `write` (an I/O error while capturing the patch backup, a
// write id holding a '.'), this answers `Failed` instead: a library call must not panic in a build
// that aborts on panic. The messages Kotlin builds itself are kept word for word; those it takes
// from an exception carry the `io::Error` text instead.
//
// Not in Kotlin: a rewrite asks the replacer first how it can be put in place
// (`AtomicReplacer::way`). A track with more than one name, or a link whose file is on another
// volume than the store, is copied over from a verified backup, as a save without a replacer is,
// so the file itself takes the edit and every name of it keeps showing it.

use std::cell::RefCell;
use std::io;

use super::journal::{Journal, JournalRecord, JournalState};
use super::patch_backup::{HeldBytes, PatchBackup};
use super::tag_recovery::{Outcome, TagRecovery};
use super::write_files::{
    is_storage_full, length, read, AppendingSink, AtomicReplacer, FileOps, RecoveryDirectory,
    ReplaceWay, TargetFile,
};
use crate::kt;
use crate::tag_codec::{self, Codec};
use crate::tag_io::{RandomAccessSource, Reader};
use crate::tag_model::{TagEdits, TagRefusal};
use crate::tag_verification::{self, Baseline};
use crate::write_plan::{self, InPlacePatch, OutputSegment, StreamError, WritePlan};

const CHANGED: &str = "the file changed while it was being saved";
const ID_TAKEN: &str = "the recovery store could not give this save a fresh id";
const STORE_MARGIN: i64 = 64 * 1024;
const TARGET_MARGIN: i64 = 64 * 1024;
const REWRITE_MARGIN: i64 = 16 * 1024 * 1024;

/// What became of one file's save. Only `RecoveryPending` can leave the file other than whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteResult {
    /// The edit asked for what the file already says. Nothing was opened for writing.
    NoChange,
    /// The file holds the verified edit.
    Saved {
        new_length: i64,
        rewritten: bool,
    },
    Refused(TagRefusal),
    /// The app's store or the file's volume lacks room. Nothing was touched.
    NotEnoughSpace,
    /// The file is exactly as it was. `touched`: it held other bytes in between (a copy over it
    /// began, and its backup was put back).
    Failed {
        detail: String,
        touched: bool,
    },
    /// The file may be partly written. Its journal record is open, and [`TagRecovery`] finishes it.
    RecoveryPending(String),
}

impl WriteResult {
    fn failed(detail: impl Into<String>) -> WriteResult {
        WriteResult::Failed {
            detail: detail.into(),
            touched: false,
        }
    }
}

/// Why staging a rewrite stopped: Kotlin's exception types there.
enum StageError {
    Refused(TagRefusal),
    Io(io::Error),
    Check(String),
}

impl From<io::Error> for StageError {
    fn from(e: io::Error) -> Self {
        StageError::Io(e)
    }
}

fn check(condition: bool, message: impl FnOnce() -> String) -> Result<(), StageError> {
    if condition {
        Ok(())
    } else {
        Err(StageError::Check(message()))
    }
}

/// A codec call over a file, with the first read error as the error (Kotlin's IOException).
fn over<T>(source: &dyn RandomAccessSource, f: impl FnOnce(&Reader) -> T) -> io::Result<T> {
    let reader = Reader::new(source);
    let value = f(&reader);
    reader.finish(value)
}

/// Saves tag edits into one file so that at every instant it is either its original or the
/// verified edit.
///
/// - In place: the bytes about to be overwritten are saved to the store first. The patch is
///   written, forced, read back and verified. Any failure puts the saved bytes back.
/// - Rewrite: the new file is staged in the store and verified, the original backed up and
///   verified, and only then is the track overwritten. With an [`AtomicReplacer`] a rename
///   replaces the file instead, and no backup is needed.
pub struct DurableWriter<'a> {
    directory: &'a dyn RecoveryDirectory,
    new_write_id: RefCell<Box<dyn FnMut() -> String + 'a>>,
    replacer: Option<&'a dyn AtomicReplacer>,
    journal: Journal<'a>,
    recovery: TagRecovery<'a>,
}

impl<'a> DurableWriter<'a> {
    pub fn new(
        directory: &'a dyn RecoveryDirectory,
        new_write_id: impl FnMut() -> String + 'a,
        replacer: Option<&'a dyn AtomicReplacer>,
    ) -> DurableWriter<'a> {
        DurableWriter {
            directory,
            new_write_id: RefCell::new(Box::new(new_write_id)),
            replacer,
            journal: Journal::new(directory),
            recovery: TagRecovery::new(directory, replacer),
        }
    }

    /// Saves `edits` into `target`, the file the platform knows as `key`. `target_free_bytes` is
    /// the free space on the file's volume, `None` when unknown. `path` goes into the journal.
    pub fn write(
        &self,
        key: &str,
        target: &dyn TargetFile,
        edits: &TagEdits,
        target_free_bytes: Option<i64>,
        path: Option<&str>,
    ) -> WriteResult {
        let prepared =
            (|| -> io::Result<Result<(i64, Codec, Baseline, WritePlan), WriteResult>> {
                // A store that cannot be listed fails the save: a record it could not rule out may be
                // an interrupted save of this very file.
                if let Some(r) = self.journal.open()?.into_iter().find(|r| r.target == key) {
                    return Ok(Err(WriteResult::RecoveryPending(r.write_id)));
                }
                // Read before the codec looks at the file.
                let seen_length = length(target);
                let Some(codec) = tag_codec::for_source(target)? else {
                    return Ok(Err(WriteResult::Refused(TagRefusal::UnsupportedFormat)));
                };
                let baseline = over(target, |r| tag_verification::baseline(codec, r))?;
                if let Some(refusal) = baseline.snapshot.refusal {
                    return Ok(Err(WriteResult::Refused(refusal)));
                }
                let plan = tag_codec::plan_safely(codec, target, edits);
                Ok(Ok((seen_length, codec, baseline, plan)))
            })();
        let (seen_length, codec, baseline, plan) = match prepared {
            Err(e) => return WriteResult::failed(message(&e, "the file could not be read")),
            Ok(Err(result)) => return result,
            Ok(Ok(parts)) => parts,
        };
        let context = Context {
            key,
            target,
            codec,
            baseline: &baseline,
            edits,
            seen_length,
            target_free_bytes,
            path,
        };
        match plan {
            WritePlan::NoChange => WriteResult::NoChange,
            WritePlan::Refused(reason) => WriteResult::Refused(reason),
            WritePlan::InPlacePatch(patch) => self.patch(&context, &patch),
            WritePlan::StreamingRewrite(segments) => self.rewrite(&context, &segments),
        }
    }

    fn patch(&self, c: &Context, plan: &InPlacePatch) -> WriteResult {
        let backup = match PatchBackup::capture(c.target, plan) {
            Ok(Some(b)) => b,
            Ok(None) => return WriteResult::failed("the bytes to overwrite could not be read"),
            Err(e) => {
                return WriteResult::failed(message(&e, "the bytes to overwrite could not be read"))
            }
        };
        // Rust's reads ask the file its length on every call (Kotlin's fake does not), so the
        // length is read once more after the capture: a file that grew during it is not patched.
        if backup.original_length != c.seen_length || length(c.target) != c.seen_length {
            return WriteResult::failed(CHANGED);
        }
        let original_length = backup.original_length;
        let saved = backup.encode();
        if self.directory.free_bytes() < saved.len() as i64 + STORE_MARGIN {
            return WriteResult::NotEnoughSpace;
        }
        if lacks_room(plan.new_length(), original_length, c.target_free_bytes) {
            return WriteResult::NotEnoughSpace;
        }
        let Some(write_id) = self.fresh_id() else {
            return WriteResult::failed(ID_TAKEN);
        };
        let mut record = JournalRecord::new(
            &write_id,
            c.key,
            JournalState::PatchPrepared,
            original_length,
            plan.new_length(),
        );
        record.path = c.path.map(str::to_string);
        let prepare = (|| -> io::Result<()> {
            let file = self.directory.create(&record.patch_name())?;
            file.write_at(0, &saved)?;
            file.force()?;
            drop(file);
            self.directory.sync()?;
            self.journal.append(&record)
        })();
        if let Err(e) = prepare {
            self.discard(&record);
            if is_storage_full(&e) {
                return WriteResult::NotEnoughSpace;
            }
            return WriteResult::failed(message(&e, "the save could not be prepared"));
        }

        let problem = (|| -> io::Result<Option<String>> {
            for write in plan.writes() {
                c.target.write_at(write.offset as u64, &write.bytes)?;
            }
            c.target.set_len(plan.new_length() as u64)?;
            // Before any read-back: until the data is on storage a read can come from the page
            // cache and prove nothing.
            c.target.force()?;
            if let Some(p) = written_problem(c.target, plan)? {
                return Ok(Some(p));
            }
            let failures = over(c.target, |r| {
                tag_verification::verify_tags(c.codec, c.baseline, r, c.edits)
            })?;
            Ok(failures.first().map(ToString::to_string))
        })();
        let problem = match problem {
            Ok(p) => p,
            Err(e) => Some(message(&e, "the write failed")),
        };

        let Some(problem) = problem else {
            return match self
                .recovery
                .close(&record, JournalState::Done, Outcome::Completed)
            {
                Ok(_) => WriteResult::Saved {
                    new_length: plan.new_length(),
                    rewritten: false,
                },
                Err(_) => WriteResult::RecoveryPending(record.write_id),
            };
        };
        // Journaled before the first byte is put back, so a crash from here on is recovered as
        // the roll-back the writer began. Roll back all the same if it fails.
        let rolling_back = record.with_state(JournalState::RollingBack);
        self.hold(&record, c.target, plan);
        let _ = self.journal.append(&rolling_back);
        match self
            .recovery
            .roll_back_patch(&rolling_back, c.target, Some(&backup))
        {
            Outcome::RolledBack => WriteResult::failed(problem),
            _ => WriteResult::RecoveryPending(record.write_id),
        }
    }

    fn rewrite(&self, c: &Context, segments: &[OutputSegment]) -> WriteResult {
        let original_length = c.seen_length;
        let new_length = WritePlan::rewrite_length(segments);
        // A track with other names, or whose file a rename cannot reach, is copied over in place.
        let atomic = match self.replacer.map(|r| r.way(c.key)) {
            None | Some(Ok(ReplaceWay::CopyOver)) => false,
            Some(Ok(ReplaceWay::Rename)) => true,
            Some(Err(e)) => return WriteResult::failed(message(&e, "the file cannot be replaced")),
        };
        let store_needed = new_length + if atomic { 0 } else { original_length } + REWRITE_MARGIN;
        if self.directory.free_bytes() < store_needed {
            return WriteResult::NotEnoughSpace;
        }
        if !atomic && lacks_room(new_length, original_length, c.target_free_bytes) {
            return WriteResult::NotEnoughSpace;
        }
        let Some(write_id) = self.fresh_id() else {
            return WriteResult::failed(ID_TAKEN);
        };
        let mut draft = JournalRecord::new(
            &write_id,
            c.key,
            JournalState::ReplacePrepared,
            original_length,
            new_length,
        );
        draft.atomic = atomic;
        draft.path = c.path.map(str::to_string);
        let prepared = match self.stage(&draft, c, segments, new_length) {
            Ok(p) => p,
            Err(error) => {
                self.discard(&draft);
                return match error {
                    StageError::Refused(reason) => WriteResult::Refused(reason),
                    StageError::Io(e) if is_storage_full(&e) => WriteResult::NotEnoughSpace,
                    StageError::Io(e) => {
                        WriteResult::failed(message(&e, "the new file could not be prepared"))
                    }
                    StageError::Check(m) => WriteResult::failed(m),
                };
            }
        };

        let outcome = if atomic {
            self.recovery.finish_atomic(&prepared, c.target)
        } else {
            let replacing = prepared.with_state(JournalState::Replacing);
            // Journaled before the first byte of the track is overwritten.
            if self.journal.append(&replacing).is_err() {
                return WriteResult::RecoveryPending(prepared.write_id);
            }
            self.recovery.finish_copy_over(&replacing, c.target, true)
        };
        match outcome {
            Outcome::Completed => WriteResult::Saved {
                new_length,
                rewritten: true,
            },
            Outcome::RolledBack => {
                WriteResult::failed("the new file did not verify; the original was kept")
            }
            Outcome::Restored => WriteResult::Failed {
                detail: "the new file did not verify; the original was put back".to_string(),
                touched: true,
            },
            Outcome::Foreign => WriteResult::failed(CHANGED),
            Outcome::Stuck => {
                if atomic && self.not_replaced(&prepared, c.target) {
                    self.discard(&prepared);
                    WriteResult::failed("the file could not be replaced; the original was kept")
                } else {
                    WriteResult::RecoveryPending(prepared.write_id)
                }
            }
        }
    }

    /// True when an atomic replace never happened: the staged file is still in the store and the
    /// track is still its original.
    fn not_replaced(&self, record: &JournalRecord, target: &dyn TargetFile) -> bool {
        (|| -> io::Result<bool> {
            Ok(self.directory.names()?.contains(&record.staged_name())
                && length(target) == record.original_length
                && FileOps::crc(target)? == Some(record.original_crc))
        })()
        .unwrap_or(false)
    }

    /// Build the new file in the store and verify it (tags, audio, a full read-back), back the
    /// original up and verify that, then journal `REPLACE_PREPARED`. The track is only read.
    fn stage(
        &self,
        draft: &JournalRecord,
        c: &Context,
        segments: &[OutputSegment],
        new_length: i64,
    ) -> Result<JournalRecord, StageError> {
        let audio = over(c.target, |r| c.codec.audio_digest(r))?
            .ok_or_else(|| StageError::Check("the audio could not be read".to_string()))?;
        let staged_crc = {
            let staged = self.directory.create(&draft.staged_name())?;
            let mut sink = AppendingSink::new(&*staged);
            let reader = Reader::new(c.target);
            let streamed = write_plan::stream(&reader, segments, &mut sink);
            if let Some(e) = reader.take_error() {
                return Err(StageError::Io(e));
            }
            match streamed {
                Ok(()) => {}
                Err(StreamError::Refused(reason)) => return Err(StageError::Refused(reason)),
                Err(StreamError::Io(e)) => return Err(StageError::Io(e)),
            }
            staged.force()?;
            check(length(&*staged) == new_length, || {
                format!("staged {} bytes, planned {new_length}", length(&*staged))
            })?;
            let failures = over(&*staged, |r| {
                tag_verification::verify_tags(c.codec, c.baseline, r, c.edits)
            })?;
            if let Some(f) = failures.first() {
                return Err(StageError::Check(f.to_string()));
            }
            let staged_audio = over(&*staged, |r| c.codec.audio_digest(r))?;
            check(
                tag_verification::audio_matches(Some(audio), staged_audio),
                || "the staged audio differs".to_string(),
            )?;
            check(FileOps::crc(&*staged)? == Some(sink.crc_value()), || {
                "the staged file does not read back".to_string()
            })?;
            sink.crc_value()
        };
        // The length recorded is the one checksummed, and it must be the length the plan was made
        // from: a file that grew or shrank since is not the original.
        let (original_length, original_crc) = if draft.atomic {
            let crc = FileOps::crc(c.target)?
                .ok_or_else(|| StageError::Check("the original could not be read".to_string()))?;
            (length(c.target), crc)
        } else {
            let backup = self.directory.create(&draft.backup_name())?;
            let crc = FileOps::copy_over(c.target, &*backup)?;
            backup.force()?;
            check(FileOps::crc(&*backup)? == Some(crc), || {
                "the backup does not read back".to_string()
            })?;
            (length(&*backup), crc)
        };
        check(original_length == draft.original_length, || {
            CHANGED.to_string()
        })?;
        // Load-bearing if a record is ever journaled before this one: only a first record syncs
        // the directory.
        self.directory.sync()?;
        let prepared = JournalRecord {
            original_length,
            staged_crc,
            original_crc,
            ..draft.clone()
        };
        self.journal.append(&prepared)?;
        Ok(prepared)
    }

    /// Keeps what the target holds at the patch's writes now, durably, before the roll-back of a
    /// patch that did not verify: a crash in that roll-back can then tell a write storage did not
    /// keep as written from someone else's edit ([`PatchBackup::judge`]). Best effort: without
    /// it such a byte is left for the user to decide on. Not a Kotlin port.
    fn hold(&self, record: &JournalRecord, target: &dyn TargetFile, plan: &InPlacePatch) {
        let _ = (|| -> io::Result<()> {
            let Some(held) = HeldBytes::capture(target, plan.writes())? else {
                return Ok(());
            };
            let file = self.directory.create(&record.held_name())?;
            file.write_at(0, &held.encode())?;
            file.force()?;
            drop(file);
            self.directory.sync()
        })();
    }

    /// Removes a save that never touched its track. The journal goes first, durably.
    fn discard(&self, record: &JournalRecord) {
        let _ = (|| -> io::Result<()> {
            let names = self.directory.names()?;
            if names.contains(&record.journal_name()) {
                self.directory.delete(&record.journal_name())?;
                self.directory.sync()?;
            }
            for name in [
                record.patch_name(),
                record.staged_name(),
                record.backup_name(),
            ] {
                if names.contains(&name) {
                    self.directory.delete(&name)?;
                }
            }
            self.directory.sync()
        })();
    }

    /// A new write id, or `None` when the store already holds a file of that id (or cannot be
    /// listed). Kotlin's `require` on an empty id or one holding '.' throws; here it is `None` too.
    fn fresh_id(&self) -> Option<String> {
        let id = (self.new_write_id.borrow_mut())();
        if id.is_empty() || id.contains('.') {
            return None;
        }
        let names = self.directory.names().ok()?;
        (!names.iter().any(|n| kt::substring_before(n, '.') == id)).then_some(id)
    }
}

struct Context<'c> {
    key: &'c str,
    target: &'c dyn TargetFile,
    codec: Codec,
    baseline: &'c Baseline,
    edits: &'c TagEdits,
    seen_length: i64,
    target_free_bytes: Option<i64>,
    path: Option<&'c str>,
}

/// `None` when the file has exactly the planned length and every write reads back.
fn written_problem(target: &dyn TargetFile, plan: &InPlacePatch) -> io::Result<Option<String>> {
    if length(target) != plan.new_length() {
        return Ok(Some(format!(
            "length {}, planned {}",
            length(target),
            plan.new_length()
        )));
    }
    for write in plan.writes() {
        if read(target, write.offset, write.bytes.len() as i64)?.as_deref()
            != Some(&write.bytes[..])
        {
            return Ok(Some(format!(
                "the bytes at {} do not read back",
                write.offset
            )));
        }
    }
    Ok(None)
}

fn lacks_room(new_length: i64, original_length: i64, target_free_bytes: Option<i64>) -> bool {
    new_length > original_length
        && target_free_bytes.is_some_and(|free| free < new_length - original_length + TARGET_MARGIN)
}

/// Kotlin's `e.message ?: fallback`.
fn message(e: &io::Error, fallback: &str) -> String {
    let text = e.to_string();
    if text.is_empty() {
        fallback.to_string()
    } else {
        text
    }
}
