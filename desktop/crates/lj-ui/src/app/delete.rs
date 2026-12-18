// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! "Delete from device" (TrackActionsSheet.kt's `DeleteTrackDialog` / `DeleteTracksDialog`,
//! TrackDeleter.kt, App.kt's `deleteTrack`). The phone's question first; then each file goes to
//! the system's Trash (the Recycle Bin on Windows) through [`lj_platform::trash`], never deleted
//! for good. A file outside the library's folders is refused, and a file the Trash will not take
//! stays where it is. Afterwards, as on the phone: the tracks whose files went leave the queue
//! (`retainQueue`: the playing one as if it ended), the library is scanned again, and the
//! snackbar says how it went in the phone's words. Playlists, hearts, listens, the analysis and
//! the covers are left to that scan, as the phone leaves them; files beside a track (an `.lrc`)
//! stay, because the phone has no rule for them.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::Task;
use lj_player::Command;

use super::extra::{run_blocking, Dialog, X};
use super::{App, Message};
use crate::i18n::{fmt, tmpl};
use crate::strings as s;

/// What moves a file to the Trash: the system's, or a test's own.
pub type Trash = Arc<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

/// The Trash the window uses.
pub struct DeleteState {
    pub trash: Trash,
}

impl Default for DeleteState {
    fn default() -> Self {
        DeleteState {
            trash: Arc::new(|p: &Path| lj_platform::trash::move_to_trash(p).map(|_| ())),
        }
    }
}

/// One file to delete.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub id: String,
    pub path: PathBuf,
}

/// The question: the files, and the track's title when there is one.
#[derive(Clone, Debug)]
pub struct Ask {
    pub targets: Vec<Target>,
    pub title: Option<String>,
}

/// What a delete did (`TrackDeleteReport`): the ids whose files went, and how many did not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub deleted: Vec<String>,
    /// The Trash would not take them, or they were outside the library's folders.
    pub failed: usize,
}

impl Report {
    fn total(&self) -> usize {
        self.deleted.len() + self.failed
    }

    /// The snackbar's words (App.kt's `deleteTrack`): a summary when part of it went, or when a
    /// file of several did not; else "Track deleted" or the failure.
    pub fn message(&self) -> Option<String> {
        let deleted = self.deleted.len();
        if deleted == 0 && self.failed == 0 {
            return None;
        }
        let partial = deleted > 0 && deleted < self.total();
        Some(if partial || (self.total() > 1 && self.failed > 0) {
            fmt(
                tmpl::track_delete_summary(),
                &[&deleted, &0usize, &self.failed, &0usize],
            )
        } else if self.failed > 0 {
            failed_words().to_string()
        } else {
            s::track_deleted().to_string()
        })
    }
}

/// The confirmation's title: the phone's "Delete this track?" / "Delete 3 tracks?".
pub fn ask_title(ask: &Ask) -> String {
    match ask.targets.len() {
        1 => s::delete_track_title().to_string(),
        n => fmt(tmpl::delete_tracks_title(n as u64), &[&n]),
    }
}

/// The confirmation's words, in the system's name for its Trash.
pub fn ask_words(ask: &Ask) -> String {
    match (&ask.title, ask.targets.len()) {
        (Some(title), 1) => fmt(
            if cfg!(windows) {
                tmpl::delete_track_bin()
            } else {
                tmpl::delete_track_trash()
            },
            &[title],
        ),
        (_, n) => fmt(
            if cfg!(windows) {
                tmpl::delete_tracks_bin()
            } else {
                tmpl::delete_tracks_trash()
            },
            &[&n],
        ),
    }
}

fn failed_words() -> &'static str {
    if cfg!(windows) {
        s::delete_failed_bin()
    } else {
        s::delete_failed_trash()
    }
}

/// Whether `path` is a file inside one of `folders` (followed through links, so a link out of
/// a folder does not count as inside it). The file itself may be a link: the link is trashed.
pub fn inside_folders(path: &Path, folders: &[PathBuf]) -> bool {
    let (Some(parent), Some(_)) = (path.parent(), path.file_name()) else {
        return false;
    };
    let Ok(parent) = parent.canonicalize() else {
        return false;
    };
    folders.iter().any(|f| {
        f.canonicalize()
            .is_ok_and(|folder| parent.starts_with(&folder))
    })
}

