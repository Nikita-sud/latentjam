// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What one library scan could see: the folders it walked and the places in them it could not
//! vouch for. A track the scan did not find is taken as deleted only when the scan saw where it
//! was; the analysis and the scan's own cache keep everything else.
//!
//! The rule: a track not found is gone when its path is under a folder the scan walked and no
//! folder on the way down to it (that folder included) is *away*. A folder is away when its
//! listing failed or was cut short, and when it listed nothing visible: an unmounted mount
//! point (Linux), a volume folder left behind by an unclean eject (macOS) and a share that
//! answers with nothing all look like that, and the scan cannot tell them from a folder emptied
//! on purpose. A file is away when it was listed but could not be looked at, or when its
//! contents are not on this disk (a cloud placeholder). So a file deleted among files that are
//! still there goes, and a folder deleted inside one that still lists something goes; a track
//! outside every walked folder (its folder was removed from the list, or the list was lost) is
//! not vouched for and is kept, as the phone keeps the analysis of a folder it no longer shows.
//!
//! A drive is the exception. Unmounted, its folder is taken away from where the system puts drives
//! (`/Volumes`, `/media`, `/run/media`, `/mnt`), and with one of those listed that is no deletion:
//! of a folder there on the way to a drive, or a drive's own, only what the scan walked counts.
//!
//! What the window says of a listed folder follows why its tracks were kept: one that could not
//! be read (all of it, or a folder or file in it) is *away*; one that was read whole but showed
//! nothing where known tracks were (emptied, or a mount point left empty) is *emptied*: it can
//! be read, and saying otherwise would be wrong. Both keep their tracks the same way.

use std::path::{Path, PathBuf, MAIN_SEPARATOR};

use serde::{Deserialize, Serialize};

use crate::pathcodec;

/// What a scan vouches for; see the module notes. The default vouches for nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanReach {
    /// Every path is vouched for: a library given whole (tests, stand libraries).
    #[serde(default)]
    whole: bool,
    /// Key prefixes (ending in a separator) of the folders walked.
    #[serde(default)]
    roots: Vec<String>,
    /// The walked folders as the list has them, beside `roots`.
    #[serde(skip)]
    root_dirs: Vec<PathBuf>,
    /// Key prefixes of folders that are away, sorted.
    #[serde(default)]
    away_dirs: Vec<String>,
    /// Keys of files that are away, sorted.
    #[serde(default)]
    away_files: Vec<String>,
    /// Key prefixes of the folders walked where the system puts drives, the drives' own among
    /// them, sorted.
    #[serde(default)]
    drives: Vec<String>,
    /// Those of them that hold a file system of their own, sorted: what is under one is on it.
    #[serde(default)]
    mounts: Vec<String>,
    /// Key prefixes of the away folders whose listing failed or was cut short (or that could not
    /// be looked at), sorted: `away_dirs` less the ones that only listed nothing.
    #[serde(skip)]
    unseen_dirs: Vec<String>,
    /// The listed folders with known tracks away under them (or that could not be read at all),
    /// as the list has them: what the window tells the listener about.
    #[serde(skip)]
    away_folders: Vec<PathBuf>,
    /// The listed folders, none of them away, with known tracks kept only because a folder in
    /// them (or the folder itself) was read and showed nothing.
    #[serde(skip)]
    emptied_folders: Vec<PathBuf>,
}

/// How many leading names of `path` lead to the folder of a drive, where the system puts them
/// (as `volume_depth` of the playlists' paths).
fn names_to_drive(path: &str) -> usize {
    if cfg!(windows) {
        return 0;
    }
    let mut names = path.split(MAIN_SEPARATOR).skip(1);
    let (first, second) = (names.next(), names.next());
    if cfg!(target_os = "macos") {
        return if first == Some("Volumes") { 2 } else { 0 };
    }
    match (first, second) {
        (Some("media"), _) => 3,
        (Some("run"), Some("media")) => 4,
        (Some("mnt"), _) => 2,
        _ => 0,
    }
}

/// Whether `dir` is where another file system begins than the one of the folder it is in.
#[cfg(unix)]
fn is_mount(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    begins_file_system(
        dir,
        |path| std::fs::metadata(path).ok().map(|m| m.dev()),
        |path| path.canonicalize().ok(),
    )
}

#[cfg(not(unix))]
fn is_mount(_: &Path) -> bool {
    false
}

