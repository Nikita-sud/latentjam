// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/LocalBackup.kt, app/LocalBackupFileExchange.kt and the Android exchange's reading
// of a picked document (LocalBackupFileExchange.android.kt, ImportedText.kt).

//! The phone's local backup on the desktop: the same `.ljbackup` document, written from and
//! restored into the desktop's data folder (the files the phone keeps under the same names:
//! `playlists.txt`, `favorites.txt`, `listening_history.log`, `recent_searches.txt`,
//! `hidden_tracks.txt`, `smart_exclusions.txt`), with the phone's rule for matching a backup's
//! tracks to this library.
//!
//! Two files are the backup's own: `duplicate_dismissals.txt` keeps the duplicate finder's
//! verdicts (`duplicate_merges.txt`, its merges, is read by a restore and never carried) and `backup_settings.txt` the phone settings the desktop has no switch for, so a
//! phone's backup restored here and exported again gives them back to the phone.
//!
//! [`export_to_path`] writes a backup; [`restore_from_path`] applies one, every section or none,
//! and returns a [`RestoreReport`], whose [`RestoreReport::settings`] the caller applies to its
//! own settings and player.

#![forbid(unsafe_code)]

pub mod codec;
pub mod device;
pub mod dismissals;
pub mod engine;
pub mod eq_presets;
pub mod kt;
pub mod merges;
pub mod resolve;
pub mod settings;

use std::collections::HashSet;
use std::fmt;
use std::io::{self, Read};
use std::path::Path;

use lj_library::{TrackDescriptor, TrackId};

pub use codec::{FormatError, Snapshot};
pub use engine::{
    DesktopSettings, RestoreMode, RestoreReport, Section, Sections, BACKUP_SETTINGS_FILE,
    DUPLICATE_DISMISSALS_FILE,
};

/// The backup file's extension (`LOCAL_BACKUP_FILE_EXTENSION`).
pub const FILE_EXTENSION: &str = "ljbackup";
/// Its media type (`LOCAL_BACKUP_MIME_TYPE`).
pub const MIME_TYPE: &str = "application/vnd.latentjam.backup";
/// The largest document a restore reads, in bytes (`MAX_LOCAL_BACKUP_DOCUMENT_CHARS`).
pub const MAX_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;
/// How many times a restore is computed again when a file changes under it.
const MAX_RESTORE_ATTEMPTS: usize = 8;

/// The library a backup is matched against.
pub trait BackupLibrary {
    /// Every discoverable track, hidden ones included (`MusicLibrary.allKnownTracks`).
    fn all_known_tracks(&mut self) -> io::Result<Vec<TrackDescriptor>>;

    /// Which of `ids` are certainly not on this device (`MusicLibrary.missingTrackIds`). Asked
    /// only by a replace on the device that made the backup.
    fn missing_track_ids(&mut self, ids: &[TrackId]) -> io::Result<HashSet<TrackId>>;
}

impl<L: lj_library::music_library::MusicLibrary + ?Sized> BackupLibrary for L {
    fn all_known_tracks(&mut self) -> io::Result<Vec<TrackDescriptor>> {
        lj_library::music_library::MusicLibrary::all_known_tracks(self)
    }

    fn missing_track_ids(&mut self, ids: &[TrackId]) -> io::Result<HashSet<TrackId>> {
        lj_library::music_library::MusicLibrary::missing_track_ids(self, ids)
    }
}

/// A library already read: its tracks, and the ids known to be gone.
#[derive(Clone, Debug, Default)]
pub struct KnownTracks {
    pub tracks: Vec<TrackDescriptor>,
    pub missing: HashSet<TrackId>,
}

impl BackupLibrary for KnownTracks {
    fn all_known_tracks(&mut self) -> io::Result<Vec<TrackDescriptor>> {
        Ok(self.tracks.clone())
    }

    fn missing_track_ids(&mut self, ids: &[TrackId]) -> io::Result<HashSet<TrackId>> {
        Ok(ids
            .iter()
            .filter(|id| self.missing.contains(*id))
            .cloned()
            .collect())
    }
}

/// Why an export or a restore did not happen. A restore that fails changed nothing.
#[derive(Debug)]
pub enum BackupError {
    /// The document is no backup this build reads (`LocalBackupFormatException`): wrong header
    /// or version, damaged, truncated, too large.
    Format(FormatError),
    /// A replace would have dropped every track reference: the library matched none of them
    /// (`LocalBackupLibraryUnavailableException`).
    LibraryUnavailable,
    /// The data kept changing while the restore was computed.
    KeptChanging,
    Io(io::Error),
}

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackupError::Format(e) => write!(f, "{e}"),
            BackupError::LibraryUnavailable => f.write_str(
                "The device library matched none of the snapshot track references, so a replace restore was refused",
            ),
            BackupError::KeptChanging => {
                f.write_str("The data kept changing while a backup was restored")
            }
            BackupError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BackupError {}

impl From<FormatError> for BackupError {
    fn from(e: FormatError) -> Self {
        BackupError::Format(e)
    }
}

impl From<io::Error> for BackupError {
    fn from(e: io::Error) -> Self {
        BackupError::Io(e)
    }
}

impl From<lj_history::Error> for BackupError {
    fn from(e: lj_history::Error) -> Self {
        match e {
            lj_history::Error::Io(e) => BackupError::Io(e),
            other => BackupError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                other.to_string(),
            )),
        }
    }
}

