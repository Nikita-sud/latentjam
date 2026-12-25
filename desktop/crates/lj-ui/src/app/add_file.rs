// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! "Add to library" for a file opened from outside (the phone's TemporaryTrack.android.kt): the
//! question first, with the music folder it goes to; then the copy, on a thread of its own
//! ([`lj_core::copy_in`]: nothing is written over, the original stays); then a scan, after which
//! the playing track is the library's ([`Command::FileAdded`]). As on the phone only the song
//! is copied, not a playlist or lyrics beside it.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use iced::Task;
use lj_core::copy_in::{copy_in, CopyIn};
use lj_player::Command;

use super::extra::{run_blocking, Dialog, FileTrouble, X};
use super::{App, Message};
use crate::i18n::{fmt, tmpl};
use crate::strings as s;

#[derive(Clone, Debug)]
pub enum Af {
    /// The menu's item, for the file at this place.
    Start(PathBuf),
    /// The question can be asked: the folders that can be reached now.
    Ask(PathBuf, Vec<PathBuf>),
    /// It lies in a music folder already.
    Inside(PathBuf),
    /// The n-th folder is chosen.
    Folder(usize),
    /// There is none: add one.
    AddFolder,
    /// "Add to library" in the question.
    Confirm,
    /// How much of a copy (by its number) is done.
    Progress(u64, f32),
    /// That copy, of this file into this folder, ended.
    Done(u64, PathBuf, PathBuf, Arc<io::Result<CopyIn>>),
}

/// The question, and the copy it started.
#[derive(Debug)]
pub struct Ask {
    pub file: PathBuf,
    /// Empty: there is nowhere to put it.
    pub folders: Vec<PathBuf>,
    pub chosen: usize,
    pub copying: Option<Copying>,
}

#[derive(Debug)]
pub struct Copying {
    number: u64,
    pub done: f32,
    cancel: Arc<AtomicBool>,
}

impl Copying {
    /// The copy ends soon and takes away what it wrote.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn af(a: Af) -> Message {
    Message::X(X::AddFile(a))
}

/// Whether a scan of one of `folders` reads the file: it lies inside, and no name on the way to it
/// from there begins with a dot. The folder's own name, and those above it, do not count.
fn a_scan_reads(file: &Path, folders: &[PathBuf]) -> bool {
    let (Some(parent), Some(name)) = (file.parent(), file.file_name()) else {
        return false;
    };
    let Ok(parent) = parent.canonicalize() else {
        return false;
    };
    let hidden = |name: &std::ffi::OsStr| name.as_encoded_bytes().starts_with(b".");
    folders.iter().any(|folder| {
        let folder = folder.canonicalize();
        let below = folder.as_ref().map(|f| parent.strip_prefix(f));
        matches!(below, Ok(Ok(below)) if !below.iter().chain([name]).any(hidden))
    })
}

/// Why a copy into `folder` failed.
fn failed_words(e: &io::Error, folder: &Path) -> String {
    match e.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            fmt(tmpl::add_file_no_space(), &[&folder.to_string_lossy()])
        }
        _ => s::add_to_library_failed().to_string(),
    }
}

impl App {
    pub(super) fn update_add_file(&mut self, a: Af) -> Task<Message> {
        match a {
            // Which songs the library has is not known yet.
            Af::Start(file) if self.scanning.is_some() && !self.x.scanned_once => {
                self.keep_waiting(file);
                self.tell(s::reading_library().to_string())
            }
            Af::Start(file) => {
                let id = lj_core::track_key(&file);
                if self.x.scanned.iter().any(|t| t.id == id) {
                    return self.already_added(&file);
                }
                // The folders may be on a drive that sleeps.
                let folders = self.library.folders().to_vec();
                run_blocking(
                    move || {
                        if !file.is_file() {
                            Message::X(X::FileNotShown(FileTrouble::Missing(file)))
                        } else if a_scan_reads(&file, &folders) {
                            af(Af::Inside(file))
                        } else {
                            let there = folders.into_iter().filter(|f| f.is_dir()).collect();
                            af(Af::Ask(file, there))
                        }
                    },
                    |m| m,
                )
            }
            Af::Inside(file) => self.file_added(file.clone(), file),
            Af::Ask(file, folders) => {
                if self.x.dialog.is_some() {
                    // One opened meanwhile: this question comes after it.
                    self.keep_waiting(file);
                    return Task::none();
                }
                self.menu = None;
                self.x.dialog = Some(Dialog::AddFile(Box::new(Ask {
                    file,
                    folders,
                    chosen: 0,
                    copying: None,
                })));
                Task::none()
            }
            Af::Folder(n) => {
                if let Some(Dialog::AddFile(ask)) = &mut self.x.dialog {
                    if ask.copying.is_none() && n < ask.folders.len() {
                        ask.chosen = n;
                    }
                }
                Task::none()
            }
            Af::AddFolder => {
                self.x.dialog = None;
                self.update(Message::AddFolder)
            }
            Af::Confirm => self.copy_file(),
            Af::Progress(number, done) => {
                if let Some(Dialog::AddFile(ask)) = &mut self.x.dialog {
                    if let Some(c) = ask.copying.as_mut().filter(|c| c.number == number) {
                        c.done = done;
                    }
                }
                Task::none()
            }
            Af::Done(number, file, folder, result) => {
                // Cancel may have closed it, and the listener asked for another.
                if matches!(&self.x.dialog, Some(Dialog::AddFile(a)) if a.copying.as_ref().is_some_and(|c| c.number == number))
                {
                    self.x.dialog = None;
                }
                match &*result {
                    Ok(CopyIn::Cancelled) => Task::none(),
                    Ok(CopyIn::Copied(to)) => self.file_added(file, to.clone()),
                    Ok(CopyIn::AlreadyThere(at)) => {
                        let told = self.already_added(at);
                        self.send(Command::FileAdded {
                            from: file,
                            to: at.clone(),
                        });
                        // A file put there since the last scan.
                        let id = lj_core::track_key(at);
                        if self.x.scanned.iter().any(|t| t.id == id) {
                            told
                        } else {
                            Task::batch([told, self.start_scan()])
                        }
                    }
                    Err(e) => {
                        eprintln!("[ui] {} not added: {e}", file.display());
                        self.tell(failed_words(e, &folder))
                    }
                }
            }
        }
    }