/// Moves each target's file to the Trash (on a worker thread): those outside `folders` are
/// refused, and a failure costs that file only.
pub fn delete_files(targets: &[Target], folders: &[PathBuf], trash: &Trash) -> Report {
    let mut report = Report::default();
    for t in targets {
        if !inside_folders(&t.path, folders) {
            eprintln!(
                "[delete] {} is outside the library's folders: refused",
                t.path.display()
            );
            report.failed += 1;
            continue;
        }
        match trash(&t.path) {
            Ok(()) => report.deleted.push(t.id.clone()),
            Err(e) => {
                eprintln!("[delete] {} not moved to the Trash: {e}", t.path.display());
                report.failed += 1;
            }
        }
    }
    report
}

impl App {
    /// "Delete from device" on `songs`: the question.
    pub(super) fn ask_delete(&mut self, songs: &[usize]) -> Task<Message> {
        self.menu = None;
        let mut seen = HashSet::new();
        let targets: Vec<Target> = songs
            .iter()
            .filter_map(|&i| self.lib.core.get(i))
            .filter(|t| seen.insert(t.id.0.clone()))
            .map(|t| Target {
                id: t.id.0.clone(),
                path: t.path.clone(),
            })
            .collect();
        if targets.is_empty() {
            return Task::none();
        }
        let title = match songs {
            [one] => self.lib.core.get(*one).map(|t| t.title.clone()),
            _ => None,
        };
        self.x.dialog = Some(Dialog::Delete(Box::new(Ask { targets, title })));
        Task::none()
    }

    /// Shift+Del (⇧⌘⌫): the selected tracks of a track list.
    pub(super) fn key_delete_from_device(&mut self) -> Task<Message> {
        if !self.page.is_track_list() || self.list.sel.is_empty() {
            return Task::none();
        }
        let songs = self.selected();
        self.ask_delete(&songs)
    }

    /// The dialog's Delete: the files go to the Trash on a thread of their own.
    pub(super) fn confirm_delete(&mut self, ask: Ask) -> Task<Message> {
        let folders = self.library.folders().to_vec();
        let trash = Arc::clone(&self.x.delete.trash);
        run_blocking(
            move || Arc::new(delete_files(&ask.targets, &folders, &trash)),
            |r| Message::X(X::Deleted(r)),
        )
    }

    /// The files went (or some did): the queue lets them go, the library is read again, and the
    /// snackbar says how it went.
    pub(super) fn after_delete(&mut self, report: &Report) -> Task<Message> {
        let mut tasks = Vec::new();
        if !report.deleted.is_empty() {
            let ids: HashSet<lj_core::TrackId> = report
                .deleted
                .iter()
                .map(|id| lj_core::TrackId(id.clone()))
                .collect();
            self.send(Command::RemoveTracks(ids));
            self.list.sel.clear();
            if !self.library.folders().is_empty() {
                tasks.push(self.start_scan());
            }
        }
        if let Some(text) = report.message() {
            tasks.push(self.show_snack(text));
        }
        Task::batch(tasks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_snackbar_says_what_the_phone_says() {
        let r = |deleted: usize, failed: usize| Report {
            deleted: (0..deleted).map(|i| i.to_string()).collect(),
            failed,
        };
        assert_eq!(r(0, 0).message(), None);
        assert_eq!(r(1, 0).message().as_deref(), Some(s::track_deleted()));
        assert_eq!(r(3, 0).message().as_deref(), Some(s::track_deleted()));
        assert_eq!(r(0, 1).message().as_deref(), Some(failed_words()));
        let summary =
            |d: usize, f: usize| fmt(tmpl::track_delete_summary(), &[&d, &0usize, &f, &0usize]);
        assert_eq!(r(2, 1).message(), Some(summary(2, 1)));
        assert_eq!(r(0, 2).message(), Some(summary(0, 2)));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_outside_the_folders_or_behind_a_link_out_of_them_is_refused() {
        let root = std::env::temp_dir().join(format!("lj-delete-inside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let music = root.join("music");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(music.join("a")).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, music.join("link")).unwrap();
        let folders = [music.clone()];
        assert!(inside_folders(&music.join("a/x.mp3"), &folders));
        assert!(!inside_folders(&elsewhere.join("x.mp3"), &folders));
        assert!(!inside_folders(&music.join("link/x.mp3"), &folders));
        assert!(!inside_folders(
            &music.join("a/../../elsewhere/x.mp3"),
            &folders
        ));
        assert!(!inside_folders(Path::new("/"), &folders));
        let _ = std::fs::remove_dir_all(&root);
    }
}
