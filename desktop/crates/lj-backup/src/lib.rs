// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/LocalBackup.kt, app/LocalBackupFileExchange.kt and the Android exchange's reading
// of a picked document (LocalBackupFileExchange.android.kt, ImportedText.kt).

//! The phone's local backup on the desktop: the same `.ljbackup` document, written from and
//! restored into the desktop's data folder (the files the phone keeps under the same names:
//! `playlists.txt`, `favorites.txt`, `listening_history.log`, `recent_searches.txt`,
//! `hidden_tracks.txt`, `smart_exclusions.txt`; and the desktop's `favorite_times.txt`, carried
//! where the phone's reader skips it), with the phone's rule for matching a backup's tracks to
//! this library.
//!
//! Two files are the backup's own: `duplicate_dismissals.txt` keeps the duplicate finder's
//! verdicts (`duplicate_merges.txt`, its merges, is read by a restore and never carried) and `backup_settings.txt` the phone settings the desktop has no switch for, so a
//! phone's backup restored here and exported again gives them back to the phone.
//!
//! [`export_to_path`] writes a backup; [`restore_from_path`] applies one, every section or none,
//! and returns a [`RestoreReport`], whose [`RestoreReport::settings`] the caller applies to its
//! own settings and player ([`RestoredSettings::over`]). The same settings wait on disk
//! ([`PENDING_SETTINGS_FILE`], committed with the restore's other files) until the caller has them
//! saved ([`settings_taken`]): a stop during the restore or right after it loses none of them
//! ([`pending_settings`] at the start).

#![forbid(unsafe_code)]

pub mod clearing;
pub mod codec;
pub mod device;
pub mod dismissals;
pub mod engine;
pub mod eq_presets;
pub mod kt;
mod listen_twins;
pub mod merges;
pub mod output_levels;
pub mod resolve;
pub mod settings;

use std::collections::HashSet;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use lj_library::{TrackDescriptor, TrackId};

pub use codec::{CutShort, FormatError, Snapshot};
pub use engine::{
    DesktopSettings, RestoreMode, RestoreReport, RestoredSettings, Section, Sections,
    BACKUP_SETTINGS_FILE, DUPLICATE_DISMISSALS_FILE, PENDING_SETTINGS_FILE,
};

/// The backup file's extension (`LOCAL_BACKUP_FILE_EXTENSION`).
pub const FILE_EXTENSION: &str = "ljbackup";
/// Its media type (`LOCAL_BACKUP_MIME_TYPE`).
pub const MIME_TYPE: &str = "application/vnd.latentjam.backup";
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

/// Why an export or a restore did not happen. A restore that fails changed nothing, but for
/// [`BackupError::Unfinished`].
#[derive(Debug)]
pub enum BackupError {
    /// The document is no backup this build reads (`LocalBackupFormatException`): wrong header
    /// or version, damaged, truncated, too large.
    Format(FormatError),
    /// The document is a backup in its form, but its own record counts say records are missing
    /// from it: cut short (a copy or a download that stopped) or damaged.
    CutShort(CutShort),
    /// A replace would have dropped every track reference: the library matched none of them
    /// (`LocalBackupLibraryUnavailableException`).
    LibraryUnavailable,
    /// The listening history, this device's for an export or what a merge would make of it, holds
    /// more listens than a backup may ([`codec::MAX_HISTORY_EVENTS`]). None is left out unsaid:
    /// nothing was written.
    TooManyListens {
        held: usize,
        max: usize,
    },
    /// The data kept changing while the restore was computed.
    KeptChanging,
    /// A restore stopped with some of its files written and could be brought neither back nor
    /// forward: its note stays ([`device::restore_unfinished`]) and it is finished, forward or
    /// back, before the next write of these files or at the next start.
    Unfinished(io::Error),
    Io(io::Error),
}

