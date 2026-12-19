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
//! A record is only finished over stores that still look like that merge's: one the program
//! stopped in (killed, the machine down) is the stores as the stop left them, as no one could
//! change them since; one that stopped while the program ran on (a store refused a write) says
//! what the stores held of each copy just then ([`CopyState`]), and once the listener has changed
//! any of it (shown the copy again, hearted it, put it in a playlist, played it, restored a
//! backup) the merge is not theirs to finish any more. Each finish is counted (`tries`), so one
//! that keeps failing can be given up.
//!
//! One record at a time, in the data folder: `duplicate_merge_pending.txt`. Its first line names
//! the format, the second the merge (a number of its own, so that the Undo of a merge takes away
//! its record and no other's), the third `tries` and how many finishes of it failed, then one line
//! a group, the kept track first, each id in hex; then, for a merge that stopped with the program
//! running, `left` and the state of each copy; and `end` last. A record of the first format (no
//! `tries`, no `left`) reads as one the program stopped in. Anything else is a damaged record:
//! the caller keeps it aside, never deletes it.

use std::fs;
use std::io;
use std::path::Path;

use lj_backup::kt;
use lj_history::files::atomic_replace_text;
use lj_library::{TrackDescriptor, TrackId};

use crate::DuplicateGroup;

/// The data folder's file of the merge under way.
pub const PENDING_MERGE_FILE: &str = "duplicate_merge_pending.txt";

const HEADER: &str = "latentjam duplicate merge 2";
/// The first format: no `tries`, no `left`.
const HEADER_1: &str = "latentjam duplicate merge 1";
const TRIES: &str = "tries";
const LEFT: &str = "left";
const END: &str = "end";

/// What the stores held of one copy of a merge when it stopped with the program running.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CopyState {
    pub hidden: bool,
    pub hearted: bool,
    /// Marked "not in SMART".
    pub excluded: bool,
    /// Remembered as merged into a kept track (`duplicate_merges.txt`).
    pub recorded: bool,
    /// Its rows in every playlist.
    pub rows: usize,
    /// Its listens in the log.
    pub listens: usize,
}

impl CopyState {
    fn encode(&self) -> String {
        let bit = |b: bool| if b { '1' } else { '0' };
        format!(
            "{}{}{}{}:{}:{}",
            bit(self.hidden),
            bit(self.hearted),
            bit(self.excluded),
            bit(self.recorded),
            self.rows,
            self.listens
        )
    }

    fn decode(text: &str) -> Option<CopyState> {
        let mut parts = text.split(':');
        let bits = parts.next()?.as_bytes();
        let rows = parts.next()?.parse().ok()?;
        let listens = parts.next()?.parse().ok()?;
        if parts.next().is_some() || bits.len() != 4 {
            return None;
        }
        let bit = |b: u8| match b {
            b'0' => Some(false),
            b'1' => Some(true),
            _ => None,
        };
        Some(CopyState {
            hidden: bit(bits[0])?,
            hearted: bit(bits[1])?,
            excluded: bit(bits[2])?,
            recorded: bit(bits[3])?,
            rows,
            listens,
        })
    }
}

