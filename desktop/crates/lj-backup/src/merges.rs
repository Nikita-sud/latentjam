// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/DuplicateMerges.kt — DuplicateMergeMap, DuplicateMerges and withMergedCopies.

//! The duplicate finder's merges: "this copy went into that track", for every copy whose
//! playlists, hearts and listens a merge moved to the one that was kept. A restore reads them so
//! that a backup made before the merge puts what it names under the copy on the track the copy
//! went into ([`MergeMap::survivor_of`]), and the playlists it restores hold that track once
//! ([`with_merged_copies`]).
//!
//! A merge holds while its copy is no track of the library: hidden, or gone. Shown again, the copy
//! is a track of its own and its merge is dropped ([`forget`]). Merges are kept as they were made,
//! never flattened: with a into b and b into c, a leads to c, and to b again once b is shown.
//!
//! The payload is the phone's: one merge a line, `m1|`, the copy's id and the survivor's in hex,
//! oldest first. It holds more of them than the phone's (2,000 and 262,144 characters): an id here
//! is a whole path, and a merge that left the record would have a restore hide the track that was
//! kept. Device-local, like the phone's: a backup does not carry it (the ids are this device's).

use std::collections::{HashMap, HashSet};

use crate::dismissals::{line_sequence, take_last16};
use crate::kt;

/// The data folder's file of the merges.
pub const DUPLICATE_MERGES_FILE: &str = "duplicate_merges.txt";
/// The most merges kept; past it the oldest leave first.
pub const MAX_MERGES: usize = 100_000;
const MAX_PAYLOAD_CHARS: usize = 64 * 1024 * 1024;
const PREFIX: &str = "m1|";

/// Which merged-away copy went into which track (`DuplicateMergeMap`), oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeMap {
    /// (copy, survivor), each copy once.
    merges: Vec<(String, String)>,
    by_copy: HashMap<String, String>,
}

impl MergeMap {
    pub fn len(&self) -> usize {
        self.merges.len()
    }

    pub fn is_empty(&self) -> bool {
        self.merges.is_empty()
    }

    fn of(merges: Vec<(String, String)>) -> MergeMap {
        let by_copy = merges.iter().cloned().collect();
        MergeMap { merges, by_copy }
    }

    fn next(&self, id: &str) -> Option<&str> {
        self.by_copy.get(id).map(String::as_str)
    }

    fn contains(&self, id: &str) -> bool {
        self.by_copy.contains_key(id)
    }

    /// The track that stands for `id` now: where its merges lead, or `id` when it was never merged
    /// away. A track `shown` says is in the library again is itself, and a chain stops at it.
    pub fn survivor_of(&self, id: &str, shown: &dyn Fn(&str) -> bool) -> String {
        let mut current = id.to_owned();
        // A chain visits each merge at most once; more steps than there are merges is a circle,
        // which the store never writes. Nothing can be said then, and the track is itself.
        for _ in 0..self.merges.len() {
            if shown(&current) {
                return current;
            }
            match self.next(&current) {
                Some(next) => current = next.to_owned(),
                None => return current,
            }
        }
        if self.contains(&current) && !shown(&current) {
            id.to_owned()
        } else {
            current
        }
    }

    /// [`Self::survivor_of`] with nothing shown again.
    pub fn survivor(&self, id: &str) -> String {
        self.survivor_of(id, &|_| false)
    }

    /// The copies merged away.
    pub fn copies(&self) -> impl Iterator<Item = &str> {
        self.merges.iter().map(|(c, _)| c.as_str())
    }
}

fn hex_to_id(hex: &str) -> Option<String> {
    if hex.is_empty() {
        return None;
    }
    String::from_utf8(kt::field_hex_bytes(hex)?).ok()
}

