// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Local backup → Import listening history, as the phone's section
//! (ListenBrainzImportSettings.kt) over `lj_listens`: a ListenBrainz export or a Last.fm CSV
//! picked in the system's chooser is read on a thread of its own, its rows counted as they come
//! ("Listens read: 5000"), matched to the library and folded into the player's own copy of the
//! history; the summary then says what came of it, with the phone's offer to turn on "Learn from
//! my habits". Unlike the phone, an import can be stopped while it reads; nothing is written then.
//! Files only: nothing here reaches the network.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use iced::Task;
use lj_history::files::FileHistoryStore;
use lj_history::ListeningHistory;
use lj_listens::{ImportError, ImportReport, Importer, Stop};

use super::extra::Dialog;
use super::{App, Message};
use crate::strings as s;

/// The kinds the chooser offers: the site's ZIP, its JSON (Lines) and a Last.fm CSV.
const EXTENSIONS: [&str; 4] = ["zip", "json", "jsonl", "csv"];

#[derive(Debug, Clone)]
pub enum Ls {
    /// "Choose a file…": the system's chooser.
    Pick,
    Picked(Option<Vec<PathBuf>>),
    /// Rows read so far by the import of that number.
    Progress(u64, u64),
    /// The import of that number ended.
    Done(u64, Result<ImportReport, Failure>),
    /// Stop the import that runs; nothing is written.
    Cancel,
    /// The summary's "Turn on": "Learn from my habits".
    HabitsOn,
}

/// Why an import did not happen, as the phone tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Not a ListenBrainz export or a Last.fm CSV.
    Invalid,
    /// The library has no songs to match.
    EmptyLibrary,
    /// The file or the history could not be read or written.
    Failed,
    /// Stopped by the listener.
    Cancelled,
}

impl Failure {
    /// The snackbar, none for a stop asked for.
    pub fn text(self) -> Option<&'static str> {
        match self {
            Failure::Invalid => Some(s::history_import_invalid()),
            Failure::EmptyLibrary => Some(s::history_import_empty_library()),
            Failure::Failed => Some(s::history_import_failed()),
            Failure::Cancelled => None,
        }
    }
}

/// The import under way.
#[derive(Debug, Default)]
pub struct ListensState {
    /// Rows read so far; `None` when no import runs.
    pub progress: Option<u64>,
    run: u64,
    cancel: Option<Arc<AtomicBool>>,
    /// The file picked while the library is being read: its songs are not all known yet.
    waiting: Option<PathBuf>,
}

impl ListensState {
    pub fn running(&self) -> bool {
        self.progress.is_some()
    }
}

/// The finished import's summary (the phone's report dialog).
#[derive(Debug, Clone)]
pub struct Summary {
    pub report: ImportReport,
    /// "Turn on" for "Learn from my habits": listens came in, the switch is off and SMART is on.
    pub offer_habits: bool,
}

impl Summary {
    /// The report's lines, in the phone's order; the last two only when they say something.
    pub fn lines(&self) -> Vec<String> {
        let r = &self.report;
        let mut out = vec![
            s::history_import_imported(r.imported),
            s::history_import_songs(r.songs),
            s::history_import_not_in_library(r.not_in_library),
            s::history_import_already_present(r.already_present),
        ];
        if r.over_limit > 0 {
            out.push(s::history_import_over_limit(r.over_limit));
        }
        if r.unreadable > 0 {
            out.push(s::history_import_unreadable(r.unreadable));
        }
        if r.truncated {
            out.push(s::history_import_truncated().to_string());
        }
        out
    }
}