/// A merge under way: its number and its groups, each the kept track and the copies that go
/// into it, in the merge's order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PendingMerge {
    pub token: u64,
    pub groups: Vec<(String, Vec<String>)>,
    /// How many finishes of it failed.
    pub tries: u32,
    /// `None`: the merge is under way, and a record found so was left by a program that stopped
    /// in it. `Some`: it stopped with the program running, and this is what the stores held of
    /// each copy then, in the order of [`PendingMerge::pairs`]; empty when they could not be read
    /// (then no state of the stores is taken for the merge's).
    pub left: Option<Vec<CopyState>>,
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
            tries: 0,
            left: None,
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
    let mut out = format!("{HEADER}\n{}\n{TRIES} {}\n", pending.token, pending.tries);
    for (kept, copies) in &pending.groups {
        out.push_str(&kt::hex(kept));
        for copy in copies {
            out.push(' ');
            out.push_str(&kt::hex(copy));
        }
        out.push('\n');
    }
    if let Some(left) = &pending.left {
        out.push_str(LEFT);
        for state in left {
            out.push(' ');
            out.push_str(&state.encode());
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
    let first = match lines.next()? {
        HEADER => false,
        HEADER_1 => true,
        _ => return None,
    };
    let token: u64 = lines.next()?.parse().ok()?;
    let tries = if first {
        0
    } else {
        lines
            .next()?
            .strip_prefix(TRIES)?
            .strip_prefix(' ')?
            .parse()
            .ok()?
    };
    let mut groups = Vec::new();
    let mut left = None;
    loop {
        let line = lines.next()?;
        if line == END {
            break;
        }
        if left.is_some() {
            return None;
        }
        if !first && (line == LEFT || line.starts_with("left ")) {
            let states: Vec<CopyState> = line
                .split(' ')
                .skip(1)
                .map(CopyState::decode)
                .collect::<Option<_>>()?;
            left = Some(states);
            continue;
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
    let record = PendingMerge {
        token,
        groups,
        tries,
        left,
    };
    // A state for each copy, or none at all.
    if record
        .left
        .as_ref()
        .is_some_and(|l| !l.is_empty() && l.len() != record.pairs().len())
    {
        return None;
    }
    Some(record)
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
            tries: 2,
            left: None,
        }
    }

    /// [`sample`] stopped with the program running.
    fn stopped() -> PendingMerge {
        let state = |rows, listens| CopyState {
            hidden: rows == 0,
            hearted: listens > 3,
            excluded: false,
            recorded: rows == 0,
            rows,
            listens,
        };
        PendingMerge {
            left: Some(vec![state(0, 12), state(2, 0), state(1, 4)]),
            ..sample()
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
    fn what_the_stores_held_when_it_stopped_reads_back() {
        let p = stopped();
        assert_eq!(decode(&encode(&p)), Some(p.clone()));
        let unread = PendingMerge {
            left: Some(Vec::new()),
            ..sample()
        };
        assert!(encode(&unread).contains("\nleft\nend\n"));
        assert_eq!(decode(&encode(&unread)), Some(unread));
        // A state for each copy, or none.
        let short = encode(&p).replace(" 1101:0:12", "");
        assert_eq!(decode(&short), None);
        // Nothing after the states but the end.
        let text = encode(&p).replace("\nend\n", "\n2f6d\nend\n");
        assert_eq!(decode(&text), None);
        for bad in [
            "1101:0",
            "1201:0:12",
            "101:0:12",
            "1101:x:12",
            "1101:0:12:1",
        ] {
            let text = encode(&p).replace("1101:0:12", bad);
            assert_eq!(decode(&text), None, "{bad}");
        }
    }

    #[test]
    fn a_record_of_the_first_format_reads_as_one_the_program_stopped_in() {
        let text = encode(&sample())
            .replace("merge 2\n", "merge 1\n")
            .replace("tries 2\n", "");
        assert_eq!(
            decode(&text),
            Some(PendingMerge {
                tries: 0,
                ..sample()
            })
        );
        // The first format has no `left`.
        let text = encode(&stopped())
            .replace("merge 2\n", "merge 1\n")
            .replace("tries 2\n", "");
        assert_eq!(decode(&text), None);
    }

    #[test]
    fn a_cut_or_strange_record_is_damaged() {
        let text = encode(&stopped());
        for cut in 0..text.len() - 1 {
            if text.is_char_boundary(cut) {
                assert_eq!(decode(&text[..cut]), None, "cut at {cut}");
            }
        }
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
        assert_eq!(decode(&text.replace("tries 2", "tries")), None);
        assert_eq!(decode(&text.replace("tries 2\n", "")), None);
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
