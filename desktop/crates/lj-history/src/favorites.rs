// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listener's favourites, newest first (port of `Favorites.kt`). File: `favorites.txt`, one
//! track id per line, joined by `\n` without a final line feed; blank lines are ignored on load,
//! and an id stored twice is read once (the first kept).

use std::collections::HashSet;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::files::LinesStore;
use crate::kotlin;
use crate::linked::LinkedSet;
use crate::types::TrackId;

/// A bulk edit as it landed: the exact list before and after it (`FavoritesChange`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoritesChange {
    pub before: Vec<TrackId>,
    pub after: Vec<TrackId>,
}

impl FavoritesChange {
    /// Whether the edit changed anything; an unchanged list has nothing to undo.
    pub fn changed(&self) -> bool {
        self.before != self.after
    }

    pub fn added_count(&self) -> usize {
        self.after.len().saturating_sub(self.before.len())
    }

    pub fn removed_count(&self) -> usize {
        self.before.len().saturating_sub(self.after.len())
    }
}

struct Inner<S> {
    store: S,
    loaded: bool,
    ids: Vec<TrackId>,
}

/// `DefaultFavorites`: serialized on its own lock, persisted through every mutation.
pub struct Favorites<S: LinesStore> {
    inner: Mutex<Inner<S>>,
    revision: AtomicU64,
}

fn distinct(ids: &[TrackId]) -> Vec<TrackId> {
    let set: LinkedSet<TrackId> = ids.iter().cloned().collect();
    set.iter().cloned().collect()
}

impl<S: LinesStore> Favorites<S> {
    pub fn new(store: S) -> Self {
        Favorites {
            inner: Mutex::new(Inner {
                store,
                loaded: false,
                ids: Vec::new(),
            }),
            revision: AtomicU64::new(0),
        }
    }

    /// Advances only after a durable mutation, so every surface observes the same hearts.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    fn loaded(&self) -> io::Result<MutexGuard<'_, Inner<S>>> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if !inner.loaded {
            // Every write keeps one heart a track; a file that holds one twice (an edit by hand)
            // is read the same way, the first kept. Reading writes nothing back.
            let read = inner.store.read()?;
            let ids: Vec<TrackId> = read
                .into_iter()
                .filter(|l| !kotlin::is_blank(l))
                .map(TrackId::new)
                .collect();
            inner.ids.extend(distinct(&ids));
            inner.loaded = true;
        }
        Ok(inner)
    }

    /// Commits [replacement] to the store and then to memory; a failed write changes nothing.
    fn publish(&self, inner: &mut Inner<S>, replacement: Vec<TrackId>) -> io::Result<()> {
        let lines: Vec<String> = replacement
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect();
        inner.store.write(&lines)?;
        inner.ids = replacement;
        self.revision.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    /// Every favourite, newest first.
    pub fn all(&self) -> io::Result<Vec<TrackId>> {
        Ok(self.loaded()?.ids.clone())
    }

    pub fn contains(&self, id: &TrackId) -> io::Result<bool> {
        Ok(self.loaded()?.ids.contains(id))
    }

    /// Flips [id]'s state; true when the track is now a favourite.
    pub fn toggle(&self, id: &TrackId) -> io::Result<bool> {
        let mut inner = self.loaded()?;
        let replacement = if inner.ids.contains(id) {
            inner.ids.iter().filter(|it| *it != id).cloned().collect()
        } else {
            let mut list = Vec::with_capacity(inner.ids.len() + 1);
            list.push(id.clone());
            list.extend(inner.ids.iter().cloned());
            list
        };
        self.publish(&mut inner, replacement)?;
        Ok(inner.ids.contains(id))
    }

    /// Hearts every one of [ids] in one durable write; the new ones become the newest, in the
    /// order given. Nothing is written when every one already is a favourite.
    pub fn add_all(&self, ids: &[TrackId]) -> io::Result<FavoritesChange> {
        let mut inner = self.loaded()?;
        let before = inner.ids.clone();
        let present: HashSet<&TrackId> = before.iter().collect();
        let fresh: LinkedSet<TrackId> = ids
            .iter()
            .filter(|id| !present.contains(id))
            .cloned()
            .collect();
        if fresh.is_empty() {
            return Ok(FavoritesChange {
                after: before.clone(),
                before,
            });
        }
        let mut after: Vec<TrackId> = fresh.iter().cloned().collect();
        after.extend(before.iter().cloned());
        self.publish(&mut inner, after.clone())?;
        Ok(FavoritesChange { before, after })
    }

    /// Takes every one of [ids] out in one durable write; none removed, nothing written.
    pub fn remove_all(&self, ids: &[TrackId]) -> io::Result<FavoritesChange> {
        let mut inner = self.loaded()?;
        let before = inner.ids.clone();
        let removed: HashSet<&TrackId> = ids.iter().collect();
        let after: Vec<TrackId> = before
            .iter()
            .filter(|id| !removed.contains(id))
            .cloned()
            .collect();
        if after.len() == before.len() {
            return Ok(FavoritesChange {
                after: before.clone(),
                before,
            });
        }
        self.publish(&mut inner, after.clone())?;
        Ok(FavoritesChange { before, after })
    }

    /// Replaces the whole list (the restore path), keeping order, dropping duplicates.
    pub fn replace(&self, ids: &[TrackId]) -> io::Result<()> {
        let mut inner = self.loaded()?;
        self.publish(&mut inner, distinct(ids))
    }

    /// Exact ordered compare-and-set, used by duplicate merge without clobbering a newer heart.
    pub fn replace_if_unchanged(
        &self,
        expected: &[TrackId],
        replacement: &[TrackId],
    ) -> io::Result<bool> {
        let mut inner = self.loaded()?;
        if inner.ids != expected {
            return Ok(false);
        }
        let normalized = distinct(replacement);
        if normalized != inner.ids {
            self.publish(&mut inner, normalized)?;
        }
        Ok(true)
    }
}