/// A scanned file as the matcher reads it (the phone's scanned `TrackDescriptor`).
fn descriptor(t: &lj_core::Track) -> lj_smart::TrackDescriptor {
    let artist = t.credit_line();
    lj_smart::TrackDescriptor {
        title: Some(t.title.clone()),
        artist: (!artist.is_empty()).then_some(artist),
        artists: t.artists.clone(),
        album: t.album.clone(),
        album_artist: t.album_artist.clone(),
        genre: t.genre.clone(),
        year: t.year,
        // 0: the scan could not tell.
        duration_ms: i64::try_from(t.duration_ms).ok().filter(|&ms| ms > 0),
        track_number: t.track_number.and_then(|n| i32::try_from(n).ok()),
        disc_number: t.disc_number.and_then(|n| i32::try_from(n).ok()),
        ..lj_smart::TrackDescriptor::new(t.id.0.clone())
    }
}

/// Reads `path` and folds its listens into `history` (on a worker thread): every scanned file is
/// a candidate, hidden ones too (a hidden copy's listens go to the copy it was merged into).
/// `progress` hears the rows read; `cancel` stops the import before anything is written.
/// The write takes the data folder's lock (`data`, as every writer of its files), and none is
/// made while a backup restore is under way there: the import then fails, writing nothing
/// ([`lj_backup::device::lock_data_unless_restoring`]). Lock order, as everywhere: the import's
/// own (one at a time, held while it reads), then the data folder's, then the log's.
/// `merges` are the duplicate finder's (`mergedInto = merges::survivorOf`,
/// ListenBrainzImportSettings.kt:126): a listen that fits only a hidden merged copy goes to the
/// track it went into.
#[allow(clippy::too_many_arguments)]
pub fn import_job(
    path: &Path,
    data: &Path,
    history: &ListeningHistory<FileHistoryStore>,
    tracks: &[lj_core::Track],
    hidden: &HashSet<String>,
    merges: &lj_backup::merges::MergeMap,
    now_ms: i64,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<ImportReport, Failure> {
    let library: Vec<lj_smart::TrackDescriptor> = tracks.iter().map(descriptor).collect();
    let file = std::fs::File::open(path).map_err(|e| {
        eprintln!("[listens] {} not opened: {e}", path.display());
        Failure::Failed
    })?;
    let merged_into = |copy: &str, shown: &dyn Fn(&str) -> bool| merges.survivor_of(copy, shown);
    let write_lock = || {
        let data = lj_backup::device::lock_data_unless_restoring(data)?;
        // As a duplicate merge's: a restore committed before may not yet have been read into the
        // player's copy of the log, which the import rewrites; read again under the lock.
        history.reload();
        Some(Box::new(data) as Box<dyn std::any::Any>)
    };
    let importer = Importer {
        merged_into: &merged_into,
        write_lock: &write_lock,
        ..Importer::new(&library, hidden, now_ms)
    };
    let result = importer.import(history, std::io::BufReader::new(file), |rows| {
        progress(rows);
        if cancel.load(Ordering::Relaxed) {
            Err(Stop)
        } else {
            Ok(())
        }
    });
    result.map_err(|e| {
        if !matches!(e, ImportError::Cancelled) {
            eprintln!("[listens] {} not imported: {e}", path.display());
        }
        match e {
            ImportError::Invalid(_) => Failure::Invalid,
            ImportError::LibraryEmpty => Failure::EmptyLibrary,
            ImportError::Cancelled => Failure::Cancelled,
            // A restore under way: "Could not import this file", nothing written.
            ImportError::Io(_) | ImportError::History(_) | ImportError::Busy => Failure::Failed,
        }
    })
}

fn ls(l: Ls) -> Message {
    Message::Listens(l)
}

impl App {
    /// The history the player writes, the same copy; a fresh one over the data folder when the
    /// player keeps none.
    fn shared_history(&self) -> Arc<ListeningHistory<FileHistoryStore>> {
        self.deps.player.shared_history().unwrap_or_else(|| {
            Arc::new(ListeningHistory::new(FileHistoryStore::in_directory(
                &self.deps.dirs.data,
            )))
        })
    }

    /// Starts the import of `path` on a thread of its own: its progress and its end come as
    /// messages, nothing is asked meanwhile.
    pub fn start_listens_import(&mut self, path: PathBuf) -> Task<Message> {
        if self.transfer_busy() {
            // Begun while the chooser was open.
            return self.tell(self.busy_words().to_string());
        }
        if self.scanning.is_some() {
            self.listens.progress = Some(0);
            self.listens.waiting = Some(path);
            return Task::none();
        }
        self.listens.run += 1;
        let run = self.listens.run;
        let cancel = Arc::new(AtomicBool::new(false));
        self.listens.cancel = Some(cancel.clone());
        self.listens.progress = Some(0);
        let history = self.shared_history();
        let tracks = self.x.scanned.clone();
        let hidden: HashSet<String> = self.x.stores.hidden_set.iter().cloned().collect();
        let now = self.clock.now_ms();
        let data = self.deps.dirs.data.clone();
        let (tx, rx) = iced::futures::channel::mpsc::unbounded();
        std::thread::spawn(move || {
            let merges = lj_duplicates::records::merges(&data);
            let r = import_job(
                &path,
                &data,
                &history,
                &tracks,
                &hidden,
                &merges,
                now,
                &cancel,
                |rows| {
                    let _ = tx.unbounded_send(ls(Ls::Progress(run, rows)));
                },
            );
            let _ = tx.unbounded_send(ls(Ls::Done(run, r)));
        });
        Task::run(rx, |m| m)
    }

    /// The library has been read: the import that waited for it begins.
    pub(super) fn listens_after_library(&mut self) -> Task<Message> {
        if self.scanning.is_some() {
            return Task::none();
        }
        let Some(path) = self.listens.waiting.take() else {
            return Task::none();
        };
        self.listens.progress = None;
        self.start_listens_import(path)
    }

    pub(super) fn update_listens(&mut self, l: Ls) -> Task<Message> {
        match l {
            Ls::Pick => {
                if self.transfer_busy() {
                    return Task::none();
                }
                super::chooser::ask(
                    lj_platform::pick_files(
                        s::history_import_section(),
                        s::history_import_section(),
                        &EXTENSIONS,
                    ),
                    |p| ls(Ls::Picked(p)),
                )
            }
            Ls::Picked(paths) => match paths.and_then(|p| p.into_iter().next()) {
                Some(path) => self.start_listens_import(path),
                None => Task::none(),
            },
            Ls::Progress(run, rows) => {
                if run == self.listens.run && self.listens.progress.is_some() {
                    self.listens.progress = Some(rows);
                }
                Task::none()
            }
            Ls::Cancel => {
                if self.listens.waiting.take().is_some() {
                    self.listens.progress = None;
                    return Task::none();
                }
                if let Some(c) = &self.listens.cancel {
                    c.store(true, Ordering::Relaxed);
                }
                Task::none()
            }
            Ls::Done(run, r) => {
                if run != self.listens.run {
                    return Task::none();
                }
                self.listens.progress = None;
                self.listens.cancel = None;
                match r {
                    Ok(report) => {
                        let summary = Summary {
                            report,
                            offer_habits: report.imported > 0
                                && !self.settings.learn_from_habits
                                && self.settings.smart_enabled,
                        };
                        let mut tasks = Vec::new();
                        if report.imported > 0 {
                            // Statistics, the play counts and For You read the log anew.
                            tasks.push(self.reread_history());
                        }
                        if self.x.dialog.as_ref().is_some_and(|d| d.holds_work()) {
                            tasks.push(
                                self.tell_result(s::history_import_imported(report.imported)),
                            );
                        } else {
                            self.menu = None;
                            self.x.dialog = Some(Dialog::HistoryImported(Box::new(summary)));
                        }
                        Task::batch(tasks)
                    }
                    Err(f) => match f.text() {
                        Some(text) => self.tell_result(text.to_string()),
                        None => Task::none(),
                    },
                }
            }
            Ls::HabitsOn => {
                if matches!(self.x.dialog, Some(Dialog::HistoryImported(_))) {
                    self.x.dialog = None;
                }
                self.settings.learn_from_habits = true;
                self.settings.save(&self.deps.dirs.data);
                Task::none()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, title: &str) -> lj_core::Track {
        lj_core::Track {
            id: lj_core::TrackId(id.into()),
            path: PathBuf::from(format!("{id}.mp3")),
            title: title.into(),
            artists: vec!["Band".into()],
            credit: None,
            album: None,
            album_artist: None,
            track_number: None,
            disc_number: None,
            year: None,
            original_year: None,
            genre: None,
            duration_ms: 200_000,
            file_size: 1,
            mtime_ms: 0,
            added_ms: 0,
        }
    }

    /// The import takes the finder's merges: a listen that fits only the hidden merged-away copy
    /// is written to the kept track (ListenBrainzFixesTest.kt:252, through the app's own job).
    #[test]
    fn the_import_writes_a_listen_of_a_merged_away_copy_to_the_kept_track() {
        let dir = std::env::temp_dir().join(format!("lj-ui-listens-merged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let export = dir.join("listens.jsonl");
        std::fs::write(
            &export,
            r#"{"listened_at":1700000000,"track_metadata":{"artist_name":"Band","track_name":"Song"}}"#,
        )
        .unwrap();
        let tracks = [track("mp3", "Song"), track("flac", "Song (Album Version)")];
        let hidden: HashSet<String> = ["mp3".to_string()].into();
        let merges = lj_backup::merges::decode(Some(&lj_backup::merges::remember(
            None,
            &[("mp3".into(), "flac".into())],
        )));
        let history = ListeningHistory::new(FileHistoryStore::in_directory(&dir));
        let report = import_job(
            &export,
            &dir,
            &history,
            &tracks,
            &hidden,
            &merges,
            1_800_000_000_000,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
        assert_eq!(report.imported, 1);
        let written: Vec<String> = history
            .all_events()
            .unwrap()
            .iter()
            .map(|e| e.track_id.as_str().to_owned())
            .collect();
        assert_eq!(written, ["flac"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// While a backup restore is under way in the data folder the import writes nothing and
    /// fails; once it is over the same import is made.
    #[test]
    fn an_import_during_a_restore_writes_nothing_and_fails() {
        let dir =
            std::env::temp_dir().join(format!("lj-ui-listens-restoring-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let export = dir.join("listens.jsonl");
        std::fs::write(
            &export,
            r#"{"listened_at":1700000000,"track_metadata":{"artist_name":"Band","track_name":"Song"}}"#,
        )
        .unwrap();
        let log = dir.join(lj_history::files::names::LISTENING_HISTORY);
        let stored =
            lj_history::ListenEvent::new("song", 1_600_000_000_000, 1_000, None, false, false)
                .serialize();
        std::fs::write(&log, format!("{stored}\n")).unwrap();
        let tracks = [track("song", "Song")];
        let hidden = HashSet::new();
        let merges = lj_backup::merges::decode(None);
        let history = ListeningHistory::new(FileHistoryStore::in_directory(&dir));
        let run = || {
            import_job(
                &export,
                &dir,
                &history,
                &tracks,
                &hidden,
                &merges,
                1_800_000_000_000,
                &AtomicBool::new(false),
                |_| {},
            )
        };
        let restore = lj_backup::device::RestoreUnderWay::begin(&dir);
        assert_eq!(run().unwrap_err(), Failure::Failed);
        assert_eq!(
            format!("{stored}\n"),
            std::fs::read_to_string(&log).unwrap()
        );
        assert_eq!(1, history.all_events().unwrap().len());
        drop(restore);
        assert_eq!(run().unwrap().imported, 1);
        assert_eq!(2, history.all_events().unwrap().len());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
