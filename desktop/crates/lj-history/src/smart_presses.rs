// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! How many SMART queues were started from each seed (port of `SmartPresses.kt`). File
//! `smart_presses.txt`: lines `p1|<hex of the content key>|<count>`, sorted by key (UTF-16 order),
//! joined by `\n` without a final line feed. A damaged line is skipped; a negative count too.
//! Every write is best effort.

use std::sync::{Mutex, PoisonError};

use crate::files::LinesStore;
use crate::kotlin;
use crate::linked::LinkedMap;

const FORMAT: &str = "p1";

struct Inner<S> {
    store: S,
    counts: Option<LinkedMap<String, i64>>,
}

impl<S: LinesStore> Inner<S> {
    fn loaded(&mut self) -> Option<&mut LinkedMap<String, i64>> {
        if self.counts.is_none() {
            let lines = self.store.read().ok()?;
            let mut map = LinkedMap::new();
            for line in lines {
                let parts: Vec<&str> = line.split('|').collect();
                if parts.len() != 3 || parts[0] != FORMAT {
                    continue;
                }
                let Some(key) = kotlin::decode_hex(parts[1]) else {
                    continue;
                };
                let Some(value) = kotlin::to_long(parts[2]).filter(|v| *v >= 0) else {
                    continue;
                };
                map.insert(key, value);
            }
            self.counts = Some(map);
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
            }),
        }
    }

    /// The press of a new SMART start from [content_key] (0 the first time), counted as used. An
    /// unreadable file is press 0 this time, and nothing is written over the other seeds' counts.
    pub fn next(&self, content_key: &str) -> i64 {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(map) = inner.loaded() else { return 0 };
        let press = map.get(content_key).copied().unwrap_or(0);
        map.insert(content_key.to_owned(), press.wrapping_add(1));
        let mut entries: Vec<(&String, &i64)> = map.iter().collect();
        entries.sort_by(|a, b| kotlin::cmp_utf16(a.0, b.0));
        let lines: Vec<String> = entries
            .iter()
            .map(|(k, v)| format!("{FORMAT}|{}|{v}", kotlin::encode_hex(k)))
            .collect();
        let _ = inner.store.write(&lines);
        press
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
        let _ = inner.store.write(&[]);
    }
}