impl fmt::Display for BackupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackupError::Format(e) => write!(f, "{e}"),
            BackupError::CutShort(e) => write!(f, "{e}"),
            BackupError::LibraryUnavailable => f.write_str(
                "The device library matched none of the snapshot track references, so a replace restore was refused",
            ),
            BackupError::TooManyListens { held, max } => write!(
                f,
                "The listening history holds {held} listens, more than the {max} a backup may hold"
            ),
            BackupError::KeptChanging => {
                f.write_str("The data kept changing while a backup was restored")
            }
            BackupError::Unfinished(e) | BackupError::Io(e) => write!(f, "{e}"),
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
            lj_history::Error::TooManyEvents { held, max } => {
                BackupError::TooManyListens { held, max }
            }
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
    /// Kept lines and heart times too many for the backup ([`codec::fit_kept`]): left out of it,
    /// still on this device. The listener is told how many.
    pub kept_lines_left_out: usize,
    /// Where [`BACKUP_SETTINGS_FILE`] went when this build could not read it (damaged, or a
    /// later build's): kept aside, byte for byte, and the backup carries the phone's defaults for
    /// the settings the desktop has no switch for, as a desktop that never held a phone's
    /// settings does. A restore of the backup elsewhere gives those defaults: the listener is
    /// told.
    pub settings_kept_aside: Option<PathBuf>,
}

/// What [`export_text`] made.
#[derive(Clone, Debug)]
pub struct Exported {
    /// The backup document.
    pub text: String,
    /// The snapshot it holds.
    pub snapshot: Snapshot,
    /// How many kept lines and heart times did not fit in it ([`codec::fit_kept`]).
    pub kept_lines_left_out: usize,
    /// As [`ExportReport::settings_kept_aside`].
    pub settings_kept_aside: Option<PathBuf>,
}

/// The backup document of the data in `data_dir` (`exportEncoded`), the snapshot it holds, how
/// many kept lines and heart times did not fit in it ([`codec::fit_kept`]): the backup is made
/// all the same, with what fits; and where an unreadable [`BACKUP_SETTINGS_FILE`] was kept aside.
/// The whole document in memory: a file is written by [`export_to_path`].
pub fn export_text<L: BackupLibrary + ?Sized>(
    data_dir: &Path,
    library: &mut L,
    desktop: &DesktopSettings,
    now_ms: i64,
) -> Result<Exported, BackupError> {
    let captured = capture(data_dir, library, desktop, now_ms)?;
    Ok(Exported {
        text: codec::encode(&captured.snapshot)?,
        snapshot: captured.snapshot,
        kept_lines_left_out: captured.kept_lines_left_out,
        settings_kept_aside: captured.settings_kept_aside,
    })
}

/// What a backup of a data folder is to hold.
struct Captured {
    snapshot: Snapshot,
    kept_lines_left_out: usize,
    settings_kept_aside: Option<PathBuf>,
}

fn capture<L: BackupLibrary + ?Sized>(
    data_dir: &Path,
    library: &mut L,
    desktop: &DesktopSettings,
    now_ms: i64,
) -> Result<Captured, BackupError> {
    // A restore a stop interrupted is finished first: the backup is of one state, never a mix.
    device::recover(data_dir)?;
    // And a "Clear history" still to be finished: the backup carries nothing that was to go.
    drop(device::lock_data());
    let mut settings_kept_aside = None;
    for _ in 0..MAX_RESTORE_ATTEMPTS {
        let files = device::read_files(data_dir)?;
        // Read as the defaults, the file would go into the backup as them without a word, and a
        // restore of it would write them over another device's settings: it is kept aside first,
        // as a restore keeps it, and the listener is told.
        match keep_unreadable_settings_aside(data_dir, &files)? {
            Aside::Readable => {}
            Aside::Moved(path) => {
                settings_kept_aside = Some(path);
                continue;
            }
            Aside::Changed => continue,
        }
        // What could not be cleared yet is not carried either.
        let files = clearing::without_cleared(data_dir, &files)?.unwrap_or(files);
        let mut snapshot = engine::capture(files, library, desktop, now_ms)?;
        let kept_lines_left_out = codec::fit_kept(&mut snapshot);
        return Ok(Captured {
            snapshot,
            kept_lines_left_out,
            settings_kept_aside,
        });
    }
    Err(BackupError::KeptChanging)
}

