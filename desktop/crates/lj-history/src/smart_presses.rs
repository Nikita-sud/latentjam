// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How many SMART queues were started from each seed (port of `SmartPresses.kt`). File
//! `smart_presses.txt`: lines `p1|<hex of the content key>|<count>`, sorted by key (UTF-16 order),
//! joined by `\n` without a final line feed. A line that names no count here (a damaged one, a
//! negative count, a later build's) is not counted, but it is kept: every write puts such lines
//! back as they were read, after the counts (only empty lines are dropped, and [clear]
//! (SmartPresses::clear) removes them). Every change starts from the file as it is now: read again
//! when another writer changed it since. Every write is best effort.

use std::sync::{Mutex, PoisonError};

use crate::files::{LinesStore, SinceRead, CHANGE_ATTEMPTS};
use crate::kotlin;
use crate::linked::LinkedMap;

const FORMAT: &str = "p1";

struct Inner<S> {
    store: S,
    counts: Option<LinkedMap<String, i64>>,
    /// The lines that name no count here, in file order, written back after the counts.
    unread: Vec<String>,
}

/// One `p1` line's seed and count; `None` for any other line.
fn read_count(line: &str) -> Option<(String, i64)> {
    let parts: Vec<&str> = line.split('|').collect();
    if parts.len() != 3 || parts[0] != FORMAT {
        return None;
    }
    let key = kotlin::decode_hex(parts[1])?;
    let value = kotlin::to_long(parts[2]).filter(|v| *v >= 0)?;
    Some((key, value))
}

impl<S: LinesStore> Inner<S> {
    /// The counts as the file holds them: read again when not read yet or another writer changed
    /// the file since. `None` when it cannot be read now (then nothing may be written).
    fn loaded(&mut self) -> Option<&mut LinkedMap<String, i64>> {
        let fresh = self.counts.is_some()
            && matches!(
                self.store.since_read(),
                Ok(SinceRead::Unchanged | SinceRead::Unknown)
            );
        if !fresh {
            self.counts = None;
            let lines = self.store.read().ok()?;
            let mut map = LinkedMap::new();
            let mut unread = Vec::new();
            for line in lines {
                match read_count(&line) {
                    Some((key, value)) => {
                        map.insert(key, value);
                    }
                    None if line.is_empty() => {}
                    None => unread.push(line),
                }
            }
            self.counts = Some(map);
            self.unread = unread;
        }
        self.counts.as_mut()
    }
}

/// `SmartPresses`.
pub struct SmartPresses<S: LinesStore> {
    inner: Mutex<Inner<S>>,
}

impl<S: LinesStore> SmartPresses<S> {
    pub fn new(store: S) -> Self {
        SmartPresses {
            inner: Mutex::new(Inner {
                store,
                counts: None,
                unread: Vec::new(),
            }),
        }
    }

    /// The press of a new SMART start from [content_key] (0 the first time), counted as used. An
    /// unreadable file is press 0 this time, and nothing is written over the other seeds' counts.
    pub fn next(&self, content_key: &str) -> i64 {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        for _ in 0..CHANGE_ATTEMPTS {
            let Some(map) = inner.loaded() else { return 0 };
            let press = map.get(content_key).copied().unwrap_or(0);
            let mut next = map.clone();
            next.insert(content_key.to_owned(), press.wrapping_add(1));
            let mut entries: Vec<(&String, &i64)> = next.iter().collect();
            entries.sort_by(|a, b| kotlin::cmp_utf16(a.0, b.0));
            let lines: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{FORMAT}|{}|{v}", kotlin::encode_hex(k)))
                .chain(inner.unread.iter().cloned())
                .collect();
            match inner.store.write_if_unchanged(&lines) {
                // Another writer came in between: count again on what it wrote.
                Ok(false) => inner.counts = None,
                // A failed write still counts the press here, as before.
                Ok(true) | Err(_) => {
                    inner.counts = Some(next);
                    return press;
                }
            }
        }
        0
    }
    /// The current count for [content_key] without using one.
    pub fn peek(&self, content_key: &str) -> i64 {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner
            .loaded()
            .and_then(|map| map.get(content_key).copied())
            .unwrap_or(0)
    }

    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.counts = Some(LinkedMap::new());
        inner.unread.clear();
        let _ = inner.store.write(&[]);
    }
}