/// The name the save dialog suggests: the phone's `latentjam-backup-<millis>.ljbackup`.
pub fn suggested_file_name(now_ms: i64) -> String {
    format!("latentjam-backup-{now_ms}.{FILE_EXTENSION}")
}

/// What an export wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportReport {
    pub bytes: usize,
    pub tracks: usize,
    pub playlists: usize,
    pub listening_events: usize,
}

/// The backup document of the data in `data_dir` (`exportEncoded`).
pub fn export_text<L: BackupLibrary + ?Sized>(
    data_dir: &Path,
    library: &mut L,
    desktop: &DesktopSettings,
    now_ms: i64,
) -> Result<(String, Snapshot), BackupError> {
    // A restore a stop interrupted is finished first: the backup is of one state, never a mix.
    device::recover(data_dir)?;
    let files = device::read_files(data_dir)?;
    let snapshot = engine::capture(&files, library, desktop, now_ms)?;
    Ok((codec::encode(&snapshot)?, snapshot))
}

/// Writes the backup of `data_dir` to `path`, replacing it whole.
pub fn export_to_path<L: BackupLibrary + ?Sized>(
    data_dir: &Path,
    library: &mut L,
    desktop: &DesktopSettings,
    now_ms: i64,
    path: &Path,
) -> Result<ExportReport, BackupError> {
    let (text, snapshot) = export_text(data_dir, library, desktop, now_ms)?;
    lj_history::files::atomic_replace_text(path, &text)?;
    Ok(ExportReport {
        bytes: text.len(),
        tracks: snapshot.tracks.len(),
        playlists: snapshot.playlists.len(),
        listening_events: snapshot.listening_history.len(),
    })
}

/// The text of a picked document, as the phone reads one: at most [`MAX_DOCUMENT_BYTES`], a
/// UTF-16 byte order mark decides, then UTF-8, then Windows-1252.
pub fn read_document(path: &Path) -> Result<String, BackupError> {
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_DOCUMENT_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_DOCUMENT_BYTES {
        return Err(FormatError("Backup exceeds the supported size".into()).into());
    }
    Ok(kt::document_text(&bytes))
}

/// Reads and checks a backup without applying it (to show what it holds before a restore).
pub fn read_backup(path: &Path) -> Result<Snapshot, BackupError> {
    Ok(codec::decode(&read_document(path)?)?)
}

/// Applies `snapshot` to `data_dir`: every chosen section, or none.
pub fn restore_snapshot<L: BackupLibrary + ?Sized>(
    snapshot: &Snapshot,
    data_dir: &Path,
    library: &mut L,
    desktop: &DesktopSettings,
    mode: RestoreMode,
    sections: &Sections,
) -> Result<RestoreReport, BackupError> {
    device::recover(data_dir)?;
    for _ in 0..MAX_RESTORE_ATTEMPTS {
        let files = device::read_files(data_dir)?;
        let plan = engine::plan_restore(snapshot, mode, sections, &files, library, desktop)?;
        match device::commit(data_dir, &files, &plan.writes, &mut |a, b| {
            std::fs::rename(a, b)
        }) {
            Ok(()) => return Ok(plan.report),
            Err(device::CommitError::Changed) => continue,
            Err(device::CommitError::Io(e)) => return Err(e.into()),
        }
    }
    Err(BackupError::KeptChanging)
}

/// Reads the backup at `path` and applies it to `data_dir` (`importEncoded`).
pub fn restore_from_path<L: BackupLibrary + ?Sized>(
    path: &Path,
    data_dir: &Path,
    library: &mut L,
    desktop: &DesktopSettings,
    mode: RestoreMode,
    sections: &Sections,
) -> Result<RestoreReport, BackupError> {
    let snapshot = read_backup(path)?;
    restore_snapshot(&snapshot, data_dir, library, desktop, mode, sections)
}

/// What the listener is told once a restore ends (`LocalBackupRestoreMessage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RestoreMessage {
    Restored,
    /// Restored, but some of the backup's tracks are not in this library.
    RestoredUnmatched,
    /// The phone's "stopped part-way": a desktop restore never ends so, kept for the mapping.
    Partial,
    Failed,
    /// The document is no backup.
    Invalid,
}

/// `LocalBackupRestoreOutcome`: whether the app must re-read its data, and what to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RestoreOutcome {
    pub reload_app: bool,
    pub message: RestoreMessage,
    pub unmatched_track_references: usize,
    pub duplicate_decisions_not_kept: usize,
}

/// `localBackupRestoreOutcome`.
pub fn restore_outcome(result: &Result<RestoreReport, BackupError>) -> RestoreOutcome {
    match result {
        Ok(report) => RestoreOutcome {
            reload_app: true,
            message: if report.unresolved_track_references == 0 {
                RestoreMessage::Restored
            } else {
                RestoreMessage::RestoredUnmatched
            },
            unmatched_track_references: report.unresolved_track_references,
            duplicate_decisions_not_kept: report.duplicate_decisions_not_kept,
        },
        Err(BackupError::Format(_)) => RestoreOutcome {
            reload_app: false,
            message: RestoreMessage::Invalid,
            unmatched_track_references: 0,
            duplicate_decisions_not_kept: 0,
        },
        Err(_) => RestoreOutcome {
            reload_app: false,
            message: RestoreMessage::Failed,
            unmatched_track_references: 0,
            duplicate_decisions_not_kept: 0,
        },
    }
}