/// [`is_mount`], told each folder's `device` and where it `leads`.
#[cfg(unix)]
fn begins_file_system(
    dir: &Path,
    device: impl Fn(&Path) -> Option<u64>,
    leads: impl Fn(&Path) -> Option<PathBuf>,
) -> bool {
    // The system's own folders may be links (`/media` to `/run/media`), and lead to another file
    // system with no drive beginning there.
    let real = if dir.components().count() == 2 {
        leads(dir)
    } else {
        None
    };
    let dir = real.as_deref().unwrap_or(dir);
    // A folder that cannot be looked at (its drive just went) tells nothing.
    let above = dir.parent().and_then(&device);
    device(dir)
        .zip(above)
        .is_some_and(|(own, above)| own != above)
}

/// The key prefix every path under `dir` starts with: its key and a separator.
pub fn dir_prefix(dir: &Path) -> String {
    // The key of a child with a one-letter name, less that letter: the separator the OS's key
    // writes, and no doubled one when `dir` already ends in one (a drive or `/`).
    let mut k = pathcodec::key(&dir.join("x"));
    k.pop();
    k
}

impl ScanReach {
    /// A reach that vouches for every path: the list given is the whole library.
    pub fn everywhere() -> ScanReach {
        ScanReach {
            whole: true,
            ..ScanReach::default()
        }
    }

    /// A reach that vouches for nothing: no track not listed is taken as gone.
    pub fn nowhere() -> ScanReach {
        ScanReach::default()
    }

    /// Whether the track keyed `id`, not found by the scan, is gone: see the module notes.
    pub fn vouches_gone(&self, id: &str) -> bool {
        if self.whole {
            return true;
        }
        if !self.roots.iter().any(|r| id.starts_with(r.as_str())) {
            return false;
        }
        if self
            .away_files
            .binary_search_by(|k| k.as_str().cmp(id))
            .is_ok()
        {
            return false;
        }
        let away = id
            .char_indices()
            .filter(|&(_, c)| c == MAIN_SEPARATOR)
            .any(|(i, _)| {
                let prefix = &id[..=i];
                self.away_dirs
                    .binary_search_by(|k| k.as_str().cmp(prefix))
                    .is_ok()
            });
        !away && !self.drive_away(id)
    }

    /// Whether `id` is on a drive that is not there: a folder on the way down to it, under a
    /// walked one and no deeper than a drive's own, was not seen.
    fn drive_away(&self, id: &str) -> bool {
        let depth = names_to_drive(id);
        if depth == 0 {
            return false;
        }
        let above = (self.roots.iter())
            .filter(|r| id.starts_with(r.as_str()))
            .map(|r| r.len())
            .min();
        let Some(above) = above else {
            return false;
        };
        let among =
            |list: &[String], dir: &str| list.binary_search_by(|k| k.as_str().cmp(dir)).is_ok();
        // The first separator is the one before the first name.
        let dirs = id
            .char_indices()
            .filter(|&(_, c)| c == MAIN_SEPARATOR)
            .take(depth + 1)
            .map(|(i, _)| &id[..=i]);
        for dir in dirs {
            if dir.len() > above && !among(&self.drives, dir) {
                return true;
            }
            // Its drive is there, higher up than most (`/media/nas`).
            if among(&self.mounts, dir) {
                return false;
            }
        }
        false
    }

    /// The listed folders the listener should hear are away: known tracks under them were kept
    /// because the scan could not see them, or the folder itself could not be read.
    pub fn away_folders(&self) -> &[PathBuf] {
        &self.away_folders
    }

    /// The key prefixes of the folders walked.
    pub(crate) fn roots(&self) -> &[String] {
        &self.roots
    }

    /// The key prefixes of the folders whose listing failed or was cut short.
    pub(crate) fn unseen_dirs(&self) -> &[String] {
        &self.unseen_dirs
    }

    /// Whether the scan passed over something it could not look at: a folder not listed whole, a
    /// music file whose contents are not on this disk (a cloud placeholder) or that a link leads
    /// to in vain. A library without songs is then not known to have none.
    pub fn passed_over(&self) -> bool {
        !self.unseen_dirs.is_empty() || !self.away_files.is_empty()
    }

    /// The listed folders that could be read but showed nothing where known tracks were (an
    /// emptied folder, a mount point left empty): their tracks are kept as an away folder's are,
    /// but nothing of them is unreadable. Never one of [`ScanReach::away_folders`].
    pub fn emptied_folders(&self) -> &[PathBuf] {
        &self.emptied_folders
    }
}