/// The stored merges, oldest first. A line that cannot be read costs that line only.
fn read(payload: Option<&str>) -> Vec<(String, String)> {
    let mut merges = Vec::new();
    let Some(payload) = payload.filter(|p| !p.is_empty()) else {
        return merges;
    };
    // A clipped first line lacks its prefix and is ignored; the newest merges are the ones kept.
    for line in line_sequence(take_last16(payload, MAX_PAYLOAD_CHARS)) {
        let Some(body) = line.strip_prefix(PREFIX) else {
            continue;
        };
        let fields: Vec<&str> = body.split('|').collect();
        if fields.len() != 2 {
            continue;
        }
        let (Some(copy), Some(survivor)) = (hex_to_id(fields[0]), hex_to_id(fields[1])) else {
            continue;
        };
        if copy == survivor {
            continue;
        }
        merges.push((copy, survivor));
    }
    // A copy named twice counts once, as its newer line says.
    let mut seen = HashSet::with_capacity(merges.len());
    let newest: Vec<bool> = merges
        .iter()
        .rev()
        .map(|(copy, _)| seen.insert(copy.as_str()))
        .collect();
    let mut newest = newest.into_iter().rev();
    merges.retain(|_| newest.next().unwrap_or(false));
    let excess = merges.len().saturating_sub(MAX_MERGES);
    merges.drain(..excess);
    merges
}

fn encode(merges: &[(String, String)]) -> String {
    let mut kept: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut characters = 0usize;
    for (copy, survivor) in merges.iter().rev() {
        if kept.len() >= MAX_MERGES {
            break;
        }
        let line = format!("{PREFIX}{}|{}", kt::hex(copy), kt::hex(survivor));
        let needed = line.len() + usize::from(!kept.is_empty());
        if needed > MAX_PAYLOAD_CHARS - characters {
            break;
        }
        kept.push_front(line);
        characters += needed;
    }
    Vec::from(kept).join("\n")
}

/// The merges a payload holds (`DuplicateMerges.decode`).
pub fn decode(payload: Option<&str>) -> MergeMap {
    MergeMap::of(read(payload))
}

/// `payload` with each (copy, survivor) of `merged` added, newest last
/// (`DuplicateMerges.remember`). A copy merged before moves to its new survivor. Where the
/// survivor's own earlier merges lead back to the copy, they are the ones dropped: it is a track
/// of the library now, or the finder could not have kept it.
pub fn remember(payload: Option<&str>, merged: &[(String, String)]) -> String {
    // By copy: when it was merged (its place in the list) and into which track.
    let mut merges: HashMap<String, (usize, String)> = read(payload)
        .into_iter()
        .enumerate()
        .map(|(at, (copy, survivor))| (copy, (at, survivor)))
        .collect();
    let mut at = merges.len();
    for (copy, survivor) in merged {
        if copy == survivor || copy.is_empty() || survivor.is_empty() {
            continue;
        }
        merges.remove(copy);
        let mut end = survivor;
        // No chain is longer than there are merges, but a circle in a damaged record.
        for _ in 0..merges.len() {
            match merges.get(end) {
                Some((_, next)) => end = next,
                None => break,
            }
        }
        if end == copy {
            merges.remove(survivor);
        }
        merges.insert(copy.clone(), (at, survivor.clone()));
        at += 1;
    }
    let mut merges: Vec<(usize, (String, String))> = merges
        .into_iter()
        .map(|(copy, (at, survivor))| (at, (copy, survivor)))
        .collect();
    merges.sort_unstable_by_key(|(at, _)| *at);
    let merges: Vec<(String, String)> = merges.into_iter().map(|(_, m)| m).collect();
    encode(&merges)
}

/// `payload` without the merges of the copies in `shown`; `payload` itself when it holds none of
/// them (`DuplicateMerges.forget`).
pub fn forget(payload: Option<&str>, shown: &HashSet<String>) -> String {
    let mut merges = read(payload);
    let before = merges.len();
    merges.retain(|(c, _)| !shown.contains(c));
    if merges.len() == before {
        payload.unwrap_or_default().to_owned()
    } else {
        encode(&merges)
    }
}

