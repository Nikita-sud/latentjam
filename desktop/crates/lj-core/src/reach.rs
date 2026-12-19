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
    /// The listed folders with known tracks away under them (or that could not be read at all),
    /// as the list has them: what the window tells the listener about.
    #[serde(skip)]
    away_folders: Vec<PathBuf>,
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
        !id.char_indices()
            .filter(|&(_, c)| c == MAIN_SEPARATOR)
            .any(|(i, _)| {
                let prefix = &id[..=i];
                self.away_dirs
                    .binary_search_by(|k| k.as_str().cmp(prefix))
                    .is_ok()
            })
    }

    /// The listed folders the listener should hear are away: known tracks under them were kept
    /// because the scan could not see them, or the folder itself could not be read.
    pub fn away_folders(&self) -> &[PathBuf] {
        &self.away_folders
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
    away_files: Vec<String>,
    /// Roots whose own listing failed.
    unreadable_roots: Vec<PathBuf>,
}

impl ReachBuilder {
    pub(crate) fn root(&mut self, dir: &Path) {
        self.roots.push((dir.to_path_buf(), dir_prefix(dir)));
    }

    pub(crate) fn away_dir(&mut self, dir: &Path) {
        self.away_dirs.push(dir_prefix(dir));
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
        self.away_files.sort_unstable();
        self.away_files.dedup();
        let (root_dirs, roots) = self.roots.into_iter().unzip();
        ScanReach {
            whole: false,
            roots,
            root_dirs,
            away_dirs: self.away_dirs,
            away_files: self.away_files,
            away_folders: self.unreadable_roots,
        }
    }
}

impl ScanReach {
    /// Notes a track known from an earlier scan, not found by this one and kept: the listed
    /// folders it is under are away. Not for a file that was listed but only not looked at (a
    /// cloud placeholder): its folder could be read, and saying otherwise would be wrong.
    pub(crate) fn keep(&mut self, id: &str) {
        if self
            .away_files
            .binary_search_by(|k| k.as_str().cmp(id))
            .is_ok()
        {
            return;
        }
        for (dir, prefix) in self.root_dirs.iter().zip(&self.roots) {
            if id.starts_with(prefix.as_str()) && !self.away_folders.contains(dir) {
                self.away_folders.push(dir.clone());
            }
        }
    }
}