/// Writes the backup of `data_dir` to `path`, record by record into a temporary file beside it
/// that replaces it whole at the end: one that fails leaves what was there.
pub fn export_to_path<L: BackupLibrary + ?Sized>(
    data_dir: &Path,
    library: &mut L,
    desktop: &DesktopSettings,
    now_ms: i64,
    path: &Path,
) -> Result<ExportReport, BackupError> {
    let exported = capture(data_dir, library, desktop, now_ms)?;
    let mut written = Ok(0);
    lj_history::files::atomic_replace(path, |out| {
        written = codec::write(&exported.snapshot, out);
        match &written {
            Ok(_) => Ok(()),
            Err(e) => Err(io::Error::other(e.to_string())),
        }
    })
    // Why the document could not be made, if that is what failed.
    .map_err(|e| match std::mem::replace(&mut written, Ok(0)) {
        Err(why) => why,
        Ok(_) => e.into(),
    })?;
    Ok(ExportReport {
        bytes: written?,
        tracks: exported.snapshot.tracks.len(),
        playlists: exported.snapshot.playlists.len(),
        listening_events: exported.snapshot.listening_history.len(),
        kept_lines_left_out: exported.kept_lines_left_out,
        settings_kept_aside: exported.settings_kept_aside,
    })
}

/// Reads and checks a backup without applying it (to show what it holds before a restore), piece
/// by piece ([`codec::read`]).
pub fn read_backup(path: &Path) -> Result<Snapshot, BackupError> {
    codec::read(std::fs::File::open(path)?)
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
    // Until its last commit: an import of listens writes nothing meanwhile.
    let _under_way = device::RestoreUnderWay::begin(data_dir);
    device::recover(data_dir)?;
    // And a "Clear history" still to be finished: what was to be cleared is not merged in.
    drop(device::lock_data());
    for _ in 0..MAX_RESTORE_ATTEMPTS {
        let files = device::read_files(data_dir)?;
        // What could not be cleared yet is not merged in either.
        let cleared = clearing::without_cleared(data_dir, &files)?;
        let from = cleared.as_ref().unwrap_or(&files);
        let plan = engine::plan_restore(snapshot, mode, sections, from, library, desktop)?;
        let writes_settings = plan
            .writes
            .iter()
            .any(|(name, _)| *name == BACKUP_SETTINGS_FILE);
        if writes_settings && keep_unreadable_settings_aside(data_dir, &files)? != Aside::Readable {
            // Planned from the defaults that file was read as; planned again without it.
            continue;
        }
        match device::commit(data_dir, &files, &plan.writes, &mut |a, b| {
            std::fs::rename(a, b)
        }) {
            Ok(()) => return Ok(plan.report),
            Err(device::CommitError::Changed) => continue,
            Err(device::CommitError::Io(e)) if device::restore_unfinished(data_dir) => {
                return Err(BackupError::Unfinished(e))
            }
            Err(device::CommitError::Io(e)) => return Err(e.into()),
        }
    }
    Err(BackupError::KeptChanging)
}

/// What [`keep_unreadable_settings_aside`] did.
#[derive(Debug, PartialEq, Eq)]
enum Aside {
    /// The file reads as settings here, or there is none: nothing was done.
    Readable,
    /// It did not, and went to this path.
    Moved(PathBuf),
    /// It is no longer what was read: nothing was done, the files are read again.
    Changed,
}