/// A restored list of tracks (a playlist's rows) with every merged copy standing as the track it
/// went into (`withMergedCopies`): a copy takes its survivor's place only where the list does not
/// hold that track already, so a restored reference to a copy collapses with the survivor instead
/// of repeating it. Rows that name no copy stay as they are, repeats included; `None` when the
/// list names no copy (the list itself stands).
pub fn with_merged_copies(
    list: &[String],
    survivor_of: &dyn Fn(&str) -> String,
) -> Option<Vec<String>> {
    let mut held: HashSet<String> = HashSet::new();
    let mut copies = false;
    for id in list {
        if survivor_of(id) == *id {
            held.insert(id.clone());
        } else {
            copies = true;
        }
    }
    if !copies {
        return None;
    }
    Some(
        list.iter()
            .filter_map(|id| {
                let survivor = survivor_of(id);
                (survivor == *id || held.insert(survivor.clone())).then_some(survivor)
            })
            .collect(),
    )
}

/// [`with_merged_copies`], the list itself where it names no copy.
pub fn merged_list(list: Vec<String>, survivor_of: &dyn Fn(&str) -> String) -> Vec<String> {
    with_merged_copies(&list, survivor_of).unwrap_or(list)
}

#[cfg(test)]
mod tests {
    // Kotlin: composeApp/src/commonTest/.../app/DuplicateMergesTest.kt, one Rust test for each.
    use super::*;

