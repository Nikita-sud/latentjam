// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! "Remove from LatentJam": tracks the listener hid. Their files stay where they are; the library
//! leaves them out until they are shown again. The phones keep the same file
//! (`MusicLibrary.android.kt` / `.ios.kt`, `hidden_tracks.txt`): plain track ids, one a line,
//! sorted (Kotlin's `sorted()`, UTF-16 order), joined with `\n` and no final newline, replaced
//! whole; blank lines are ignored on reading. A line break inside an id is written escaped
//! ([`pathcodec::to_line`]).

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use lj_core::pathcodec;

use crate::kt::compare_utf16;

pub const HIDDEN_TRACKS_FILE_NAME: &str = "hidden_tracks.txt";

/// The file and its rule.
#[derive(Clone, Debug)]
pub struct HiddenTracks {
    path: PathBuf,
}

/// The phone's text for a set of ids.
pub fn encode(ids: &BTreeSet<String>) -> String {
    let mut v: Vec<&String> = ids.iter().filter(|s| !s.trim().is_empty()).collect();
    v.sort_by(|a, b| compare_utf16(a, b));
    let lines: Vec<_> = v.iter().map(|s| pathcodec::to_line(s)).collect();
    lines.join("\n")
}

/// The ids in a file's text.
pub fn decode(text: &str) -> BTreeSet<String> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| pathcodec::from_line(l).into_owned())
        .collect()
}

impl HiddenTracks {
    pub fn new(path: impl Into<PathBuf>) -> HiddenTracks {
        HiddenTracks { path: path.into() }
    }

    pub fn in_dir(dir: &Path) -> HiddenTracks {
        HiddenTracks::new(dir.join(HIDDEN_TRACKS_FILE_NAME))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The hidden ids; a missing file is none.
    pub fn load(&self) -> io::Result<BTreeSet<String>> {
        match std::fs::read(&self.path) {
            // As the other lists: bytes that are not text spoil their own line, not the file.
            Ok(bytes) => Ok(decode(&String::from_utf8_lossy(&bytes))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeSet::new()),
            Err(e) => Err(e),
        }
    }

    fn save(&self, ids: &BTreeSet<String>) -> io::Result<()> {
        lj_core::atomic_file::write(&self.path, encode(ids).as_bytes())
    }

    /// Hides `ids`; returns the whole set as written.
    pub fn hide(&self, ids: &[String]) -> io::Result<BTreeSet<String>> {
        let mut all = self.load()?;
        let before = all.len();
        all.extend(ids.iter().filter(|s| !s.trim().is_empty()).cloned());
        if all.len() != before {
            self.save(&all)?;
        }
        Ok(all)
    }

    /// Shows `ids` again; returns the whole set as written.
    pub fn unhide(&self, ids: &[String]) -> io::Result<BTreeSet<String>> {
        let mut all = self.load()?;
        let before = all.len();
        for id in ids {
            all.remove(id);
        }
        if all.len() != before {
            self.save(&all)?;
        }
        Ok(all)
    }

    /// Shows every hidden track again.
    pub fn unhide_all(&self) -> io::Result<()> {
        self.save(&BTreeSet::new())
    }
}