/// When [`BACKUP_SETTINGS_FILE`] as read in `files` holds bytes this build cannot read (damaged,
/// or a later build's), which it reads as the defaults: the file is moved aside (`<name>.bad`,
/// then `.bad.2`, ...), so what it held stays on disk; the caller reads the files again. A
/// restore asks only once it has been planned and writes the file, so a refused one leaves the
/// folder as it was; an export asks before it captures. Not moved, neither goes ahead.
fn keep_unreadable_settings_aside(data_dir: &Path, files: &engine::Files) -> io::Result<Aside> {
    let read = files.get(BACKUP_SETTINGS_FILE).and_then(Option::as_ref);
    if !read.is_some_and(|bytes| !engine::settings_file_readable(bytes)) {
        return Ok(Aside::Readable);
    }
    // Under the data folder's lock, as every writer of the backup's files.
    let _data = device::lock_data();
    let path = data_dir.join(BACKUP_SETTINGS_FILE);
    match std::fs::read(&path) {
        // Changed since it was read: read again from what is there now.
        Ok(now) if Some(&now) != read => return Ok(Aside::Changed),
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Aside::Changed),
        Err(e) => return Err(e),
    }
    Ok(Aside::Moved(lj_core::atomic_file::keep_aside(
        &path, "backup",
    )?))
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

/// The settings a restore left for the window and the player to take ([`PENDING_SETTINGS_FILE`]),
/// until they took them: after a restore, and at the start after a stop (a restore finished by
/// [`device::recover`], or one that ended before the window took its settings). An error for a
/// file this build cannot read, which then stays as it is.
pub fn pending_settings(data_dir: &Path) -> io::Result<Option<RestoredSettings>> {
    match std::fs::read(data_dir.join(PENDING_SETTINGS_FILE)) {
        Ok(bytes) => engine::pending_settings_of(&bytes)
            .map(Some)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "{} cannot be read: the restored settings are not taken",
                        data_dir.join(PENDING_SETTINGS_FILE).display()
                    ),
                )
            }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The window and the player hold what `taken` brought on disk: the note of it goes, unless
/// a later restore left other settings in it meanwhile (then it stays, for them). Whether it went.
pub fn settings_taken(data_dir: &Path, taken: &RestoredSettings) -> io::Result<bool> {
    let _data = device::lock_data();
    let file = data_dir.join(PENDING_SETTINGS_FILE);
    match pending_settings(data_dir) {
        Ok(Some(pending)) if pending == *taken => {}
        Ok(_) => return Ok(false),
        Err(e) => return Err(e),
    }
    std::fs::remove_file(&file)?;
    lj_history::files::sync_directory_of(&file);
    Ok(true)
}

