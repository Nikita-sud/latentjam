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

use std::collections::{HashMap, HashSet};
use std::io::{self, Read as _, Seek as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::Task;
use lj_player::Command;

use super::extra::{Dialog, X};
use super::{App, Message};
use crate::i18n::{fmt, tmpl};
use crate::strings as s;
use crate::writing::Writing;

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

/// `trash`, taking no further file once the program is ending.
pub(super) fn until_the_end(trash: &Trash, writing: &Writing) -> Trash {
    let (trash, writing) = (Arc::clone(trash), writing.clone());
    Arc::new(move |p: &Path| {
        if writing.ending() {
            return Err(std::io::Error::other("the program is ending"));
        }
        trash(p)
    })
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
    /// How many of `failed` another program was using (Windows).
    pub in_use: usize,
    /// The ids whose files stayed because another track of the library plays the same file
    /// ([`Kept`]).
    pub shared: Vec<String>,
    /// How many copies of a duplicates merge stayed because the file of the copy to keep could
    /// not be read ([`delete_copies`]); none in a plain delete.
    pub unread: usize,
}

impl Report {
    fn total(&self) -> usize {
        self.deleted.len() + self.failed
    }

    /// The snackbar's words (App.kt's `deleteTrack`): a summary when part of it went, or when a
    /// file of several did not; else "Track deleted", how many went, or the failure. The files kept because
    /// another track plays them are said apart, after (the phone has no links to files).
    pub fn message(&self) -> Option<String> {
        let shared =
            (!self.shared.is_empty()).then(|| fmt(tmpl::delete_kept_same(), &[&self.shared.len()]));
        // One file refused alone says it itself.
        let in_use = (self.total() > 1).then(|| self.in_use_words()).flatten();
        let said: Vec<String> = [self.trash_message(), in_use, shared]
            .into_iter()
            .flatten()
            .collect();
        (!said.is_empty()).then(|| said.join(" "))
    }

    /// How many of the files that stayed another program was using, when any was.
    pub fn in_use_words(&self) -> Option<String> {
        (self.in_use > 0).then(|| fmt(tmpl::delete_in_use(), &[&self.in_use]))
    }

    fn trash_message(&self) -> Option<String> {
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
        } else if self.in_use > 0 {
            s::file_in_use().to_string()
        } else if self.failed > 0 {
            failed_words().to_string()
        } else if deleted > 1 {
            fmt(tmpl::tracks_deleted(), &[&deleted])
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
/// Waits as long as the drive does: not for the window's thread.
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

/// Whether the track `id` lies inside one of `folders` by its name alone. No disk is asked, so
/// the window's thread may; [`inside_folders`] has the last word before a file goes.
pub fn named_inside(id: &str, folders: &[PathBuf]) -> bool {
    (folders.iter()).any(|f| id.starts_with(&lj_core::reach::dir_prefix(f)))
}

/// Which file a path plays, links followed: the system's numbers for it, never its name, size or
/// date (two copies on an exFAT drive may share all three).
#[derive(Clone, Copy, Debug, PartialEq)]
struct FileId {
    /// The device and inode on Unix, the volume serial number and file index on Windows.
    id: (u64, u64),
    /// How many names (hard links) the file has.
    links: u64,
}

/// The [`FileId`] of a path; `None` when it cannot be told.
fn file_identity(path: &Path) -> Option<FileId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|m| FileId {
            id: (m.dev(), m.ino()),
            links: m.nlink(),
        })
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        // No access asked: only the file's information is read, whoever holds it open.
        let file = std::fs::OpenOptions::new()
            .access_mode(0)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)
            .ok()?;
        // SAFETY: the handle is open for the call; the structure is plain data the call fills.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
        (ok != 0).then(|| FileId {
            id: (
                u64::from(info.dwVolumeSerialNumber),
                (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
            ),
            links: u64::from(info.nNumberOfLinks),
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// Whether the file at `path` is there and can be read: a file (links followed) that is not
/// empty, opened now and read at both ends. The library's list alone does not say so: the file may
/// have gone, or its drive, since the last scan. Waits as long as the drive does: not for the
/// window's thread, nor under a lock.
pub fn can_be_read(path: &Path) -> bool {
    let read = || -> io::Result<()> {
        // Asked before it is opened: opening a pipe would wait for its other end.
        if !std::fs::metadata(path)?.is_file() {
            return Err(io::Error::other("not a file"));
        }
        let mut file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        if len == 0 {
            return Err(io::Error::other("an empty file"));
        }
        let mut part = vec![0u8; len.min(4096) as usize];
        file.read_exact(&mut part)?;
        file.seek(io::SeekFrom::Start(len - part.len() as u64))?;
        file.read_exact(&mut part)
    };
    read()
        .inspect_err(|e| eprintln!("[delete] {} cannot be read: {e}", path.display()))
        .is_ok()
}

/// Whether copies of the track at `path` may go: its file can be read, and which file it is can
/// be told, so that a copy that is the same file is seen.
pub fn can_stand_for_copies(path: &Path) -> bool {
    can_be_read(path) && file_identity(path).is_some()
}

/// `path` as one spelling: its folder resolved, its own name as it is (a link stays the link).
fn spelled(path: &Path, folders: &mut HashMap<PathBuf, Option<PathBuf>>) -> Option<PathBuf> {
    let (parent, name) = (path.parent()?, path.file_name()?);
    let parent = folders
        .entry(parent.to_path_buf())
        .or_insert_with(|| parent.canonicalize().ok())
        .clone()?;
    Some(parent.join(name))
}

/// What the tracks that stay rest on: the files they play, and every link on the way to them. A
/// file one of them rests on is not moved to the Trash: a link to it would point at nothing (the
/// scanner keeps links to files, `lj_core::library::walk`). A file several names share (a hard
/// link) counts too: trashing one name frees nothing, and on a volume that ignores case another
/// spelling of the same name cannot be told from a second name. A link itself may go: the
/// Trash takes the link, not what it points at (`lj_platform::trash` names the path without
/// resolving it), unless a kept track's own link chain passes through it.
///
/// A drive that does not number its files (some network ones) gives every one the same number, or
/// zero. There a file is told by its place instead: two places are two files, unless it has
/// several names, or its name is met again on another share, which may show the same folder.
#[derive(Default)]
pub struct Kept {
    /// The paths of the files, by their numbers.
    files: HashMap<(u64, u64), Vec<PathBuf>>,
    /// The files on drives that do not number them, by [`place`]: filled when first asked for.
    places: HashSet<Place>,
    identify: Identify,
    names: HashSet<PathBuf>,
    folders: HashMap<PathBuf, Option<PathBuf>>,
}

/// What tells a file's [`FileId`]: the system, or a test's own.
struct Identify(fn(&Path) -> Option<FileId>);

impl Default for Identify {
    fn default() -> Self {
        Identify(file_identity)
    }
}

impl Identify {
    /// Whether `id`, the number of the file at `path`, says nothing: zero, or its folder's too.
    fn says_nothing(&self, path: &Path, id: (u64, u64)) -> bool {
        id.1 == 0
            || path
                .canonicalize()
                .ok()
                .and_then(|p| (self.0)(p.parent()?))
                .is_some_and(|folder| folder.id == id)
    }
}

/// Where a file is, links followed, whatever the case it is spelled in.
#[derive(PartialEq, Eq, Hash)]
struct Place {
    /// The drive or share its path starts with (Windows; empty elsewhere).
    share: String,
    path: String,
    name: String,
}

fn place(path: &Path) -> Option<Place> {
    let lower = |s: &std::ffi::OsStr| s.to_string_lossy().to_lowercase();
    let path = path.canonicalize().ok()?;
    // Before the case goes: "UNC" in small letters is no longer read as a share.
    let share = match path.components().next() {
        Some(std::path::Component::Prefix(p)) => lower(p.as_os_str()),
        _ => String::new(),
    };
    Some(Place {
        share,
        path: lower(path.as_os_str()),
        name: lower(path.file_name()?),
    })
}

impl Kept {
    /// Over the files of every track that stays.
    pub fn of<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Kept {
        let mut kept = Kept::default();
        for path in paths {
            kept.add(path);
        }
        kept
    }

    /// One more track that stays.
    pub fn add(&mut self, path: &Path) {
        if let Some(file) = (self.identify.0)(path) {
            self.files
                .entry(file.id)
                .or_default()
                .push(path.to_path_buf());
        }
        // The links on the way (a link to a link to the file): each one a name it needs.
        let mut at = path.to_path_buf();
        for _ in 0..40 {
            let is_link = std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink());
            if !is_link {
                break;
            }
            if let Some(name) = spelled(&at, &mut self.folders) {
                self.names.insert(name);
            }
            let Ok(to) = std::fs::read_link(&at) else {
                break;
            };
            at = match at.parent() {
                Some(parent) if to.is_relative() => parent.join(to),
                _ => to,
            };
            if let Some(name) = spelled(&at, &mut self.folders) {
                self.names.insert(name);
            }
        }
    }

    /// Whether moving `path` to the Trash would take away what a kept track plays.
    pub fn needs(&mut self, path: &Path) -> bool {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return false;
        };
        if spelled(path, &mut HashMap::new()).is_some_and(|name| self.names.contains(&name)) {
            return true;
        }
        if meta.file_type().is_symlink() {
            return false;
        }
        let Some(file) = (self.identify.0)(path) else {
            return false;
        };
        let Some(same_number) = self.files.get_mut(&file.id) else {
            return false;
        };
        if file.links > 1 || !self.identify.says_nothing(path, file.id) {
            return true;
        }
        self.places
            .extend(same_number.drain(..).filter_map(|p| place(&p)));
        let Some(at) = place(path) else {
            return true;
        };
        self.places.contains(&at)
            || (self.places.iter()).any(|p| p.share != at.share && p.name == at.name)
    }
}

/// Moves each target's file to the Trash (on a worker thread): those outside `folders` are
/// refused, so is a file a track in `kept` plays, and a failure costs that file only. Links go
/// first, and a target that stays joins `kept`: a file is not trashed from under a link to it
/// that the Trash would not take.
pub fn delete_files(
    targets: &[Target],
    folders: &[PathBuf],
    kept: &mut Kept,
    trash: &Trash,
) -> Report {
    move_files(targets, folders, kept, None, trash)
}

/// [`delete_files`] for the copies of a duplicates merge, `keep` naming for each (by its id) the
/// file of the track that stands for it. Right before a copy goes that file is read
/// ([`can_stand_for_copies`]): where it cannot be, or its path is not known, the copy stays, as it
/// may be the last one. So does a copy of which it cannot be told whether it is that same file.
pub fn delete_copies(
    targets: &[Target],
    folders: &[PathBuf],
    kept: &mut Kept,
    keep: &HashMap<String, PathBuf>,
    trash: &Trash,
) -> Report {
    move_files(targets, folders, kept, Some(keep), trash)
}

fn move_files(
    targets: &[Target],
    folders: &[PathBuf],
    kept: &mut Kept,
    keep: Option<&HashMap<String, PathBuf>>,
    trash: &Trash,
) -> Report {
    let mut report = Report::default();
    let is_link =
        |t: &&Target| std::fs::symlink_metadata(&t.path).is_ok_and(|m| m.file_type().is_symlink());
    let (links, files): (Vec<&Target>, Vec<&Target>) = targets.iter().partition(is_link);
    for t in links.into_iter().chain(files) {
        if !inside_folders(&t.path, folders) {
            eprintln!(
                "[delete] {} is outside the library's folders: refused",
                t.path.display()
            );
            report.failed += 1;
            kept.add(&t.path);
            continue;
        }
        if let Some(keep) = keep {
            match keep.get(&t.id).filter(|p| can_stand_for_copies(p)) {
                // As it is now: it may have become a link to this copy since `kept` was made.
                Some(path) => kept.add(path),
                None => {
                    eprintln!(
                        "[delete] {} stays: the copy to keep cannot be read",
                        t.path.display()
                    );
                    report.unread += 1;
                    kept.add(&t.path);
                    continue;
                }
            }
            if !is_link(&t)
                && std::fs::symlink_metadata(&t.path).is_ok()
                && file_identity(&t.path).is_none()
            {
                eprintln!(
                    "[delete] {} stays: which file it is cannot be told",
                    t.path.display()
                );
                report.failed += 1;
                kept.add(&t.path);
                continue;
            }
        }
        if kept.needs(&t.path) {
            eprintln!(
                "[delete] {} is the file another track plays: kept",
                t.path.display()
            );
            report.shared.push(t.id.clone());
            kept.add(&t.path);
            continue;
        }
        match trash(&t.path) {
            Ok(()) => report.deleted.push(t.id.clone()),
            Err(e) => {
                eprintln!("[delete] {} not moved to the Trash: {e}", t.path.display());
                report.failed += 1;
                report.in_use += usize::from(lj_platform::in_use::is(&e));
                kept.add(&t.path);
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
        if self.list.sel.is_empty() {
            return Task::none();
        }
        let songs = self.selected_songs();
        self.ask_delete(&songs)
    }

    /// The dialog's Delete: the files go to the Trash on a thread of their own.
    pub(super) fn confirm_delete(&mut self, ask: Ask) -> Task<Message> {
        let folders = self.library.folders().to_vec();
        let trash = until_the_end(&self.x.delete.trash, &self.deps.writing);
        let going: HashSet<&str> = ask.targets.iter().map(|t| t.id.as_str()).collect();
        let staying = self.paths_staying(&going);
        self.run_writing(
            move |_| {
                let mut kept = Kept::of(staying.iter().map(PathBuf::as_path));
                Arc::new(delete_files(&ask.targets, &folders, &mut kept, &trash))
            },
            |r| {
                (r.failed > 0 || !r.shared.is_empty())
                    .then(|| r.message())
                    .flatten()
            },
            |r| Message::X(X::Deleted(r)),
        )
    }

    /// The files of every track the library knows (hidden ones too), but those of `going`.
    pub(super) fn paths_staying(&self, going: &HashSet<&str>) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        self.x
            .scanned
            .iter()
            .chain(self.lib.core.iter())
            .filter(|t| !going.contains(t.id.0.as_str()))
            .filter(|t| seen.insert(t.id.0.as_str()))
            .map(|t| t.path.clone())
            .collect()
    }

    /// The files went (or some did): the queue lets them go, the library is read again, and the
    /// snackbar says how it went.
    pub(super) fn after_delete(&mut self, report: &Report) -> Task<Message> {
        let mut tasks = vec![self.let_files_go(report)];
        if let Some(text) = report.message() {
            tasks.push(self.tell_result(text));
        }
        Task::batch(tasks)
    }

    /// The tracks whose files went leave the queue, and the library is read again.
    pub(super) fn let_files_go(&mut self, report: &Report) -> Task<Message> {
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
        Task::batch(tasks)
    }
}

/// A link at `at` to the file `to`, for the tests of this window (`to` may be relative to `at`'s
/// folder).
#[cfg(test)]
pub(super) fn link_to_file(to: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).expect("a link to a file");
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(to, at).expect("a link to a file");
}

/// A link at `at` to the folder `to`, for the tests of this window.
#[cfg(test)]
pub(super) fn link_to_folder(to: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).expect("a link to a folder");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(to, at).expect("a link to a folder");
}

/// Whether a test may make links in `dir` (which exists). Windows lets only an administrator or a
/// computer in developer mode make them: a test that needs one is left out there, and said so.
/// Never on GitHub's machines, where the tests of links must run: there this fails instead.
#[cfg(test)]
pub(super) fn links_can_be_made(dir: &Path) -> bool {
    #[cfg(windows)]
    {
        // ERROR_PRIVILEGE_NOT_HELD.
        const NOT_ALLOWED: i32 = 1314;
        let probe = dir.join("latentjam-link-probe");
        match std::os::windows::fs::symlink_file(dir.join("nothing"), &probe) {
            Ok(()) => {
                let _ = std::fs::remove_file(&probe);
                true
            }
            Err(e)
                if e.raw_os_error() == Some(NOT_ALLOWED)
                    && std::env::var_os("GITHUB_ACTIONS").is_none() =>
            {
                eprintln!("[test] this account may not make links: the test of links is left out");
                false
            }
            Err(e) => panic!("a link cannot be made in {}: {e}", dir.display()),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        true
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
            in_use: 0,
            shared: Vec::new(),
            unread: 0,
        };
        assert_eq!(r(0, 0).message(), None);
        assert_eq!(r(1, 0).message().as_deref(), Some(s::track_deleted()));
        assert_eq!(
            r(3, 0).message(),
            Some(fmt(tmpl::tracks_deleted(), &[&3usize]))
        );
        assert!(r(3, 0).message().is_some_and(|m| m.contains('3')));
        assert_eq!(r(0, 1).message().as_deref(), Some(failed_words()));
        let summary =
            |d: usize, f: usize| fmt(tmpl::track_delete_summary(), &[&d, &0usize, &f, &0usize]);
        assert_eq!(r(2, 1).message(), Some(summary(2, 1)));
        assert_eq!(r(0, 2).message(), Some(summary(0, 2)));
    }

    #[test]
    fn a_file_another_program_uses_is_said_to_be_in_use() {
        let root = std::env::temp_dir().join(format!("lj-delete-in-use-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let target = |name: &str| {
            let path = root.join(name);
            std::fs::write(&path, name).unwrap();
            Target {
                id: name.to_string(),
                path,
            }
        };
        let (held, refused, free) = (target("held"), target("refused"), target("free"));
        let trash: Trash = Arc::new(|p: &Path| match p.file_name().and_then(|n| n.to_str()) {
            Some("held") => Err(lj_platform::in_use::error("held".into())),
            Some("refused") => Err(io::Error::other("no bin")),
            _ => Ok(()),
        });
        let folders = [root.clone()];
        let run = |t: &[&Target]| {
            let t: Vec<Target> = t.iter().map(|t| (*t).clone()).collect();
            delete_files(&t, &folders, &mut Kept::default(), &trash)
        };
        assert_eq!(run(&[&held]).message().as_deref(), Some(s::file_in_use()));
        assert_eq!(run(&[&refused]).message().as_deref(), Some(failed_words()));
        // Several: the summary, then how many of those that stayed are in use.
        let report = run(&[&free, &refused, &held]);
        assert_eq!(
            (report.deleted.len(), report.failed, report.in_use),
            (1, 2, 1)
        );
        assert_eq!(
            report.message(),
            Some(format!(
                "{} {}",
                fmt(
                    tmpl::track_delete_summary(),
                    &[&1usize, &0usize, &2usize, &0usize]
                ),
                fmt(tmpl::delete_in_use(), &[&1usize])
            ))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_a_kept_track_plays_through_a_link_or_another_name_stays_and_a_link_alone_goes() {
        let root = std::env::temp_dir().join(format!("lj-delete-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let music = root.join("music");
        for sub in ["a", "b", "c", "trash"] {
            std::fs::create_dir_all(music.join(sub)).unwrap();
        }
        if !links_can_be_made(&root) {
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        let real = music.join("b").join("x.mp3");
        std::fs::write(&real, "the sound").unwrap();
        let link = music.join("a").join("x.mp3");
        link_to_file(&real, &link);
        // A link to the link, relative.
        let chain = music.join("c").join("x.mp3");
        link_to_file(&Path::new("..").join("a").join("x.mp3"), &chain);
        let hard = music.join("c").join("hard.mp3");
        std::fs::hard_link(&real, &hard).unwrap();
        let other = music.join("c").join("other.mp3");
        std::fs::write(&other, "another sound").unwrap();

        // The link kept: the file it points at is needed, through either spelling.
        let mut kept = Kept::of([link.as_path()]);
        assert!(kept.needs(&real));
        assert!(kept.needs(&music.join("a").join("..").join("b").join("x.mp3")));
        assert!(!kept.needs(&other));
        // The file kept: a link to it may go, as only the link goes.
        assert!(!Kept::of([real.as_path()]).needs(&link));
        // A link to the link kept: the link in the middle is needed, and the file.
        let mut kept = Kept::of([chain.as_path()]);
        assert!(kept.needs(&link) && kept.needs(&real));
        // Another name of the same file (a hard link) counts as the same file.
        assert!(Kept::of([hard.as_path()]).needs(&real));
        assert!(!Kept::of([] as [&Path; 0]).needs(&real));

        // The duplicates' case: the link kept, the real file asked to go; and the reverse.
        let bin = music.join("trash");
        let trash: Trash = Arc::new(move |p: &Path| std::fs::rename(p, bin.join("went")));
        let target = |p: &Path| Target {
            id: p.to_string_lossy().into_owned(),
            path: p.to_path_buf(),
        };
        let folders = [music.clone()];
        let report = delete_files(
            &[target(&real)],
            &folders,
            &mut Kept::of([link.as_path()]),
            &trash,
        );
        assert_eq!(report.shared, vec![real.to_string_lossy().into_owned()]);
        assert!(report.deleted.is_empty() && report.failed == 0);
        assert_eq!(
            std::fs::read(&link).unwrap(),
            b"the sound",
            "the kept link still plays"
        );
        assert_eq!(
            report.message(),
            Some(fmt(tmpl::delete_kept_same(), &[&1usize]))
        );
        let report = delete_files(
            &[target(&link)],
            &folders,
            &mut Kept::of([real.as_path()]),
            &trash,
        );
        assert_eq!(report.deleted.len(), 1);
        assert!(std::fs::symlink_metadata(&link).is_err(), "the link went");
        assert_eq!(
            std::fs::read(&real).unwrap(),
            b"the sound",
            "the file stayed"
        );
        assert!(std::fs::symlink_metadata(music.join("trash").join("went"))
            .unwrap()
            .file_type()
            .is_symlink());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A drive that gives every file and folder one number, zero or not: two copies of the same
    /// name, size and date in two folders are two files; the kept file itself, however spelled,
    /// and a file of several names stay.
    #[test]
    fn on_a_drive_that_does_not_number_its_files_two_places_are_two_files() {
        let root = std::env::temp_dir().join(format!("lj-delete-numbers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["a", "b", "c"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        let [kept_file, copy, other] = ["a", "b", "c"].map(|sub| root.join(sub).join("x.mp3"));
        let date = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for p in [&kept_file, &copy, &other] {
            std::fs::write(p, "the sound").unwrap();
            let file = std::fs::File::options().write(true).open(p).unwrap();
            file.set_modified(date).unwrap();
        }
        let all: [fn(&Path) -> Option<FileId>; 2] = [
            |_| {
                Some(FileId {
                    id: (5, 0),
                    links: 1,
                })
            },
            |_| {
                Some(FileId {
                    id: (5, 7),
                    links: 1,
                })
            },
        ];
        for identify in all {
            let mut kept = Kept {
                identify: Identify(identify),
                ..Kept::default()
            };
            kept.add(&other);
            kept.add(&kept_file);
            assert!(!kept.needs(&copy), "a file of its own goes");
            assert!(kept.needs(&kept_file) && kept.needs(&other));
            assert!(kept.needs(&root.join("b").join("..").join("a").join("x.mp3")));
        }
        let mut kept = Kept {
            identify: Identify(|_| {
                Some(FileId {
                    id: (5, 0),
                    links: 2,
                })
            }),
            ..Kept::default()
        };
        kept.add(&kept_file);
        assert!(kept.needs(&copy), "it may be another name of a kept file");
        // The system's own numbers: two files, too.
        assert!(!Kept::of([kept_file.as_path()]).needs(&copy));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_outside_the_folders_or_behind_a_link_out_of_them_is_refused() {
        let root = std::env::temp_dir().join(format!("lj-delete-inside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let music = root.join("music");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir_all(music.join("a")).unwrap();
        std::fs::create_dir_all(&elsewhere).unwrap();
        if !links_can_be_made(&root) {
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        link_to_folder(&elsewhere, &music.join("link"));
        let folders = [music.clone()];
        assert!(inside_folders(&music.join("a").join("x.mp3"), &folders));
        assert!(!inside_folders(&elsewhere.join("x.mp3"), &folders));
        assert!(!inside_folders(&music.join("link").join("x.mp3"), &folders));
        let around = music.join("a").join("..").join("..");
        assert!(!inside_folders(
            &around.join("elsewhere").join("x.mp3"),
            &folders
        ));
        assert!(!inside_folders(Path::new("/"), &folders));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_track_is_named_inside_a_folder_without_the_disk_being_asked() {
        // No such folder: a drive that is gone.
        let music = std::env::temp_dir()
            .join("latentjam-no-such-drive")
            .join("Music");
        let folders = [music.clone()];
        let named = |p: &Path| named_inside(&lj_core::track_key(p).0, &folders);
        assert!(named(&music.join("x.mp3")) && named(&music.join("a").join("x.mp3")));
        assert!(!named(&music.with_file_name("Music 2").join("x.mp3")));
        assert!(!named(&music.with_file_name("x.mp3")) && !named(&music));
        assert!(!named_inside(
            &lj_core::track_key(&music.join("x.mp3")).0,
            &[]
        ));
    }
}
