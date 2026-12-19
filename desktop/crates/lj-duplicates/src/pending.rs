// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The record of a merge under way (the desktop's own): which copies go into which kept track,
//! written before a merge changes its first store and taken away after its last. A merge the
//! program did not see to its end (stopped, the machine went down, a store that could not be
//! written) leaves it, and the next start finishes the merge from it: every step of a merge finds
//! for itself what is left to do (a list that no longer names a copy is not written, a log that
//! holds no listen of one is not rewritten, a copy hidden already is not hidden again), so
//! running the whole merge again over what is there is the finish, and running it twice changes
//! nothing. Which stores were done is read from the stores themselves, not from marks here: a
//! mark would be wrong for a merge left in the middle while the program went on, when a list the
//! listener changed since must be looked at again.
//!
//! One record at a time, in the data folder: `duplicate_merge_pending.txt`. Its first line names
//! the format, the second the merge (a number of its own, so that the Undo of a merge takes away
//! its record and no other's), then one line a group, the kept track first, each id in hex, and
//! `end` last. Anything else is a damaged record: the caller keeps it aside, never deletes it.

use std::fs;
use std::io;
use std::path::Path;

use lj_backup::kt;
use lj_history::files::atomic_replace_text;
use lj_library::{TrackDescriptor, TrackId};

use crate::DuplicateGroup;

/// The data folder's file of the merge under way.
pub const PENDING_MERGE_FILE: &str = "duplicate_merge_pending.txt";

const HEADER: &str = "latentjam duplicate merge 1";
const END: &str = "end";

/// A merge under way: its number and its groups, each the kept track and the copies that go
/// into it, in the merge's order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingMerge {
    pub token: u64,
    pub groups: Vec<(String, Vec<String>)>,
}

impl PendingMerge {
    /// The record of a merge of `merges` (each group with the copy that stays).
    pub fn of(merges: &[(DuplicateGroup, String)], token: u64) -> PendingMerge {
        PendingMerge {
            token,
            groups: merges
                .iter()
                .map(|(group, kept)| {
                    let copies = group
                        .copies
                        .iter()
                        .map(|c| c.track.id.0.clone())
                        .filter(|id| id != kept)
                        .collect();
                    (kept.clone(), copies)
                })
                .collect(),
        }
    }

    /// The groups as a merge takes them: each its tracks (the kept one first) and the kept id.
    /// The tracks carry their ids only, which is all a merge without files reads of them.
    pub fn tracks(&self) -> Vec<(Vec<TrackDescriptor>, String)> {
        let track = |id: &String| TrackDescriptor {
            id: TrackId(id.clone()),
            ..TrackDescriptor::default()
        };
        self.groups
            .iter()
            .map(|(kept, copies)| {
                let tracks = std::iter::once(kept).chain(copies).map(track).collect();
                (tracks, kept.clone())
            })
            .collect()
    }

    /// Each copy with the track it goes into, in the merge's order.
    pub fn pairs(&self) -> Vec<(String, String)> {
        self.groups
            .iter()
            .flat_map(|(kept, copies)| copies.iter().map(move |c| (c.clone(), kept.clone())))
            .collect()
    }
}

/// The record's text.
pub fn encode(pending: &PendingMerge) -> String {
    let mut out = format!("{HEADER}\n{}\n", pending.token);
    for (kept, copies) in &pending.groups {
        out.push_str(&kt::hex(kept));
        for copy in copies {
            out.push(' ');
            out.push_str(&kt::hex(copy));
        }
        out.push('\n');
    }
    out.push_str(END);
    out.push('\n');
    out
}

/// The record a text holds; `None` for a text that is not a whole record.
pub fn decode(text: &str) -> Option<PendingMerge> {
    let mut lines = text.split('\n');
    if lines.next()? != HEADER {
        return None;
    }
    let token: u64 = lines.next()?.parse().ok()?;
    let mut groups = Vec::new();
    loop {
        let line = lines.next()?;
        if line == END {
            break;
        }
        let mut ids = line.split(' ').map(kt::payload_hex_decode);
        let kept = ids.next()??;
        let copies: Vec<String> = ids.collect::<Option<_>>()?;
        if kept.is_empty() || copies.iter().any(|c| c.is_empty() || *c == kept) {
            return None;
        }
        groups.push((kept, copies));
    }
    // Nothing after `end` but the line's own end.
    if lines.any(|l| !l.is_empty()) {
        return None;
    }
    Some(PendingMerge { token, groups })
}

