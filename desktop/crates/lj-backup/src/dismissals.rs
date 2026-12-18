// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/TrackDuplicates.kt — DuplicateExclusions and DuplicateDismissals.

//! The duplicate finder's "Not duplicates" verdicts, in the phone's own payload: one verdict a
//! line, `v2|` and the hex of each track id joined by `|` (`v1|` lines are legacy pairs), oldest
//! first, at most [`MAX_VERDICTS`] and 262,144 characters. The desktop has no duplicate finder
//! yet; it keeps the payload beside its data so a phone's verdicts come back to a phone.

use std::collections::{HashMap, HashSet};

use crate::kt;

/// The most verdicts kept; past it the oldest leave first.
pub const MAX_VERDICTS: usize = 2_000;
const MAX_PAYLOAD_CHARS: usize = 262_144;
const LEGACY_PREFIX: &str = "v1|";
const PREFIX: &str = "v2|";

/// One verdict: track ids, each once, in id order (UTF-16).
pub type Verdict = Vec<String>;

/// Each verdict a clique of ids that must stay apart (`DuplicateExclusions`).
struct Exclusions {
    membership: HashMap<String, HashSet<usize>>,
}

impl Exclusions {
    fn new(records: &[Verdict]) -> Exclusions {
        let mut membership: HashMap<String, HashSet<usize>> = HashMap::new();
        for (index, ids) in records.iter().enumerate() {
            for id in ids {
                membership.entry(id.clone()).or_default().insert(index);
            }
        }
        Exclusions { membership }
    }

    fn excludes(&self, a: &str, b: &str) -> bool {
        if a == b {
            return false;
        }
        let (Some(left), Some(right)) = (self.membership.get(a), self.membership.get(b)) else {
            return false;
        };
        if left.len() <= right.len() {
            left.iter().any(|i| right.contains(i))
        } else {
            right.iter().any(|i| left.contains(i))
        }
    }

    fn excludes_all(&self, ids: &[String]) -> bool {
        (0..ids.len())
            .all(|first| ((first + 1)..ids.len()).all(|o| self.excludes(&ids[first], &ids[o])))
    }
}

fn sorted_distinct(ids: impl IntoIterator<Item = String>) -> Verdict {
    let mut seen = HashSet::new();
    let mut out: Vec<String> = ids
        .into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect();
    out.sort_by(|a, b| lj_library::kt::compare_utf16(a, b));
    out
}

fn hex_to_id(hex: &str) -> Option<String> {
    if hex.is_empty() {
        return None;
    }
    String::from_utf8(kt::field_hex_bytes(hex)?).ok()
}

/// The last `max` UTF-16 units of `text` (`takeLast`), never splitting a character.
fn take_last16(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut units = 0;
    for (at, c) in text.char_indices().rev() {
        units += c.len_utf16();
        if units > max {
            return &text[at + c.len_utf8()..];
        }
    }
    text
}

/// Kotlin's `lineSequence()`: lines split at `\n`, `\r\n` or `\r`.
fn line_sequence(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                out.push(&text[start..i]);
                i += 1;
                start = i;
            }
            b'\r' => {
                out.push(&text[start..i]);
                i += 1;
                if bytes.get(i) == Some(&b'\n') {
                    i += 1;
                }
                start = i;
            }
            _ => i += 1,
        }
    }
    out.push(&text[start..]);
    out
}

/// The stored verdicts, oldest first (`DuplicateDismissals.verdicts`).
pub fn verdicts(payload: Option<&str>) -> Vec<Verdict> {
    let Some(payload) = payload.filter(|p| !p.is_empty()) else {
        return Vec::new();
    };
    let mut records: std::collections::VecDeque<Verdict> = std::collections::VecDeque::new();
    for line in line_sequence(take_last16(payload, MAX_PAYLOAD_CHARS)) {
        let legacy = line.starts_with(LEGACY_PREFIX);
        if !legacy && !line.starts_with(PREFIX) {
            continue;
        }
        let fields: Vec<&str> = line[PREFIX.len()..].split('|').collect();
        if fields.len() < 2 || (legacy && fields.len() != 2) {
            continue;
        }
        let Some(ids) = fields
            .iter()
            .map(|f| hex_to_id(f))
            .collect::<Option<Vec<String>>>()
        else {
            continue;
        };
        let verdict = sorted_distinct(ids);
        if verdict.len() < 2 {
            continue;
        }
        records.push_back(verdict);
        if records.len() > MAX_VERDICTS {
            records.pop_front();
        }
    }
    records.into()
}

