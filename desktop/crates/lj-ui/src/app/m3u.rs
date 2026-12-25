// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! M3U playlists in and out, as the phone does it (`PlaylistM3uImport.kt`, `PlaylistM3u.kt`).
//!
//! Import: the files (picked, opened with the app, or dropped on the window) are read and matched
//! off the window's thread; the report comes first, and nothing is written until a choice in it:
//! a new playlist per file that found tracks, or the found tracks added to Favorites. Where the
//! phone says only "Found 12 of 20 tracks", the window also lists each file's lines that found
//! nothing, and why.
//!
//! Export: a playlist (its own order) or Favorites (newest first) to a `.m3u8` file chosen in the
//! system's "save as" chooser. Rows are absolute paths unless "Relative paths in exported
//! playlists" is on (the phone's setting, off by default).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::Task;
use lj_library::m3u::{
    export_file_name, export_m3u_file, import_m3u_file, is_m3u_file_name, ExportOptions,
    ImportReport, M3uLibrary, PathStyle, Platform, UnresolvedReason,
};
use lj_player::Command;

use super::extra::{run_blocking, Dialog};
use super::{App, Message};
use crate::strings as s;

/// The file types the choosers offer.
const EXTENSIONS: [&str; 2] = ["m3u8", "m3u"];

#[derive(Debug, Clone)]
pub enum M3 {
    /// "Import M3U": the system's chooser.
    Import,
    Picked(Option<Vec<PathBuf>>),
    /// Playlist files to import (opened with the app, dropped, or picked).
    Open(Vec<PathBuf>),
    /// A file dropped on the window; the drops of one gesture are taken together.
    Dropped(PathBuf),
    DropsDone,
    /// The files read and matched.
    Read(Arc<Offer>),
    NewPlaylists,
    Favorites,
    /// "Export as M3U" of a playlist (its id), or of Favorites (`None`).
    Export(Option<String>),
    ExportTo(Arc<Asked>, Option<PathBuf>),
    /// The file's name and how many of the list's tracks it left out, or why it failed.
    Exported(Result<(String, usize), String>),
    RelativePaths(bool),
}

/// One picked file and what came of it.
#[derive(Debug, Clone)]
pub struct FileReport {
    pub file_name: String,
    /// `Err`: the file could not be read (gone, not readable, past the size bound).
    pub report: Result<ImportReport, ()>,
}

/// What the files come to, shown before anything is written (the phone's `M3uImportOffer`).
#[derive(Debug, Clone, Default)]
pub struct Offer {
    pub files: Vec<FileReport>,
}

impl Offer {
    /// The files that were read and have lines (the phone leaves the others out and counts them
    /// as skipped).
    pub fn imports(&self) -> impl Iterator<Item = &ImportReport> {
        self.files
            .iter()
            .filter_map(|f| f.report.as_ref().ok())
            .filter(|r| r.entries_total > 0 && !r.too_many_entries)
    }

    /// The files that become playlists: those with at least one found track.
    pub fn playlists(&self) -> Vec<ImportReport> {
        self.imports()
            .filter(|r| !r.resolved.is_empty())
            .cloned()
            .collect()
    }

    pub fn skipped(&self) -> usize {
        self.files.len() - self.imports().count()
    }

    /// Lines of the files, found or not.
    pub fn entry_count(&self) -> usize {
        self.imports().map(|r| r.entries_total).sum()
    }

    /// Lines that found their track.
    pub fn matched_count(&self) -> usize {
        self.imports().map(|r| r.resolved.len()).sum()
    }

    /// The found tracks in the files' order, each once.
    pub fn matched(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.imports()
            .flat_map(|r| r.tracks())
            .map(|t| t.0)
            .filter(|t| seen.insert(t.clone()))
            .collect()
    }

    /// Whether one file is offered (the files left out aside): the phone's single-playlist
    /// wording.
    pub fn single(&self) -> bool {
        self.imports().count() <= 1
    }

    /// The sheet's title: the one file's playlist name, or how many files are offered.
    pub fn title(&self) -> String {
        if self.single() {
            return self
                .imports()
                .next()
                .and_then(|r| r.name.clone())
                .unwrap_or_else(|| s::playlist_imported_name().to_string());
        }
        s::m3u_import_playlists(self.imports().count())
    }

    /// "Found 12 of 20 tracks", and the files left out.
    pub fn found_line(&self) -> String {
        let found = s::m3u_import_found(self.matched_count(), self.entry_count());
        match self.skipped() {
            0 => found,
            n => crate::i18n::dots(&[found, s::m3u_import_skipped(n)]),
        }
    }