/// What the data folder holds of a merge under way.
#[derive(Debug, PartialEq, Eq)]
pub enum Pending {
    None,
    Merge(PendingMerge),
    /// The file is there but is no record this build can read.
    Damaged,
}

/// Whether a record is there at all: a look at the folder, no read.
pub fn exists(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(PENDING_MERGE_FILE)).is_ok()
}

/// The record in `dir`. An error: the file is there and could not be read.
pub fn read(dir: &Path) -> io::Result<Pending> {
    match fs::read(dir.join(PENDING_MERGE_FILE)) {
        Ok(bytes) => Ok(std::str::from_utf8(&bytes)
            .ok()
            .and_then(decode)
            .map_or(Pending::Damaged, Pending::Merge)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Pending::None),
        Err(e) => Err(e),
    }
}

/// Writes the record of `pending` in `dir`, whole or not at all, over any there.
pub fn write(dir: &Path, pending: &PendingMerge) -> io::Result<()> {
    atomic_replace_text(&dir.join(PENDING_MERGE_FILE), &encode(pending))
}

/// Takes the record of merge `token` away; one of another merge, or a damaged one, stays.
/// Whether it went.
pub fn remove(dir: &Path, token: u64) -> io::Result<bool> {
    match read(dir)? {
        Pending::Merge(p) if p.token == token => {}
        _ => return Ok(false),
    }
    match fs::remove_file(dir.join(PENDING_MERGE_FILE)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> PendingMerge {
        PendingMerge {
            token: 42,
            groups: vec![
                (
                    "/music/a/song.flac".into(),
                    vec!["/music/b/song.mp3".into()],
                ),
                (
                    "C:\\Music\\é 100%.flac".into(),
                    vec!["c:\\music\\x y.mp3".into(), "content://z".into()],
                ),
            ],
        }
    }

    #[test]
    fn a_record_reads_back_as_it_was_written() {
        let p = sample();
        assert_eq!(decode(&encode(&p)), Some(p.clone()));
        assert_eq!(
            p.pairs(),
            vec![
                (
                    "/music/b/song.mp3".to_owned(),
                    "/music/a/song.flac".to_owned()
                ),
                (
                    "c:\\music\\x y.mp3".to_owned(),
                    "C:\\Music\\é 100%.flac".to_owned()
                ),
                (
                    "content://z".to_owned(),
                    "C:\\Music\\é 100%.flac".to_owned()
                ),
            ]
        );
        let tracks = p.tracks();
        assert_eq!(tracks[1].1, "C:\\Music\\é 100%.flac");
        let ids: Vec<&str> = tracks[1].0.iter().map(|t| t.id.0.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "C:\\Music\\é 100%.flac",
                "c:\\music\\x y.mp3",
                "content://z"
            ]
        );
    }

    #[test]
    fn a_cut_or_strange_record_is_damaged() {
        let text = encode(&sample());
        // Cut anywhere before its end, it is no record.
        for cut in 0..text.len() - 1 {
            if text.is_char_boundary(cut) {
                assert_eq!(decode(&text[..cut]), None, "cut at {cut}");
            }
        }
        assert_eq!(decode(&format!("{text}more\n")), None);
        assert_eq!(decode(&text.replace("latentjam", "other")), None);
        assert_eq!(decode(&text.replace("\n42\n", "\nforty\n")), None);
        assert_eq!(decode(&text.replace(' ', "  ")), None);
    }

    #[test]
    fn only_the_merges_own_record_is_taken_away() {
        let dir = std::env::temp_dir().join(format!("lj-pending-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir).unwrap(), Pending::None);
        assert!(!exists(&dir));
        write(&dir, &sample()).unwrap();
        assert!(exists(&dir));
        assert_eq!(read(&dir).unwrap(), Pending::Merge(sample()));
        assert!(!remove(&dir, 7).unwrap());
        assert_eq!(read(&dir).unwrap(), Pending::Merge(sample()));
        assert!(remove(&dir, 42).unwrap());
        assert_eq!(read(&dir).unwrap(), Pending::None);
        fs::write(dir.join(PENDING_MERGE_FILE), "half a rec").unwrap();
        assert_eq!(read(&dir).unwrap(), Pending::Damaged);
        assert!(!remove(&dir, 42).unwrap());
        assert!(exists(&dir), "a damaged record is not taken away");
        let _ = fs::remove_dir_all(&dir);
    }
}