    fn keep_waiting(&mut self, file: PathBuf) {
        if !self.x.add_waiting.contains(&file) {
            self.x.add_waiting.push(file);
        }
    }

    /// The next file that waits (`add_waiting`), once the library has been read and no dialog is
    /// open. Asked after every message.
    pub(super) fn held_file(&mut self) -> Task<Message> {
        let reading = self.scanning.is_some() && !self.x.scanned_once;
        if self.x.add_waiting.is_empty() || reading || self.x.dialog.is_some() {
            return Task::none();
        }
        let file = self.x.add_waiting.remove(0);
        self.update_add_file(Af::Start(file))
    }

    fn copy_file(&mut self) -> Task<Message> {
        let number = self.x.id();
        let Some(Dialog::AddFile(ask)) = &mut self.x.dialog else {
            return Task::none();
        };
        let (None, Some(folder)) = (&ask.copying, ask.folders.get(ask.chosen).cloned()) else {
            return Task::none();
        };
        let Some(job) = self.deps.writing.begin() else {
            return Task::none();
        };
        let data = self.deps.dirs.data.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        ask.copying = Some(Copying {
            number,
            done: 0.0,
            cancel: cancel.clone(),
        });
        let file = ask.file.clone();
        // Not the hidden songs: one of those can be had again by adding its file.
        let library = self.lib.core.clone();
        let (tx, rx) = iced::futures::channel::mpsc::unbounded();
        std::thread::spawn(move || {
            let mut told = 0;
            let result = copy_in(&file, &folder, &library, &cancel, |done| {
                let percent = (done * 100.0) as i32;
                if percent > told {
                    told = percent;
                    let _ = tx.unbounded_send(af(Af::Progress(number, done)));
                }
            });
            job.done(&data, || {
                let failed = result.as_ref().err()?;
                Some(failed_words(failed, &folder))
            });
            let _ = tx.unbounded_send(af(Af::Done(number, file, folder, Arc::new(result))));
        });
        Task::run(rx, |m| m)
    }

    /// `to` is in a music folder now: the library is read again. A song hidden there before keeps
    /// its place in the hidden list after its file is gone; the listener asks for this file, so
    /// it is shown.
    fn file_added(&mut self, from: PathBuf, to: PathBuf) -> Task<Message> {
        let id = lj_core::track_key(&to).0;
        let stores = &mut self.x.stores;
        let shown = if stores.hidden_set.contains(&id) || !stores.hidden_known {
            stores.unhide(&[id])
        } else {
            Ok(())
        };
        self.send(Command::FileAdded { from, to });
        let told = match shown {
            Ok(()) => self.tell(s::added_to_library().to_string()),
            Err(e) => self.not_saved("hidden tracks", &e),
        };
        Task::batch([told, self.start_scan()])
    }

    fn already_added(&mut self, at: &Path) -> Task<Message> {
        let hidden = (self.x.stores.hidden_set).contains(&lj_core::track_key(at).0);
        self.tell(if hidden {
            fmt(tmpl::hidden_in_library(), &[&s::hidden_tracks()])
        } else {
            s::already_in_library().to_string()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_library_below_a_dotted_folder_has_its_new_files() {
        let root = std::env::temp_dir().join(format!("lj-add-dotted-{}", std::process::id()));
        let library = root.join(".local").join("music");
        std::fs::create_dir_all(library.join("a")).unwrap();
        std::fs::create_dir_all(library.join(".x")).unwrap();
        let folders = [library.clone()];
        assert!(a_scan_reads(&library.join("a").join("new.mp3"), &folders));
        assert!(!a_scan_reads(&library.join(".x").join("new.mp3"), &folders));
        assert!(!a_scan_reads(&library.join(".new.mp3"), &folders));
        assert!(!a_scan_reads(&root.join("new.mp3"), &folders));
        let _ = std::fs::remove_dir_all(&root);
    }
}
