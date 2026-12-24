// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listener's favourites, newest first (port of `Favorites.kt`). File: `favorites.txt`, one
//! track id per line, joined by `\n` without a final line feed; blank lines are ignored on load,
//! and an id stored twice is read once (the first kept).

use std::collections::HashSet;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use lj_core::pathcodec;

use crate::files::{changed_meanwhile, LinesStore, SinceRead, CHANGE_ATTEMPTS};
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

/// The file's lines for these hearts; a line break inside an id is written escaped
/// ([`pathcodec::to_line`]).
pub fn to_lines(ids: &[TrackId]) -> Vec<String> {
    ids.iter()
        .map(|id| pathcodec::to_line(id.as_str()).into_owned())
        .collect()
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
            Self::reread(&mut inner)?;
            inner.loaded = true;
        }
        Ok(inner)
    }

    /// The list as the store holds it now; a failed read keeps the one held.
    fn reread(inner: &mut Inner<S>) -> io::Result<()> {
        // Every write keeps one heart a track; a file that holds one twice (an edit by hand)
        // is read the same way, the first kept. Reading writes nothing back.
        let read = inner.store.read()?;
        let ids: Vec<TrackId> = read
            .into_iter()
            .filter(|l| !kotlin::is_blank(l))
            .map(|l| TrackId::new(pathcodec::from_line(&l)))
            .collect();
        inner.ids = distinct(&ids);
        Ok(())
    }

    /// Makes [change] on the list as the store holds it now: read again first when another
    /// writer changed it since (a restore, a sync tool, another copy of the program), and made
    /// again when one comes in before the write lands. [change] gives the list to write (`None`:
    /// nothing to write) and what the call returns. Commits to the store and then to memory; a
    /// failed write changes nothing.
    fn change<T>(&self, change: impl Fn(&[TrackId]) -> (Option<Vec<TrackId>>, T)) -> io::Result<T> {
        let mut inner = self.loaded()?;
        for _ in 0..CHANGE_ATTEMPTS {
            if inner.store.since_read()? == SinceRead::Changed {
                Self::reread(&mut inner)?;
            }
            let (replacement, out) = change(&inner.ids);
            let Some(replacement) = replacement else {
                return Ok(out);
            };
            if inner.store.write_if_unchanged(&to_lines(&replacement))? {
                inner.ids = replacement;
                self.revision.fetch_add(1, Ordering::SeqCst);
                return Ok(out);
            }
        }
        Err(changed_meanwhile())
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
        self.change(|ids| {
            if ids.contains(id) {
                (
                    Some(ids.iter().filter(|it| *it != id).cloned().collect()),
                    false,
                )
            } else {
                let mut list = Vec::with_capacity(ids.len() + 1);
                list.push(id.clone());
                list.extend(ids.iter().cloned());
                (Some(list), true)
            }
        })
    }

    /// Hearts every one of [ids] in one durable write; the new ones become the newest, in the
    /// order given. Nothing is written when every one already is a favourite.
    pub fn add_all(&self, ids: &[TrackId]) -> io::Result<FavoritesChange> {
        self.change(|current| {
            let before = current.to_vec();
            let present: HashSet<&TrackId> = before.iter().collect();
            let fresh: LinkedSet<TrackId> = ids
                .iter()
                .filter(|id| !present.contains(id))
                .cloned()
                .collect();
            if fresh.is_empty() {
                let after = before.clone();
                return (None, FavoritesChange { before, after });
            }
            let mut after: Vec<TrackId> = fresh.iter().cloned().collect();
            after.extend(before.iter().cloned());
            (Some(after.clone()), FavoritesChange { before, after })
        })
    }

    /// Takes every one of [ids] out in one durable write; none removed, nothing written.
    pub fn remove_all(&self, ids: &[TrackId]) -> io::Result<FavoritesChange> {
        self.change(|current| {
            let before = current.to_vec();
            let removed: HashSet<&TrackId> = ids.iter().collect();
            let after: Vec<TrackId> = before
                .iter()
                .filter(|id| !removed.contains(id))
                .cloned()
                .collect();
            if after.len() == before.len() {
                return (None, FavoritesChange { before, after });
            }
            (Some(after.clone()), FavoritesChange { before, after })
        })
    }

    /// Replaces the whole list (the restore path), keeping order, dropping duplicates.
    pub fn replace(&self, ids: &[TrackId]) -> io::Result<()> {
        let replacement = distinct(ids);
        self.change(|_| (Some(replacement.clone()), ()))
    }

    /// Exact ordered compare-and-set, used by duplicate merge without clobbering a newer heart:
    /// compared with the list as the store holds it now.
    pub fn replace_if_unchanged(
        &self,
        expected: &[TrackId],
        replacement: &[TrackId],
    ) -> io::Result<bool> {
        let normalized = distinct(replacement);
        self.change(|current| {
            if current != expected {
                return (None, false);
            }
            if normalized != current {
                (Some(normalized.clone()), true)
            } else {
                (None, true)
            }
        })
    }
}
