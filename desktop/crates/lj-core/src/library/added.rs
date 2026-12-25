// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! When each song joined the library: the "Date added" of the lists, For You and "Recently
//! added". Kept in the data folder, since no file system says it.
//!
//! A song keeps its date for as long as it is known. A file seen for the first time takes, in
//! this order:
//! 1. the date the scan's cache has for it (this file lost or damaged; before this file existed,
//!    the file's own date, which every list showed then);
//! 2. the date of a song that is not where it was and is the same file: the same size and time
//!    of change (renamed or moved), or the same name and size (moved by a copy);
//! 3. the time of the scan, in a folder that an earlier scan has seen songs in, less the folders
//!    in it that no scan could read yet;
//! 4. else the file's own date: in the first scan of a folder all its songs are new at once, and
//!    one date for all would say nothing and fill "Recently added" with an old collection.
//!
//! A song whose place the scan could not see (a drive unplugged, a folder off the list) stays
//! known. One that is gone stays for [`KEEP_GONE_MS`], in case it comes back from the trash.

use std::collections::{HashMap, HashSet};
use std::io::{BufWriter, Write};
use std::path::{Path, MAIN_SEPARATOR};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::atomic_file;
use crate::reach::ScanReach;

pub(super) const FILE: &str = "songs-added-v1.json";
const VERSION: u32 = 1;

/// 30 days: after that long macOS, GNOME and Windows' Storage Sense empty their trash, when they
/// are told to do it by themselves.
const KEEP_GONE_MS: i64 = 30 * 24 * 3600 * 1000;

/// Two scans may end at the same time (a folder added while one runs): each reads the file and
/// writes it with nothing in between.
static TURN: Mutex<()> = Mutex::new(());

/// A file of the scan, or of its cache.
pub(super) struct Seen {
    /// Its [`crate::track_key`].
    pub key: String,
    pub size: u64,
    pub mtime_ms: i64,
    /// The date the scan's cache has for it.
    pub cached: Option<i64>,
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    /// The folders ([`crate::reach::dir_prefix`]) that songs were seen in.
    folders: Vec<String>,
    /// Folders in them that no scan could read whole yet: their songs were there before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    unread: Vec<String>,
    songs: Vec<Song>,
}

#[derive(Serialize, Deserialize)]
struct Song {
    path: String,
    size: u64,
    mtime: i64,
    added: i64,
    /// When a scan first saw that it is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gone: Option<i64>,
}

/// The dates of the files `found`, in their order. `away` are the cache's songs that the scan did
/// not find and does not vouch are gone. The file in `data` is written only when it changes.
pub(super) fn dates(
    data: &Path,
    found: &[Seen],
    away: Vec<Seen>,
    reach: &ScanReach,
    now_ms: i64,
) -> Vec<i64> {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    let path = data.join(FILE);
    let (mut file, may_write) = load(&path);
    let mut changed = false;

    let mut at: HashMap<String, usize> = HashMap::with_capacity(file.songs.len());
    for (i, s) in file.songs.iter().enumerate() {
        at.insert(s.path.clone(), i);
    }
    for s in away {
        if let (false, Some(added)) = (at.contains_key(&s.key), s.cached) {
            at.insert(s.key.clone(), file.songs.len());
            file.songs.push(Song {
                path: s.key,
                size: s.size,
                mtime: s.mtime_ms,
                added,
                gone: None,
            });
            changed = true;
        }
    }

    // Who is here, and who is new.
    let mut here = vec![false; file.songs.len()];
    let mut dates = vec![0; found.len()];
    let mut new = Vec::new();
    for (n, f) in found.iter().enumerate() {
        match at.get(&f.key) {
            Some(&i) => {
                here[i] = true;
                let s = &mut file.songs[i];
                dates[n] = s.added;
                if (s.size, s.mtime, s.gone) != (f.size, f.mtime_ms, None) {
                    (s.size, s.mtime, s.gone) = (f.size, f.mtime_ms, None);
                    changed = true;
                }
            }
            None => new.push(n),
        }
    }
    drop(at);
    for (s, here) in file.songs.iter_mut().zip(&here) {
        if !here && s.gone.is_none() && reach.vouches_gone(&s.path) {
            s.gone = Some(now_ms);
            changed = true;
        }
    }

    let mut taken = HashSet::new();
    if !new.is_empty() {
        let moved = Moved::new(&file.songs, &here);
        let mut songs = Vec::with_capacity(new.len());
        for &n in &new {
            let f = &found[n];
            let added = f.cached.unwrap_or_else(|| {
                if let Some(i) = moved.find(&file.songs, f, &taken) {
                    // A song only away may come back: it stays known too.
                    if file.songs[i].gone.is_some() {
                        taken.insert(i);
                    }
                    file.songs[i].added
                } else if under(&f.key, &file.folders) && !under(&f.key, &file.unread) {
                    now_ms
                } else {
                    f.mtime_ms
                }
            });
            dates[n] = added;
            songs.push(Song {
                path: f.key.clone(),
                size: f.size,
                mtime: f.mtime_ms,
                added,
                gone: None,
            });
        }
        file.songs.extend(songs);
        changed = true;
    }
    let unseen = reach.unseen_dirs();
    let unseen_in = |dir: &str| -> Vec<String> {
        let inside = unseen.iter().filter(|u| u.starts_with(dir));
        inside.cloned().collect()
    };
    let mut unread = Vec::new();
    for dir in &file.unread {
        if !under(dir, reach.roots()) || under(dir, unseen) {
            unread.push(dir.clone());
        } else {
            unread.extend(unseen_in(dir));
        }
    }
    for dir in reach.roots() {
        if !file.folders.contains(dir) && found.iter().any(|f| f.key.starts_with(dir.as_str())) {
            file.folders.push(dir.clone());
            unread.extend(unseen_in(dir));
            changed = true;
        }
    }
    unread.sort_unstable();
    unread.dedup();
    if unread != file.unread {
        file.unread = unread;
        changed = true;
    }
    let before = file.songs.len();
    let mut i = 0;
    file.songs.retain(|s| {
        i += 1;
        !taken.contains(&(i - 1)) && s.gone.is_none_or(|g| now_ms - g < KEEP_GONE_MS)
    });
    changed |= file.songs.len() != before;

    if changed && may_write {
        let written = atomic_file::write_with(&path, |f| {
            let mut w = BufWriter::new(f);
            serde_json::to_writer(&mut w, &file)?;
            w.flush()
        });
        if let Err(e) = written {
            eprintln!("[library] the dates songs were added are not saved: {e}");
        }
    }
    dates
}