/// `true`: the list given is the whole library ([`ScanReach::everywhere`]); `false`: it vouches
/// for nothing ([`ScanReach::nowhere`]). For libraries not made by a scan (tests, stand
/// libraries).
impl From<bool> for ScanReach {
    fn from(whole: bool) -> ScanReach {
        if whole {
            ScanReach::everywhere()
        } else {
            ScanReach::nowhere()
        }
    }
}

/// Collects a scan's reach while it walks.
#[derive(Default)]
pub(crate) struct ReachBuilder {
    roots: Vec<(PathBuf, String)>,
    away_dirs: Vec<String>,
    /// Folders read whole that showed nothing (away too, for what is kept).
    empty_dirs: Vec<String>,
    away_files: Vec<String>,
    /// Folders walked where drives are.
    drives: Vec<String>,
    /// Those with a file system of their own.
    mounts: Vec<String>,
    /// Roots whose own listing failed.
    unreadable_roots: Vec<PathBuf>,
}

impl ReachBuilder {
    pub(crate) fn root(&mut self, dir: &Path) {
        self.roots.push((dir.to_path_buf(), dir_prefix(dir)));
    }

    /// A folder that is there and is being walked.
    pub(crate) fn walked(&mut self, dir: &Path) {
        // Few folders are so high up; the rest need no key made.
        if !cfg!(windows) && dir.components().count() <= 5 {
            let prefix = dir_prefix(dir);
            if names_to_drive(&prefix) > 0 {
                self.walked_near_drives(prefix, is_mount(dir));
            }
        }
    }

    fn walked_near_drives(&mut self, prefix: String, mount: bool) {
        if mount {
            self.mounts.push(prefix.clone());
        }
        self.drives.push(prefix);
    }

    pub(crate) fn away_dir(&mut self, dir: &Path) {
        self.away_dirs.push(dir_prefix(dir));
    }

    /// A folder read whole that showed nothing: away for what is kept, but readable.
    pub(crate) fn empty_dir(&mut self, dir: &Path) {
        self.empty_dirs.push(dir_prefix(dir));
    }

    pub(crate) fn away_file(&mut self, file: &Path) {
        self.away_files.push(pathcodec::key(file));
    }

    pub(crate) fn unreadable_root(&mut self, dir: &Path) {
        if !self.unreadable_roots.iter().any(|d| d == dir) {
            self.unreadable_roots.push(dir.to_path_buf());
        }
    }

    /// The reach, its away folders the roots that could not be read; [`ScanReach::keep`] adds
    /// the others.
    pub(crate) fn finish(mut self) -> ScanReach {
        self.away_dirs.sort_unstable();
        self.away_dirs.dedup();
        let unseen_dirs = self.away_dirs.clone();
        self.away_dirs.append(&mut self.empty_dirs);
        self.away_dirs.sort_unstable();
        self.away_dirs.dedup();
        self.away_files.sort_unstable();
        self.away_files.dedup();
        self.drives.sort_unstable();
        self.drives.dedup();
        self.mounts.sort_unstable();
        self.mounts.dedup();
        let (root_dirs, roots) = self.roots.into_iter().unzip();
        ScanReach {
            whole: false,
            roots,
            root_dirs,
            away_dirs: self.away_dirs,
            away_files: self.away_files,
            drives: self.drives,
            mounts: self.mounts,
            unseen_dirs,
            away_folders: self.unreadable_roots,
            emptied_folders: Vec::new(),
        }
    }
}