    /// The snackbar after the playlists were made (`m3uImportedMessage`): how many tracks they
    /// hold, or how many of the lines came in when some found nothing.
    pub fn imported_message(&self) -> String {
        let (found, of) = (self.matched_count(), self.entry_count());
        if found == of {
            s::m3u_imported_all(self.playlists().iter().map(|r| r.tracks().len()).sum())
        } else {
            s::m3u_imported_partial(found, of)
        }
    }
}

/// Why a line found no track, in the window's words.
pub fn reason_words(r: UnresolvedReason) -> &'static str {
    match r {
        UnresolvedReason::NotInLibrary => s::m3u_not_in_library(),
        UnresolvedReason::Ambiguous => s::m3u_ambiguous(),
        UnresolvedReason::Contradicted => s::m3u_contradicted(),
        UnresolvedReason::NotAFile => s::m3u_not_a_file(),
        UnresolvedReason::LineTooLong => s::m3u_line_too_long(),
        UnresolvedReason::ControlCharacters => s::m3u_control_characters(),
    }
}

/// A list to export as it was when asked for. Its songs are looked up once the place is chosen.
#[derive(Debug)]
pub struct Asked {
    pub name: String,
    pub ids: Vec<String>,
    pub relative: bool,
}

/// A playlist to write: its name and tracks in order.
#[derive(Debug)]
pub struct Export {
    pub name: String,
    /// What the chooser offers (`export_file_name`).
    pub file_name: String,
    pub tracks: Vec<lj_library::Track>,
    /// The list's rows left out: tracks whose file this program does not know (not found by a
    /// scan: gone, on a drive not there, or a phone's track that never was here).
    pub left_out: usize,
    pub relative: bool,
}

/// Reads and matches `paths` against `tracks` (on a worker thread).
pub fn read_files(paths: &[PathBuf], tracks: &[lj_library::Track]) -> Offer {
    let library = M3uLibrary::new(
        tracks.iter().map(|t| &**t),
        &HashMap::new(),
        Platform::current(),
    );
    Offer {
        files: paths
            .iter()
            .map(|p| FileReport {
                file_name: p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.display().to_string()),
                report: import_m3u_file(p, &library).map_err(|e| {
                    eprintln!("[m3u] {} not read: {e}", p.display());
                }),
            })
            .collect(),
    }
}

/// Writes `export` to `target`: the file name, or why it failed.
pub fn write_file(export: &Export, target: &Path) -> Result<String, String> {
    let options = ExportOptions {
        paths: if export.relative {
            PathStyle::Relative
        } else {
            PathStyle::Absolute
        },
        platform: Platform::current(),
    };
    export_m3u_file(
        target,
        &export.name,
        export.tracks.iter().map(|t| &**t),
        &HashMap::new(),
        options,
    )
    .map(|()| {
        target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    })
    .map_err(|e| e.to_string())
}

/// Splits opened or dropped paths into playlist files and the rest.
pub fn split_playlists(paths: Vec<PathBuf>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    paths
        .into_iter()
        .partition(|p| p.to_str().is_some_and(is_m3u_file_name) && p.is_file())
}

/// The tracks of `ids` with a file this program knows, in order: those the library shows, and
/// those it keeps out of sight (removed from LatentJam, a file being repaired), which are still
/// the list's; and how many have no known file.
pub fn export_tracks(
    ids: &[String],
    shown: impl Fn(&str) -> Option<lj_library::Track>,
    scanned: &[lj_core::Track],
    album_folders: &HashSet<String>,
) -> (Vec<lj_library::Track>, usize) {
    let mut out = Vec::with_capacity(ids.len());
    let mut unseen: Vec<(usize, &str)> = Vec::new();
    for id in ids {
        match shown(id) {
            Some(t) => out.push(Some(t)),
            None => {
                unseen.push((out.len(), id));
                out.push(None);
            }
        }
    }
    if !unseen.is_empty() {
        let wanted: HashSet<&str> = unseen.iter().map(|(_, id)| *id).collect();
        let found: HashMap<&str, lj_library::Track> = scanned
            .iter()
            .filter(|t| wanted.contains(t.id.0.as_str()))
            .map(|t| {
                (
                    t.id.0.as_str(),
                    Arc::new(super::library::descriptor(t, album_folders)),
                )
            })
            .collect();
        for (at, id) in unseen {
            out[at] = found.get(id).cloned();
        }
    }
    let left_out = out.iter().filter(|t| t.is_none()).count();
    (out.into_iter().flatten().collect(), left_out)
}