    fn merged(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(c, s)| (c.to_string(), s.to_string()))
            .collect()
    }

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn a_merged_copy_stands_as_the_track_it_went_into() {
        let map = decode(Some(&remember(None, &merged(&[("copy", "kept")]))));
        assert_eq!("kept", map.survivor("copy"));
        assert_eq!("kept", map.survivor("kept"));
        assert_eq!("other", map.survivor("other"));
    }

    #[test]
    fn a_chain_of_merges_leads_to_the_last_survivor() {
        let first = remember(None, &merged(&[("a", "b")]));
        let map = decode(Some(&remember(Some(&first), &merged(&[("b", "c")]))));
        assert_eq!("c", map.survivor("a"));
        assert_eq!("c", map.survivor("b"));
        assert_eq!(2, map.len());
    }

    #[test]
    fn a_copy_shown_again_is_itself_again() {
        let stored = remember(None, &merged(&[("a", "b"), ("b", "c"), ("x", "y")]));
        let b: HashSet<String> = ["b".to_string()].into();
        let map = decode(Some(&forget(Some(&stored), &b)));
        assert_eq!("b", map.survivor("b"));
        assert_eq!("b", map.survivor("a"));
        assert_eq!("y", map.survivor("x"));
        let early = decode(Some(&stored));
        assert_eq!("b", early.survivor_of("a", &|id| id == "b"));
        assert_eq!("b", early.survivor_of("b", &|id| id == "b"));
        let nobody: HashSet<String> = ["c".to_string(), "nobody".to_string()].into();
        assert_eq!(stored, forget(Some(&stored), &nobody));
    }

    #[test]
    fn a_merge_never_closes_a_circle() {
        let first = remember(None, &merged(&[("b", "a")]));
        let map = decode(Some(&remember(Some(&first), &merged(&[("a", "b")]))));
        assert_eq!("b", map.survivor("a"));
        assert_eq!("b", map.survivor("b"));
        assert!(decode(Some(&remember(None, &merged(&[("a", "a")])))).is_empty());
        let circle = decode(Some(&format!(
            "m1|{}|{}\nm1|{}|{}",
            kt::hex("a"),
            kt::hex("b"),
            kt::hex("b"),
            kt::hex("a")
        )));
        assert_eq!("a", circle.survivor("a"));
        assert_eq!("b", circle.survivor("b"));
    }

    #[test]
    fn the_payload_round_trips_any_id_and_keeps_the_newest_merges() {
        let odd = "file:\nКИНО|1";
        let stored = remember(None, &merged(&[(odd, "kept\t2")]));
        assert_eq!("kept\t2", decode(Some(&stored)).survivor(odd));
        assert_eq!(stored, remember(Some(&stored), &[]));

        let many: Vec<(String, String)> = (0..MAX_MERGES + 10)
            .map(|i| (format!("copy{i}"), format!("kept{i}")))
            .collect();
        let bounded = decode(Some(&remember(None, &many)));
        assert_eq!(MAX_MERGES, bounded.len());
        assert_eq!("copy9", bounded.survivor("copy9"));
        assert_eq!("kept10", bounded.survivor("copy10"));
        let last = MAX_MERGES + 9;
        assert_eq!(
            format!("kept{last}"),
            bounded.survivor(&format!("copy{last}"))
        );
        let again = decode(Some(&remember(
            Some(&stored),
            &merged(&[(odd, "elsewhere")]),
        )));
        assert_eq!(1, again.len());
        assert_eq!("elsewhere", again.survivor(odd));
    }

    #[test]
    fn a_big_merge_of_long_paths_is_kept_whole() {
        let path = |i: usize, name: &str| {
            format!("/Volumes/Музыка/Исполнитель {i}/Альбом {i}/{i:02} Песня {i}{name}.flac")
        };
        let many: Vec<(String, String)> =
            (0..3_000).map(|i| (path(i, " (1)"), path(i, ""))).collect();
        let stored = remember(Some(&remember(None, &many[..1_000])), &many[1_000..]);
        assert!(stored.len() > 262_144);
        let map = decode(Some(&stored));
        assert_eq!(3_000, map.len());
        assert_eq!(path(0, ""), map.survivor(&path(0, " (1)")));
        assert!(map.copies().eq(many.iter().map(|(copy, _)| copy.as_str())));
    }

    #[test]
    fn a_copy_named_twice_counts_as_its_newer_line_says() {
        let line = |c: &str, s: &str| format!("m1|{}|{}", kt::hex(c), kt::hex(s));
        let stored = [line("a", "b"), line("x", "y"), line("a", "c")].join("\n");
        let map = decode(Some(&stored));
        assert_eq!(["x", "a"], map.copies().collect::<Vec<_>>()[..]);
        assert_eq!("c", map.survivor("a"));
    }

    #[test]
    fn a_damaged_payload_reads_as_empty() {
        for damaged in [
            "",
            "garbage",
            "m1|zz|61",
            "m1|61",
            "m1|61|62|63",
            "m2|61|62",
            "m1||",
            "m1|6|62",
        ] {
            assert!(decode(Some(damaged)).is_empty(), "{damaged}");
        }
        assert!(decode(None).is_empty());
        let mixed = decode(Some(&format!(
            "garbage\nm1|{}|{}\nm1|zz|zz",
            kt::hex("a"),
            kt::hex("b")
        )));
        assert_eq!(1, mixed.len());
        assert_eq!("b", mixed.survivor("a"));
    }

    #[test]
    fn a_restored_list_holds_the_survivor_once_where_a_copy_stood() {
        let map = decode(Some(&remember(
            None,
            &merged(&[("copy", "kept"), ("copy2", "kept")]),
        )));
        let survivor_of = |track: &str| map.survivor(track);
        let with = |list: &[&str]| merged_list(ids(list), &survivor_of);
        assert_eq!(ids(&["x", "kept", "y"]), with(&["x", "copy", "y"]));
        assert_eq!(ids(&["x", "kept"]), with(&["copy", "x", "kept"]));
        assert_eq!(ids(&["kept", "x"]), with(&["copy", "copy2", "x"]));
        // A list that names no copy is left alone (Kotlin: the very list), rows twice included.
        assert_eq!(
            None,
            with_merged_copies(&ids(&["x", "kept", "x"]), &survivor_of)
        );
        assert_eq!(ids(&["x", "kept", "x"]), with(&["x", "copy", "x"]));
    }
}
