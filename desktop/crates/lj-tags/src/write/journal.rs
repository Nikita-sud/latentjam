// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: write/Journal.kt (JournalState, JournalRecord, Journal)

use std::io;

use super::write_files::{read, FileOps, RecoveryDirectory};
use crate::checksums::Crc32;
use crate::kt;

/// Where one file's save stands. Each state is on storage before the step it announces begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JournalState {
    /// Saved ranges are durable; the track may now be patched.
    PatchPrepared,
    /// The writer found its own patch wrong and is putting the saved ranges back.
    RollingBack,
    /// A verified staged file (and, without an atomic replace, a verified backup) is durable.
    ReplacePrepared,
    /// The copy over the track has begun.
    Replacing,
    Done,
    RolledBack,
    /// The track was put back from its backup.
    Restored,
    /// The track changed under an open record; the record is closed so the file can be edited again.
    Abandoned,
}

impl JournalState {
    pub const ALL: [JournalState; 8] = [
        JournalState::PatchPrepared,
        JournalState::RollingBack,
        JournalState::ReplacePrepared,
        JournalState::Replacing,
        JournalState::Done,
        JournalState::RolledBack,
        JournalState::Restored,
        JournalState::Abandoned,
    ];

    pub fn finished(self) -> bool {
        !matches!(
            self,
            JournalState::PatchPrepared
                | JournalState::RollingBack
                | JournalState::ReplacePrepared
                | JournalState::Replacing
        )
    }

    /// Kotlin's enum constant name, as the journal line spells it.
    pub fn name(self) -> &'static str {
        match self {
            JournalState::PatchPrepared => "PATCH_PREPARED",
            JournalState::RollingBack => "ROLLING_BACK",
            JournalState::ReplacePrepared => "REPLACE_PREPARED",
            JournalState::Replacing => "REPLACING",
            JournalState::Done => "DONE",
            JournalState::RolledBack => "ROLLED_BACK",
            JournalState::Restored => "RESTORED",
            JournalState::Abandoned => "ABANDONED",
        }
    }

    pub fn value_of(name: &str) -> Option<JournalState> {
        JournalState::ALL.into_iter().find(|s| s.name() == name)
    }
}

/// One save of one file. `target` is the platform's key; `original_crc` the CRC of the whole
/// original (rewrites only); `path` where the file was when the save began, where known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JournalRecord {
    pub write_id: String,
    pub target: String,
    pub state: JournalState,
    pub original_length: i64,
    pub final_length: i64,
    pub staged_crc: i64,
    pub original_crc: i64,
    pub atomic: bool,
    pub path: Option<String>,
}

impl JournalRecord {
    /// Kotlin's constructor with its defaults: no CRCs, not atomic, no path.
    pub fn new(
        write_id: &str,
        target: &str,
        state: JournalState,
        original_length: i64,
        final_length: i64,
    ) -> JournalRecord {
        JournalRecord {
            write_id: write_id.to_string(),
            target: target.to_string(),
            state,
            original_length,
            final_length,
            staged_crc: -1,
            original_crc: -1,
            atomic: false,
            path: None,
        }
    }

    /// Kotlin's `copy(state = …)`.
    pub fn with_state(&self, state: JournalState) -> JournalRecord {
        JournalRecord {
            state,
            ..self.clone()
        }
    }

    pub fn journal_name(&self) -> String {
        format!("{}.journal", self.write_id)
    }

    pub fn patch_name(&self) -> String {
        format!("{}.patch", self.write_id)
    }

    pub fn staged_name(&self) -> String {
        format!("{}.staged", self.write_id)
    }

    pub fn backup_name(&self) -> String {
        format!("{}.backup", self.write_id)
    }

    /// What the writer read back of a patch that did not verify ([`super::HeldBytes`]). Not a
    /// Kotlin port.
    pub fn held_name(&self) -> String {
        format!("{}.held", self.write_id)
    }
}

pub const SUFFIX: &str = ".journal";
const NEWLINE: u8 = b'\n';

/// The write-ahead log, one append-only file per save so concurrent saves need no lock. Every
/// record carries its own CRC; a torn one is ignored and the state falls back to the last whole one.
pub struct Journal<'a> {
    directory: &'a dyn RecoveryDirectory,
}