fn m3(m: M3) -> Message {
    Message::M3u(m)
}

impl App {
    fn export_tracks(&self, ids: &[String]) -> (Vec<lj_library::Track>, usize) {
        let marks: HashSet<String> = self.settings.album_folders.iter().cloned().collect();
        export_tracks(
            ids,
            |id| {
                self.lib
                    .by_id
                    .get(id)
                    .and_then(|&i| self.lib.tracks.get(i).cloned())
            },
            &self.x.scanned,
            &marks,
        )
    }

    /// Writes the list to `target`. A song the library does not know may be one the scan under way
    /// has not come to: the file waits for it.
    fn export(&mut self, asked: Arc<Asked>, target: PathBuf) -> Task<Message> {
        let (tracks, left_out) = self.export_tracks(&asked.ids);
        if left_out > 0 && self.scanning.is_some() {
            self.x.m3u_exports_waiting.push((asked, target));
            return self.tell(s::reading_library().to_string());
        }
        let export = Export {
            file_name: export_file_name(&asked.name),
            name: asked.name.clone(),
            tracks,
            left_out,
            relative: asked.relative,
        };
        run_blocking(
            move || write_file(&export, &target).map(|file| (file, export.left_out)),
            |r| m3(M3::Exported(r)),
        )
    }

    /// The library has been read: the playlist files that waited for it are looked up or written.
    pub(super) fn m3u_after_library(&mut self) -> Task<Message> {
        if self.scanning.is_some() {
            return Task::none();
        }
        let mut tasks: Vec<Task<Message>> = std::mem::take(&mut self.x.m3u_exports_waiting)
            .into_iter()
            .map(|(asked, target)| self.export(asked, target))
            .collect();
        let opened = std::mem::take(&mut self.x.m3u_waiting);
        tasks.push(self.update_m3u(M3::Open(opened)));
        Task::batch(tasks)
    }

