// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! When each current favourite was hearted (port of `FavoriteTimes.kt`). File: `favorite_times.txt`,
//! lines `ft1|<hex of the id>|<epoch ms>` in the order the hearts were first recorded, joined by
//! `\n` without a final line feed. A line with another tag, field count, id or number is skipped.
//! Every write is best effort.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use crate::files::LinesStore;
use crate::kotlin;
use crate::linked::LinkedMap;
use crate::types::TrackId;

const FORMAT: &str = "ft1";

struct Inner<S> {
    store: S,
    times: Option<LinkedMap<TrackId, i64>>,
    moved_timeless: HashSet<TrackId>,
}

impl<S: LinesStore> Inner<S> {
    /// The times, read once; `None` (and not remembered) when the read failed.
    fn loaded(&mut self) -> Option<&mut LinkedMap<TrackId, i64>> {
        if self.times.is_none() {
            let lines = self.store.read().ok()?;
            let mut map = LinkedMap::new();
            for line in lines {
                let parts: Vec<&str> = line.split('|').collect();
                if parts.len() != 3 || parts[0] != FORMAT {
                    continue;
                }
                let Some(id) = kotlin::decode_hex(parts[1]) else {
                    continue;
                };
                let Some(at) = kotlin::to_long(parts[2]) else {
                    continue;
                };
                map.insert(TrackId::new(id), at);
            }
            self.times = Some(map);
        }
        self.times.as_mut()
    }

    fn write(&mut self) {
        let Some(map) = &self.times else { return };
        let lines: Vec<String> = map
            .iter()
            .map(|(id, at)| format!("{FORMAT}|{}|{at}", kotlin::encode_hex(id.as_str())))
            .collect();
        let _ = self.store.write(&lines);
    }
}

/// `FavoriteTimes`: the heart time of every favourite that has one.
pub struct FavoriteTimes<S: LinesStore> {
    inner: Mutex<Inner<S>>,
}

impl<S: LinesStore> FavoriteTimes<S> {
    pub fn new(store: S) -> Self {
        FavoriteTimes {
            inner: Mutex::new(Inner {
                store,
                times: None,
                moved_timeless: HashSet::new(),
            }),
        }
    }

    /// The heart time of every favourite that has one (empty while the file cannot be read).
    pub fn all(&self) -> LinkedMap<TrackId, i64> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.loaded().cloned().unwrap_or_default()
    }

    /// [added] were hearted at [at_ms], [removed] lost their heart.
    pub fn update(&self, added: &[TrackId], removed: &[TrackId], at_ms: i64) {
        if added.is_empty() && removed.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        // Unreadable now: skip this change rather than write a file holding only it.
        if inner.loaded().is_none() {
            return;
        }
        let Inner {
            times,
            moved_timeless,
            ..
        } = &mut *inner;
        let Some(map) = times.as_mut() else { return };
        for id in removed {
            map.remove(id);
            moved_timeless.remove(id);
        }
        for id in added {
            if moved_timeless.remove(id) {
                continue;
            }
            if !map.contains_key(id) {
                map.insert(id.clone(), at_ms);
            }
        }
        inner.write();
    }

    /// Transfers the heart time(s) of [hearted_sources] to [survivor] before a file move or a
    /// duplicate merge: the survivor keeps the earliest time, and a timeless one stays timeless.
    pub fn move_times(&self, hearted_sources: &[TrackId], survivor: &TrackId) {
        let leaving: Vec<&TrackId> = hearted_sources
            .iter()
            .filter(|id| *id != survivor)
            .collect();
        if leaving.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.loaded().is_none() {
            return;
        }
        let Inner {
            times,
            moved_timeless,
            ..
        } = &mut *inner;
        let Some(map) = times.as_mut() else { return };
        let mut candidates: Vec<i64> = Vec::new();
        if let Some(at) = map.get(survivor) {
            candidates.push(*at);
        }
        for id in &leaving {
            if let Some(at) = map.remove(*id) {
                candidates.push(at);
            }
        }
        for id in &leaving {
            moved_timeless.remove(*id);
        }
        if let Some(earliest) = candidates.iter().copied().min() {
            moved_timeless.remove(survivor);
            map.insert(survivor.clone(), earliest);
            inner.write();
        } else if !map.contains_key(survivor) {
            moved_timeless.insert(survivor.clone());
        }
    }

    /// Forgets every heart time, here and in the file (part of clearing the listening history).
    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.times = Some(LinkedMap::new());
        inner.moved_timeless.clear();
        let _ = inner.store.write(&[]);
    }
}