impl ScanReach {
    /// Notes a track known from an earlier scan, not found by this one and kept: the listed
    /// folders it is under are away, or emptied when every folder on the way down to it could be
    /// read and only showed nothing. Not for a file that was listed but only not looked at (a
    /// cloud placeholder): its folder could be read, and saying otherwise would be wrong.
    pub(crate) fn keep(&mut self, id: &str) {
        if self
            .away_files
            .binary_search_by(|k| k.as_str().cmp(id))
            .is_ok()
        {
            return;
        }
        let unseen = id
            .char_indices()
            .filter(|&(_, c)| c == MAIN_SEPARATOR)
            .any(|(i, _)| {
                self.unseen_dirs
                    .binary_search_by(|k| k.as_str().cmp(&id[..=i]))
                    .is_ok()
            })
            || self.drive_away(id);
        for (dir, prefix) in self.root_dirs.iter().zip(&self.roots) {
            if !id.starts_with(prefix.as_str()) || self.away_folders.contains(dir) {
                continue;
            }
            if unseen {
                // Away wins: something in it could not be read.
                self.emptied_folders.retain(|d| d != dir);
                self.away_folders.push(dir.clone());
            } else if !self.emptied_folders.contains(dir) {
                self.emptied_folders.push(dir.clone());
            }
        }
    }
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    /// `/media` that is a link to `/run/media` lies in another file system than `/`, and still
    /// no drive begins there.
    #[test]
    fn a_link_to_where_drives_are_is_no_drive() {
        let device = |path: &Path| match path.to_str().unwrap() {
            "/" => Some(1),
            "/media" | "/run" | "/run/media" | "/media/me" => Some(2),
            "/mnt" | "/media/me/one" => Some(3),
            _ => None,
        };
        let leads = |path: &Path| match path.to_str().unwrap() {
            "/media" => Some(PathBuf::from("/run/media")),
            _ => Some(path.to_owned()),
        };
        let mount = |path: &str| begins_file_system(Path::new(path), device, leads);
        assert!(!mount("/media"));
        assert!(!mount("/media/me"));
        assert!(mount("/media/me/one"));
        assert!(mount("/mnt"));
        // As the folders of this computer are.
        assert!(!is_mount(Path::new("/")));
        assert!(!is_mount(
            &std::env::temp_dir().join("no such folder/at all")
        ));
        assert!(!is_mount(&std::env::temp_dir().join("no such folder")));
    }

    /// With the folder above the drives in the list, a drive taken out leaves no folder behind:
    /// its songs are away, not deleted.
    #[test]
    fn a_drive_whose_folder_went_with_it_is_away() {
        #[cfg(target_os = "macos")]
        let places = [("/Volumes", "/Volumes/One", "/Volumes/Two")];
        #[cfg(not(target_os = "macos"))]
        let places = [
            ("/run/media/me", "/run/media/me/one", "/run/media/me/two"),
            ("/media", "/media/me/one", "/media/me/two"),
            ("/mnt", "/mnt/one", "/mnt/two"),
        ];
        let id = |path: String| pathcodec::key(Path::new(&path));
        for (root, here, gone) in places {
            // As [`ReachBuilder::walked`], whatever is mounted on this computer.
            let walked = |b: &mut ReachBuilder, dir: &Path| {
                b.walked_near_drives(dir_prefix(dir), dir == Path::new(here));
            };
            let mut b = ReachBuilder::default();
            b.root(Path::new(root));
            for dir in Path::new(here).ancestors() {
                if dir.starts_with(root) {
                    walked(&mut b, dir);
                }
            }
            walked(&mut b, &Path::new(here).join("Album"));
            let mut r = b.finish();
            let away = id(format!("{gone}/Album/a.mp3"));
            assert!(!r.vouches_gone(&away), "{root}");
            assert!(!r.vouches_gone(&id(format!("{gone}/a.mp3"))), "{root}");
            // On the drive that is there, a deleted file or folder is one.
            assert!(r.vouches_gone(&id(format!("{here}/a.mp3"))), "{root}");
            assert!(r.vouches_gone(&id(format!("{here}/Other/a.mp3"))), "{root}");
            r.keep(&away);
            assert_eq!(r.away_folders(), [PathBuf::from(root)]);
            assert!(r.emptied_folders().is_empty());
            // The drive itself in the list: found by its own folder, as ever.
            let mut b = ReachBuilder::default();
            b.root(Path::new(here));
            walked(&mut b, Path::new(here));
            assert!(b.finish().vouches_gone(&id(format!("{here}/Other/a.mp3"))));
        }
        // A share mounted higher than drives are: a folder deleted on it was deleted.
        #[cfg(target_os = "linux")]
        for (root, mount) in [
            ("/media/nas", true),
            ("/media", true),
            ("/media/nas", false),
        ] {
            let mut b = ReachBuilder::default();
            b.root(Path::new(root));
            b.walked_near_drives(dir_prefix(Path::new("/media")), false);
            b.walked_near_drives(dir_prefix(Path::new("/media/nas")), mount);
            let r = b.finish();
            assert_eq!(r.vouches_gone(&id("/media/nas/Album/a.mp3".into())), mount);
            // Another one that is not mounted now, its folder gone or never listed.
            assert!(!r.vouches_gone(&id("/media/other/Album/a.mp3".into())) || root != "/media");
        }
        // Elsewhere a folder that is gone was deleted.
        let mut b = ReachBuilder::default();
        b.root(Path::new("/home/me/Music"));
        b.walked(Path::new("/home/me/Music"));
        let r = b.finish();
        assert!(r.vouches_gone(&id("/home/me/Music/Album/a.mp3".into())));
    }
}