    pub(super) fn update_m3u(&mut self, m: M3) -> Task<Message> {
        match m {
            M3::Import => super::chooser::ask(
                lj_platform::pick_files(s::import_m3u(), s::m3u_files(), &EXTENSIONS),
                |p| m3(M3::Picked(p)),
            ),
            M3::Picked(None) => Task::none(),
            M3::Picked(Some(paths)) | M3::Open(paths) => {
                if paths.is_empty() {
                    return Task::none();
                }
                // Against a library that is not read yet the rows would be "not in your library".
                if self.scanning.is_some() {
                    self.x.m3u_waiting.extend(paths);
                    return self.tell(s::reading_library().to_string());
                }
                let tracks = self.lib.tracks.clone();
                run_blocking(
                    move || Arc::new(read_files(&paths, &tracks)),
                    |o| m3(M3::Read(o)),
                )
            }
            M3::Dropped(path) => {
                let first = self.x.dropped.is_empty();
                self.x.dropped.push(path);
                if first {
                    Task::done(m3(M3::DropsDone))
                } else {
                    Task::none()
                }
            }
            M3::DropsDone => {
                let (lists, files) = split_playlists(std::mem::take(&mut self.x.dropped));
                if !files.is_empty() {
                    self.send(Command::OpenFiles(files));
                }
                if lists.is_empty() {
                    Task::none()
                } else {
                    Task::done(m3(M3::Open(lists)))
                }
            }
            M3::Read(offer) => {
                let join = |old: &Arc<Offer>| {
                    let mut files = old.files.clone();
                    files.extend(offer.files.iter().cloned());
                    Arc::new(Offer { files })
                };
                let offer = match &self.x.dialog {
                    // Files that come in while a report is open (a second drop) join it.
                    Some(Dialog::M3u(old)) => join(old),
                    // It waits until that dialog closes (`held_import`).
                    Some(d) if d.holds_work() => {
                        self.x.m3u_held =
                            Some(self.x.m3u_held.as_ref().map_or(offer.clone(), join));
                        return Task::none();
                    }
                    _ => offer,
                };
                self.menu = None;
                self.x.dialog = Some(Dialog::M3u(offer));
                Task::none()
            }
            M3::NewPlaylists => {
                let Some(Dialog::M3u(offer)) = self.x.dialog.take() else {
                    return Task::none();
                };
                let reports = offer.playlists();
                if reports.is_empty() {
                    return Task::none();
                }
                let made = self
                    .x
                    .stores
                    .create_from_imports(&reports, s::playlist_imported_name());
                self.rebuild();
                match made {
                    Ok(()) => self.snack_of_edit(offer.imported_message(), None),
                    Err(e) => self.not_saved("playlists", &e),
                }
            }
            // Not held back while a restore or a duplicate merge runs (`transfer_busy`): the
            // change goes through the stores' lock, so it lands on the files a restore committed
            // (read again first) or makes a restore that has not committed yet compute again
            // over it, and while a merge holds the lists it is refused and said so
            // (`lists_busy`). Waiting for either would only drop the choice.
            M3::Favorites => {
                let Some(Dialog::M3u(offer)) = self.x.dialog.take() else {
                    return Task::none();
                };
                let matched = offer.matched();
                match self.x.stores.add_favorites(&matched) {
                    Ok(change) => {
                        self.rebuild();
                        self.favorites_told(&matched, change)
                    }
                    Err(e) => {
                        eprintln!("[m3u] favorites not saved: {e}");
                        self.show_snack(s::manage_failed().to_string())
                    }
                }
            }
            M3::Export(id) => {
                self.menu = None;
                // A list that could not be read is not an empty one: no file is written from it.
                if !self.x.stores.known_now(id.is_some()) {
                    eprintln!("[m3u] not exported: the list could not be read");
                    return self.show_snack(s::export_list_unreadable().to_string());
                }
                let (name, ids): (String, Vec<String>) = match &id {
                    Some(id) => match self.x.stores.playlist(id) {
                        Some(pl) => (pl.name.clone(), pl.track_ids.clone()),
                        None => return Task::none(),
                    },
                    None => (
                        s::auto_favorites().to_string(),
                        self.x.stores.favorite_list.clone(),
                    ),
                };
                let offered = export_file_name(&name);
                let asked = Arc::new(Asked {
                    name,
                    ids,
                    relative: self.settings.relative_playlist_paths,
                });
                super::chooser::ask(
                    async move {
                        lj_platform::save_file(
                            s::export_m3u(),
                            &offered,
                            s::m3u_files(),
                            &EXTENSIONS,
                        )
                        .await
                    },
                    move |target| m3(M3::ExportTo(asked.clone(), target)),
                )
            }
            M3::ExportTo(_, None) => Task::none(),
            M3::ExportTo(asked, Some(target)) => self.export(asked, target),
            M3::Exported(Ok((file, 0))) => self.tell_result(s::m3u_exported(&file)),
            M3::Exported(Ok((file, left_out))) => {
                self.tell_result(s::m3u_exported_left_out(&file, left_out))
            }
            M3::Exported(Err(e)) => {
                eprintln!("[m3u] playlist not written: {e}");
                self.tell_result(s::manage_failed().to_string())
            }
            M3::RelativePaths(on) => {
                self.settings.relative_playlist_paths = on;
                self.settings.save(&self.deps.dirs.data);
                Task::none()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core(id: &str) -> lj_core::Track {
        lj_core::Track {
            id: lj_core::TrackId(id.to_owned()),
            path: PathBuf::from(format!("/music/{id}.flac")),
            title: id.to_uppercase(),
            artists: vec!["Artist".to_owned()],
            credit: None,
            album: None,
            album_artist: None,
            track_number: None,
            disc_number: None,
            year: None,
            original_year: None,
            genre: None,
            duration_ms: 1_000,
            file_size: 1,
            mtime_ms: 0,
            added_ms: 0,
        }
    }

    #[test]
    fn an_export_writes_every_track_whose_file_is_known_and_counts_the_rest() {
        // "a" is shown; "h" is out of sight (removed from LatentJam, or a file being repaired)
        // but scanned; "gone" was never found by a scan here.
        let scanned = [core("a"), core("h")];
        let shown = |id: &str| {
            (id == "a").then(|| {
                Arc::new(super::super::library::descriptor(
                    &scanned[0],
                    &HashSet::new(),
                ))
            })
        };
        let ids: Vec<String> = ["h", "gone", "a", "h"].map(str::to_owned).to_vec();
        let (tracks, left_out) = export_tracks(&ids, shown, &scanned, &HashSet::new());
        assert_eq!(
            tracks.iter().map(|t| t.id.0.as_str()).collect::<Vec<_>>(),
            ["h", "a", "h"],
            "in the list's order, each row as it is"
        );
        assert_eq!(left_out, 1);
        assert_eq!(
            s::m3u_exported_left_out("Mix.m3u8", 2),
            "Playlist saved as Mix.m3u8. 2 of its tracks aren't on this computer and were left out."
        );
    }
}