impl<'a> Journal<'a> {
    pub fn new(directory: &'a dyn RecoveryDirectory) -> Journal<'a> {
        Journal { directory }
    }

    pub fn append(&self, record: &JournalRecord) -> io::Result<()> {
        let existing = self.directory.open(&record.journal_name())?;
        // An empty file may be the leftover of a first append that failed before its entry was synced.
        let first_record = existing.as_ref().is_none_or(|f| f.len() == 0);
        let file = match existing {
            Some(f) => f,
            None => self.directory.create(&record.journal_name())?,
        };
        let mut at = file.len() as i64;
        // A fragment torn mid-record must end its own line, or it would swallow this record.
        if at > 0 && read(&*file, at - 1, 1)?.and_then(|b| b.first().copied()) != Some(NEWLINE) {
            file.write_at(at as u64, &[NEWLINE])?;
            at += 1;
        }
        file.write_at(at as u64, &encode(record))?;
        file.force()?;
        drop(file);
        if first_record {
            self.directory.sync()?;
        }
        Ok(())
    }

    pub fn latest(&self, write_id: &str) -> io::Result<Option<JournalRecord>> {
        let Some(file) = self.directory.open(&format!("{write_id}.journal"))? else {
            return Ok(None);
        };
        let Some(bytes) = FileOps::read_all(&*file)? else {
            return Ok(None);
        };
        let mut latest = None;
        let mut start = 0usize;
        for i in 0..bytes.len() {
            if bytes[i] != NEWLINE {
                continue;
            }
            if let Some(r) = decode(&bytes[start..i]).filter(|r| r.write_id == write_id) {
                latest = Some(r);
            }
            start = i + 1;
        }
        // A last line that lost only its line end still checks, and counts.
        if start < bytes.len() {
            if let Some(r) = decode(&bytes[start..]).filter(|r| r.write_id == write_id) {
                latest = Some(r);
            }
        }
        Ok(latest)
    }

    /// Every save that has not reached a finished state, in name order. An error when the store
    /// cannot be listed.
    pub fn open(&self) -> io::Result<Vec<JournalRecord>> {
        let names = self.directory.names()?;
        self.open_among(&names)
    }

    /// Like [`Journal::open`], over a listing the caller already holds.
    pub fn open_among(&self, names: &[String]) -> io::Result<Vec<JournalRecord>> {
        let mut journals: Vec<&String> = names.iter().filter(|n| n.ends_with(SUFFIX)).collect();
        journals.sort();
        let mut out = Vec::new();
        for name in journals {
            if let Some(r) = self.latest(&name[..name.len() - SUFFIX.len()])? {
                if !r.state.finished() {
                    out.push(r);
                }
            }
        }
        Ok(out)
    }

    /// Deletes a finished save's journal. Its data files must already be gone.
    pub fn forget(&self, write_id: &str) -> io::Result<()> {
        self.directory.delete(&format!("{write_id}{SUFFIX}"))?;
        self.directory.sync()
    }
}

/// Version 2 adds `path`; a record without one is written as version 1.
pub fn encode(record: &JournalRecord) -> Vec<u8> {
    let mut fields = vec![
        if record.path.is_none() { "v1" } else { "v2" }.to_string(),
        record.write_id.clone(),
        escape(&record.target),
        record.state.name().to_string(),
        record.original_length.to_string(),
        record.final_length.to_string(),
        record.staged_crc.to_string(),
        record.original_crc.to_string(),
        record.atomic.to_string(),
    ];
    if let Some(path) = &record.path {
        fields.push(escape(path));
    }
    let body = fields.join("\t");
    let crc = Crc32::of(body.as_bytes());
    format!("{body}\t{}\n", kt_hex(crc)).into_bytes()
}

/// Kotlin's `Long.toString(16)`: lowercase, a minus sign for a negative value.
fn kt_hex(value: i64) -> String {
    if value < 0 {
        format!("-{:x}", value.unsigned_abs())
    } else {
        format!("{value:x}")
    }
}

/// One journal line, `None` when it does not check.
pub fn decode(line: &[u8]) -> Option<JournalRecord> {
    let line = kt::decode_utf8(line);
    let cut = line.rfind('\t')?;
    let body = &line[..cut];
    if kt_hex(Crc32::of(body.as_bytes())) != line[cut + 1..] {
        return None;
    }
    let f: Vec<&str> = body.split('\t').collect();
    // A later version keeps version 2's fields first; what it adds after them is not read.
    let version = f[0].strip_prefix('v')?.parse::<i32>().ok()?;
    if !((version == 1 && f.len() == 9) || (version >= 2 && f.len() >= 10)) {
        return None;
    }
    let atomic = match f[8] {
        "true" => true,
        "false" => false,
        _ => return None,
    };
    Some(JournalRecord {
        write_id: f[1].to_string(),
        target: unescape(f[2]),
        state: JournalState::value_of(f[3])?,
        original_length: f[4].parse().ok()?,
        final_length: f[5].parse().ok()?,
        staged_crc: f[6].parse().ok()?,
        original_crc: f[7].parse().ok()?,
        atomic,
        path: f.get(9).map(|p| unescape(p)),
    })
}

fn escape(text: &str) -> String {
    text.replace('%', "%25")
        .replace('\t', "%09")
        .replace('\n', "%0A")
        .replace('\r', "%0D")
}

fn unescape(text: &str) -> String {
    text.replace("%0D", "\r")
        .replace("%0A", "\n")
        .replace("%09", "\t")
        .replace("%25", "%")
}