fn record_line(ids: &[String]) -> String {
    let hex: Vec<String> = ids.iter().map(|id| kt::hex(id)).collect();
    format!("{PREFIX}{}", hex.join("|"))
}

fn encode_records(records: &[Verdict]) -> String {
    let mut kept: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut characters = 0usize;
    for record in records.iter().rev() {
        if kept.len() >= MAX_VERDICTS {
            break;
        }
        let line = record_line(record);
        let needed = line.len() + usize::from(!kept.is_empty());
        if needed > MAX_PAYLOAD_CHARS - characters {
            break;
        }
        kept.push_front(line);
        characters += needed;
    }
    Vec::from(kept).join("\n")
}

fn storable(verdict: &[String]) -> Option<Verdict> {
    let normalized = sorted_distinct(verdict.iter().cloned());
    (normalized.len() >= 2
        && normalized.iter().all(|id| !id.is_empty())
        && record_line(&normalized).len() <= MAX_PAYLOAD_CHARS)
        .then_some(normalized)
}

/// A restore's payload and how many of the verdicts it was given that payload keeps
/// (`DuplicateDismissals.restore`): `imported` placed before `stored` as older, nothing said
/// twice; an empty `stored` is a replace.
pub fn restored(stored: &[Verdict], imported: &[Verdict]) -> (String, usize) {
    let known = Exclusions::new(stored);
    let verdicts: Vec<Option<Verdict>> = imported.iter().map(|v| storable(v)).collect();
    let mut already_said: HashSet<Verdict> = HashSet::new();
    let mut added: Vec<Verdict> = Vec::new();
    let mut added_set: HashSet<Verdict> = HashSet::new();
    for verdict in verdicts.iter().flatten() {
        if already_said.contains(verdict) || added_set.contains(verdict) {
            continue;
        }
        if known.excludes_all(verdict) {
            already_said.insert(verdict.clone());
        } else {
            added_set.insert(verdict.clone());
            added.push(verdict.clone());
        }
    }
    let mut all = added;
    all.extend(stored.iter().cloned());
    let payload = encode_records(&all);
    let written: HashSet<Verdict> = verdicts_of(&payload).into_iter().collect();
    let kept = verdicts
        .iter()
        .flatten()
        .filter(|v| already_said.contains(*v) || written.contains(*v))
        .count();
    (payload, kept)
}

fn verdicts_of(payload: &str) -> Vec<Verdict> {
    verdicts(Some(payload))
}

/// `DuplicateDismissals.remember`: the finder's verdict on `group`, replacing an equal one.
pub fn remember(payload: Option<&str>, group: &[String]) -> String {
    let verdict = sorted_distinct(group.iter().cloned());
    let previous = verdicts(payload);
    if verdict.len() < 2 {
        return encode_records(&previous);
    }
    let mut records: Vec<Verdict> = previous.into_iter().filter(|v| *v != verdict).collect();
    records.push(verdict);
    encode_records(&records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn payloads_read_and_write_as_the_phone_writes_them() {
        let payload = remember(None, &ids(&["b", "a", "a"]));
        assert_eq!(payload, "v2|61|62");
        let legacy = "v1|61|63\r\nv2|zz|61\nv2|62|63|64";
        assert_eq!(
            verdicts(Some(legacy)),
            vec![ids(&["a", "c"]), ids(&["b", "c", "d"])]
        );
    }

    #[test]
    fn a_verdict_already_kept_apart_is_kept_but_not_added() {
        let stored = vec![ids(&["a", "b", "c"])];
        let (payload, kept) = restored(&stored, &[ids(&["c", "a"]), ids(&["x", "y"])]);
        assert_eq!(kept, 2);
        assert_eq!(payload, "v2|78|79\nv2|61|62|63");
    }
}