/// Whether `key` is in one of the folders `dirs` (key prefixes).
fn under(key: &str, dirs: &[String]) -> bool {
    dirs.iter().any(|d| key.starts_with(d.as_str()))
}

/// The songs not where they were, by what a renamed or copied file keeps.
struct Moved<'a> {
    by_time: HashMap<(u64, i64), Vec<usize>>,
    by_name: HashMap<(&'a str, u64), Vec<usize>>,
}

impl<'a> Moved<'a> {
    fn new(songs: &'a [Song], here: &[bool]) -> Moved<'a> {
        let mut m = Moved {
            by_time: HashMap::new(),
            by_name: HashMap::new(),
        };
        for (i, s) in songs.iter().enumerate() {
            // An empty file is like any other empty file.
            if !here[i] && s.size > 0 {
                m.by_time.entry((s.size, s.mtime)).or_default().push(i);
                m.by_name
                    .entry((name(&s.path), s.size))
                    .or_default()
                    .push(i);
            }
        }
        m
    }

    fn find(&self, songs: &[Song], f: &Seen, taken: &HashSet<usize>) -> Option<usize> {
        let free = |i: &&usize| !taken.contains(*i);
        let same_time = self.by_time.get(&(f.size, f.mtime_ms));
        let same_time = || same_time.into_iter().flatten().filter(free);
        let named = |i: &&usize| name(&songs[**i].path) == name(&f.key);
        same_time()
            .find(named)
            .or_else(|| same_time().next())
            .or_else(|| {
                let same_name = self.by_name.get(&(name(&f.key), f.size));
                same_name.into_iter().flatten().find(free)
            })
            .copied()
    }
}

fn name(key: &str) -> &str {
    key.rsplit(MAIN_SEPARATOR).next().unwrap_or(key)
}

/// The file, and whether it may be written: not over one that cannot be read, cannot be kept
/// aside, or is a later version's.
fn load(path: &Path) -> (File, bool) {
    let none = File {
        version: VERSION,
        folders: Vec::new(),
        unread: Vec::new(),
        songs: Vec::new(),
    };
    let say = |e: &dyn std::fmt::Display| {
        eprintln!("[library] cannot read {}: {e}", path.display());
    };
    match atomic_file::read_stored(path) {
        atomic_file::Stored::Missing => (none, true),
        atomic_file::Stored::Unreadable(e) => {
            say(&e);
            (none, false)
        }
        atomic_file::Stored::Read(bytes) => match serde_json::from_slice::<File>(&bytes) {
            Ok(f) if f.version == VERSION => (f, true),
            Ok(f) => {
                say(&format!("version {} is not known", f.version));
                (none, false)
            }
            Err(e) => {
                say(&e);
                (none, atomic_file::keep_aside(path, "library").is_ok())
            }
        },
    }
}

#[cfg(test)]
#[path = "added_tests.rs"]
mod tests;