/// What the listener is told once a restore ends (`LocalBackupRestoreMessage`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RestoreMessage {
    Restored,
    /// Restored, but some of the backup's tracks are not in this library.
    RestoredUnmatched,
    /// The phone's "stopped part-way": a desktop restore ends so only when it stopped with some
    /// files written and could put them neither back nor forward ([`BackupError::Unfinished`]).
    Partial,
    Failed,
    /// Failed for a history too long for a backup ([`BackupError::TooManyListens`]).
    TooManyListens {
        held: usize,
        max: usize,
    },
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
        // Some files may be the restored ones until the note is finished: the app reads them
        // again, and is not told that nothing changed.
        Err(BackupError::Unfinished(_)) => RestoreOutcome {
            reload_app: true,
            message: RestoreMessage::Partial,
            unmatched_track_references: 0,
            duplicate_decisions_not_kept: 0,
        },
        // A file cut short is no backup to restore either: what it would restore is not all of it.
        Err(BackupError::Format(_) | BackupError::CutShort(_)) => RestoreOutcome {
            reload_app: false,
            message: RestoreMessage::Invalid,
            unmatched_track_references: 0,
            duplicate_decisions_not_kept: 0,
        },
        Err(e) => RestoreOutcome {
            reload_app: false,
            message: match *e {
                BackupError::TooManyListens { held, max } => {
                    RestoreMessage::TooManyListens { held, max }
                }
                _ => RestoreMessage::Failed,
            },
            unmatched_track_references: 0,
            duplicate_decisions_not_kept: 0,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use lj_library::{SongSort, SongSortDirection};

    use super::*;
    use crate::settings::*;

    /// A restore left half-way is not told as one that changed nothing: the app reads its files
    /// again and says some data was restored.
    #[test]
    fn a_restore_left_half_way_is_told_as_partial() {
        let o = restore_outcome(&Err(BackupError::Unfinished(io::Error::other("held"))));
        assert!(o.reload_app);
        assert_eq!(o.message, RestoreMessage::Partial);
    }

    /// A merge that would make a history too long for any backup says so, with both numbers.
    #[test]
    fn a_merge_past_the_most_listens_a_backup_holds_is_told_as_that() {
        let e = lj_history::Error::TooManyEvents { held: 3, max: 2 };
        let o = restore_outcome(&Err(e.into()));
        assert!(!o.reload_app);
        assert_eq!(
            o.message,
            RestoreMessage::TooManyListens { held: 3, max: 2 }
        );
    }

    /// A library that notes, when the restore asks it for its tracks, whether the restore says it
    /// is under way in its folder.
    struct Watching {
        dir: PathBuf,
        seen: Vec<bool>,
    }

    impl BackupLibrary for Watching {
        fn all_known_tracks(&mut self) -> io::Result<Vec<TrackDescriptor>> {
            self.seen.push(device::restore_under_way(&self.dir));
            Ok(Vec::new())
        }

        fn missing_track_ids(&mut self, _: &[TrackId]) -> io::Result<HashSet<TrackId>> {
            Ok(HashSet::new())
        }
    }

    #[test]
    fn a_restore_says_it_is_under_way_until_it_ends() {
        let d = dir("under-way");
        let mut library = Watching {
            dir: d.clone(),
            seen: Vec::new(),
        };
        restore_snapshot(
            &backup(),
            &d,
            &mut library,
            &desktop(),
            RestoreMode::Merge,
            &Sections::default(),
        )
        .unwrap();
        assert!(!library.seen.is_empty() && library.seen.iter().all(|&s| s));
        assert!(!device::restore_under_way(&d));
    }

    /// A "Clear history" that cannot be finished: the backup made meanwhile does not carry what is
    /// still to be cleared, only what was recorded since; nor does a restore merge it in.
    #[test]
    fn a_backup_does_not_carry_what_is_still_to_be_cleared() {
        let d = dir("still-to-clear");
        let log = d.join(lj_history::files::names::LISTENING_HISTORY);
        let line = |id: &str, at: i64| {
            let id = lj_history::types::TrackId::new(id);
            lj_history::types::ListenEvent::new(id, at, 60_000, Some(120_000), false, false)
                .serialize()
                + "\n"
        };
        std::fs::write(&log, line("before", 1_000)).unwrap();
        clearing::begin(&d).unwrap();
        lj_history::files::durable_append(&log, &line("since", 2_000)).unwrap();
        let mut library = Watching {
            dir: d.clone(),
            seen: Vec::new(),
        };
        let made = export_text(&d, &mut library, &desktop(), 5_000).unwrap();
        let listens = &made.snapshot.listening_history;
        assert_eq!(listens.len(), 1);
        assert_eq!(listens[0].started_at_ms, 2_000);
        restore_snapshot(
            &made.snapshot,
            &d,
            &mut library,
            &desktop(),
            RestoreMode::Merge,
            &Sections::default(),
        )
        .unwrap();
        clearing::finish_at_start(&d);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), line("since", 2_000));
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("lj-backup-lib-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn desktop() -> DesktopSettings {
        DesktopSettings {
            theme: ThemeMode::Light,
            shape: ShapeStyle::Round,
            song_sort: DEFAULT_SONG_SORT,
            album_sort: DEFAULT_ALBUM_SORT,
            artist_album_sort: None,
            group_sort_orders: None,
            save_listening_history: true,
            remember_searches: true,
            album_folders: BTreeSet::from(["0:/old".to_owned()]),
            smart_enabled: true,
            smart_queue_length: DEFAULT_SMART_QUEUE_LENGTH,
            artist_variety: 2,
            learn_from_habits: true,
            crossfade_seconds: 0,
            normalize_volume: false,
            adaptive_crossfade: false,
            include_novelty_mixes: false,
            custom_equalizer_presets: Vec::new(),
            playlist_orders: Default::default(),
            output_levels: None,
            track_color_mode: TrackColorMode::Dynamic,
            custom_accent: CUSTOM_ACCENT_PALETTE[0],
            pure_black: false,
            cloud: CloudStrength::Normal,
            player_background: PlayerBackground::Cloud,
            page_layout: PageLayout::default(),
            start_page: StartPage::Tracks,
        }
    }

    /// A backup whose settings differ from [`desktop`] in every switch the window and the player
    /// take, with searches and an artist kept out of SMART (more files to commit).
    fn backup() -> Snapshot {
        let mut s = BackupSettings::phone_defaults();
        s.theme_mode = ThemeMode::Dark;
        s.song_sort = SortChoice::new(SongSort::Modified, SongSortDirection::Descending);
        s.save_listening_history = false;
        s.remember_searches = false;
        s.album_folders = Some(BTreeSet::from(["0:/new".to_owned()]));
        s.smart_enabled = Some(false);
        s.smart_queue_length = 40;
        s.artist_variety = 4;
        s.learn_from_habits = Some(false);
        s.crossfade_seconds = 6;
        s.normalize_volume = true;
        s.adaptive_crossfade = Some(true);
        s.include_novelty_mixes = true;
        s.track_color_mode = TrackColorMode::Custom;
        s.appearance.custom_accent = CUSTOM_ACCENT_PALETTE[2];
        s.appearance.pure_black = true;
        let mut snapshot = Snapshot::empty(5_000, s);
        snapshot.recent_searches = vec!["weeknd".to_owned(), "daft punk".to_owned()];
        snapshot.smart_excluded_artists = ["Someone".to_owned()].into_iter().collect();
        snapshot
    }

    /// A data folder with its own lists and settings, as before the restore.
    fn before(d: &Path) {
        std::fs::write(d.join(lj_history::files::names::RECENT_SEARCHES), "old\n").unwrap();
        std::fs::write(d.join(lj_history::files::names::FAVORITES), "/m/a.flac\n").unwrap();
    }

    #[test]
    fn a_restore_a_stop_cut_off_gives_the_settings_an_uninterrupted_one_gives() {
        let backup = backup();
        let sections = Sections::default();
        // Not cut off: the files, and the settings the window takes.
        let whole = dir("whole");
        before(&whole);
        let report = restore_snapshot(
            &backup,
            &whole,
            &mut KnownTracks::default(),
            &desktop(),
            RestoreMode::Merge,
            &sections,
        )
        .unwrap();
        let applied = report.settings.clone().expect("the settings section");
        let taken = applied.over(&desktop());
        assert_eq!(taken.theme, ThemeMode::Dark);
        assert_eq!(taken.crossfade_seconds, 6);
        assert!(taken.normalize_volume && taken.adaptive_crossfade);
        assert_eq!(taken.song_sort.sort, SongSort::Modified);
        assert_eq!(
            taken.album_folders,
            BTreeSet::from(["0:/new".to_owned(), "0:/old".to_owned()])
        );
        // Until the window took them they are on disk, as the window was given them.
        assert_eq!(pending_settings(&whole).unwrap().as_ref(), Some(&applied));
        let files = device::read_files(&whole).unwrap();

        // Stopped after each rename of the commit: the next start's `recover` finishes it, and
        // the window then finds the same settings to take, beside the same files.
        let plan_of = |d: &Path| {
            let read = device::read_files(d).unwrap();
            let plan = engine::plan_restore(
                &backup,
                RestoreMode::Merge,
                &sections,
                &read,
                &mut KnownTracks::default(),
                &desktop(),
            )
            .unwrap();
            (read, plan)
        };
        let probe = dir("probe");
        before(&probe);
        let (read, plan) = plan_of(&probe);
        let renames = plan
            .writes
            .iter()
            .filter(|(name, bytes)| read.get(name).and_then(Option::as_ref) != Some(bytes))
            .count();
        assert!(renames >= 4, "{renames} files change");
        std::fs::remove_dir_all(&probe).unwrap();
        for stopped in 0..renames {
            let d = dir(&format!("stopped{stopped}"));
            before(&d);
            let (read, plan) = plan_of(&d);
            device::commit_until(
                &d,
                &read,
                &plan.writes,
                &mut |a, b| std::fs::rename(a, b),
                Some(stopped),
            )
            .unwrap();
            assert_eq!(
                device::recover(&d).unwrap(),
                device::Recovered::RolledForward
            );
            assert_eq!(
                device::read_files(&d).unwrap(),
                files,
                "stopped after {stopped}"
            );
            assert_eq!(pending_settings(&d).unwrap().as_ref(), Some(&applied));
            std::fs::remove_dir_all(&d).unwrap();
        }

        // Stopped before the commit note: no restore happened, so none is taken.
        let d = dir("unstarted");
        before(&d);
        let (_, plan) = plan_of(&d);
        for (name, bytes) in &plan.writes {
            std::fs::write(d.join(format!("{name}.ljbackup-new")), bytes).unwrap();
        }
        let untouched = device::read_files(&d).unwrap();
        assert_eq!(device::recover(&d).unwrap(), device::Recovered::Nothing);
        assert_eq!(device::read_files(&d).unwrap(), untouched);
        assert_eq!(pending_settings(&d).unwrap(), None);
        std::fs::remove_dir_all(&d).unwrap();

        // Taken: the note goes, and only the note of what was taken.
        let mut other = applied.clone();
        other.file.crossfade_seconds = 2;
        assert!(!settings_taken(&whole, &other).unwrap());
        assert!(settings_taken(&whole, &applied).unwrap());
        assert_eq!(pending_settings(&whole).unwrap(), None);
        assert!(!settings_taken(&whole, &applied).unwrap());
        std::fs::remove_dir_all(&whole).unwrap();
    }

    /// The settings are changed after the restore read them and before its result is taken, at once
    /// or at the next start.
    #[test]
    fn restored_settings_join_the_ones_held_when_they_are_taken() {
        use crate::eq_presets::CustomEqualizerPreset;
        use lj_library::{PlaylistSort, PlaylistSortOrders};
        let preset = |name: &str| CustomEqualizerPreset::new(name, vec![100; 10], 0);
        let order = (PlaylistSort::Title, SongSortDirection::Ascending);
        let orders = |ids: &[&str]| {
            let mut orders = PlaylistSortOrders::default();
            for id in ids {
                orders.set_playlist(id, order);
            }
            orders
        };
        let folders =
            |keys: &[&str]| -> BTreeSet<String> { keys.iter().map(|k| (*k).to_owned()).collect() };
        // It says nothing of SMART, of the habits and of Smart crossfade.
        let mut says = backup();
        says.settings.smart_enabled = None;
        says.settings.learn_from_habits = None;
        says.settings.adaptive_crossfade = None;
        says.settings.custom_equalizer_presets = Some(vec![preset("File")]);
        says.settings.playlist_orders = Some(orders(&["file"]));
        // And one of a phone before v11, with neither a look nor any of the lists.
        let mut old = Snapshot::empty(5_000, BackupSettings::phone_defaults());
        old.format_version = codec::FIRST_VERSION_WITH_APPEARANCE - 1;

        let mut now = desktop();
        now.theme = ThemeMode::System;
        now.shape = ShapeStyle::Sharp;
        now.pure_black = true;
        now.album_folders = folders(&["0:/since"]);
        now.smart_enabled = false;
        now.learn_from_habits = false;
        now.adaptive_crossfade = true;
        now.custom_equalizer_presets = vec![preset("Since")];
        now.playlist_orders = orders(&["since"]);

        for mode in [RestoreMode::Merge, RestoreMode::Replace] {
            let restore = |name: &str, backup: &Snapshot| {
                let d = dir(name);
                let report = restore_snapshot(
                    backup,
                    &d,
                    &mut KnownTracks::default(),
                    &desktop(),
                    mode,
                    &Sections::default(),
                )
                .unwrap();
                let restored = report.settings.expect("the settings section");
                // The next start finds the same.
                assert_eq!(pending_settings(&d).unwrap().as_ref(), Some(&restored));
                assert!(settings_taken(&d, &restored).unwrap());
                std::fs::remove_dir_all(&d).unwrap();
                restored.over(&now)
            };
            let taken = restore("joined", &says);
            assert_eq!(taken.theme, ThemeMode::Dark, "{mode:?}");
            assert_eq!(taken.shape, ShapeStyle::Round, "{mode:?}");
            assert_eq!(taken.crossfade_seconds, 6, "{mode:?}");
            assert!(!taken.smart_enabled && !taken.learn_from_habits, "{mode:?}");
            assert!(taken.adaptive_crossfade, "{mode:?}");
            if mode == RestoreMode::Merge {
                assert_eq!(taken.album_folders, folders(&["0:/new", "0:/since"]));
                let presets = [preset("Since"), preset("File")];
                assert_eq!(taken.custom_equalizer_presets, presets);
                assert_eq!(taken.playlist_orders, orders(&["file", "since"]));
            } else {
                assert_eq!(taken.album_folders, folders(&["0:/new"]));
                assert_eq!(taken.custom_equalizer_presets, [preset("File")]);
                assert_eq!(taken.playlist_orders, orders(&["file"]));
            }

            let taken = restore("joined-old", &old);
            assert_eq!(taken.theme, ThemeMode::System, "{mode:?}");
            assert_eq!(taken.shape, ShapeStyle::Sharp, "{mode:?}");
            assert!(taken.pure_black && taken.adaptive_crossfade, "{mode:?}");
            assert!(!taken.smart_enabled && !taken.learn_from_habits, "{mode:?}");
            assert_eq!(taken.album_folders, now.album_folders);
            assert_eq!(taken.custom_equalizer_presets, now.custom_equalizer_presets);
            assert_eq!(taken.playlist_orders, now.playlist_orders);
        }
    }

    /// The note of an earlier version holds every value as its restore left it, the merged lists
    /// too, and no word of how to join them: all of it is taken.
    #[test]
    fn a_note_of_an_earlier_version_is_taken_whole() {
        let d = dir("earliernote");
        let mut left = desktop();
        left.theme = ThemeMode::Dark;
        left.shape = ShapeStyle::Sharp;
        let settings = engine::with_desktop(BackupSettings::phone_defaults(), &left);
        let note = codec::encode(&Snapshot::empty(0, settings)).unwrap();
        std::fs::write(d.join(PENDING_SETTINGS_FILE), note).unwrap();
        let restored = pending_settings(&d).unwrap().expect("a note");
        let mut now = desktop();
        now.album_folders = BTreeSet::from(["0:/other".to_owned()]);
        let taken = restored.over(&now);
        assert_eq!(taken.theme, ThemeMode::Dark);
        assert_eq!(taken.shape, ShapeStyle::Sharp);
        assert_eq!(taken.album_folders, left.album_folders);
        assert!(settings_taken(&d, &restored).unwrap());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_restore_without_the_settings_leaves_no_settings_to_take() {
        let d = dir("nosettings");
        before(&d);
        let sections = Sections {
            settings: false,
            ..Sections::default()
        };
        let report = restore_snapshot(
            &backup(),
            &d,
            &mut KnownTracks::default(),
            &desktop(),
            RestoreMode::Merge,
            &sections,
        )
        .unwrap();
        assert_eq!(report.settings, None);
        assert_eq!(pending_settings(&d).unwrap(), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
