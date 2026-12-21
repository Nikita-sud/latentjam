// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! When each current favourite was hearted (port of `FavoriteTimes.kt`). File: `favorite_times.txt`,
//! lines `ft1|<hex of the id>|<epoch ms>` in the order the hearts were first recorded, joined by
//! `\n` without a final line feed. A line with another tag, field count, id or number is no heart
//! time here, but it is kept: every write puts such lines back as they were read, after the times
//! (a later version's line, a damaged one; only empty lines are dropped). Clearing the times clears
//! them too. Every change starts from the file as it is now (read again when another writer
//! changed it since the last read or write, or when the store cannot tell) and is not made while
//! it cannot be read; a write another writer came in before is made again on what it wrote. Every
//! write is best effort (a failed one is logged, and the file stays as it was).

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use crate::files::{LinesStore, SinceRead, CHANGE_ATTEMPTS};
use crate::kotlin;
use crate::linked::LinkedMap;
use crate::types::TrackId;

const FORMAT: &str = "ft1";

struct Inner<S> {
    store: S,
    times: Option<LinkedMap<TrackId, i64>>,
    /// The lines that are no heart time here, in file order, written back after the times.
    unread: Vec<String>,
    moved_timeless: HashSet<TrackId>,
}

impl<S: LinesStore> Inner<S> {
    /// The times as the file holds them now: a change starts from the file, never from a copy
    /// read before someone else wrote it (a backup restore, a duplicate merge, another copy of the
    /// program). Read again unless the store says nobody wrote it since (one `stat` of the file
    /// then). `None` when the read failed: then nothing may be written, and the times last read
    /// stay only for [`FavoriteTimes::all`].
    fn loaded(&mut self) -> Option<&mut LinkedMap<TrackId, i64>> {
        let fresh =
            self.times.is_some() && matches!(self.store.since_read(), Ok(SinceRead::Unchanged));
        if !fresh {
            let lines = self.store.read().ok()?;
            let (map, unread) = read_lines(lines);
            self.times = Some(map);
            self.unread = unread;
        }
        self.times.as_mut()
    }

    /// Makes [change] on the times as the file holds them now and writes them when it says so
    /// (its second value). Made again on the file another writer wrote before the write landed.
    /// A failed write is logged and changes no time here. `None` when the file cannot be read.
    fn change<T>(
        &mut self,
        mut change: impl FnMut(&mut LinkedMap<TrackId, i64>, &mut HashSet<TrackId>) -> (T, bool),
    ) -> Option<T> {
        for _ in 0..CHANGE_ATTEMPTS {
            let timeless = self.moved_timeless.clone();
            let before = self.loaded()?.clone();
            let Inner {
                times,
                moved_timeless,
                ..
            } = &mut *self;
            let (out, write) = change(times.as_mut()?, moved_timeless);
            if !write {
                return Some(out);
            }
            let lines = write_lines(self.times.as_ref()?, &self.unread);
            match self.store.write_if_unchanged(&lines) {
                Ok(true) => return Some(out),
                Ok(false) => {
                    // Another writer came in between: made again on what it wrote.
                    self.moved_timeless = timeless;
                    self.times = None;
                }
                Err(e) => {
                    eprintln!("[favorite times] not saved: {e}");
                    self.times = Some(before);
                    return Some(out);
                }
            }
        }
        eprintln!("[favorite times] not saved: the file kept being changed by another writer");
        self.times = None;
        None
    }
}

/// The file's lines read as [`FavoriteTimes`] reads them: the heart times in file order (a later
/// line of the same heart wins), and every other line but an empty one, kept as it is.
pub fn read_lines(
    lines: impl IntoIterator<Item = String>,
) -> (LinkedMap<TrackId, i64>, Vec<String>) {
    let mut map = LinkedMap::new();
    let mut unread = Vec::new();
    for line in lines {
        match read_time(&line) {
            Some((id, at)) => {
                map.insert(id, at);
            }
            None if line.is_empty() => {}
            None => unread.push(line),
        }
    }
    (map, unread)
}

/// The file's lines for `times` and the `unread` lines kept after them, as every write gives them.
pub fn write_lines(times: &LinkedMap<TrackId, i64>, unread: &[String]) -> Vec<String> {
    times
        .iter()
        .map(|(id, at)| format!("{FORMAT}|{}|{at}", kotlin::encode_hex(id.as_str())))
        .chain(unread.iter().cloned())
        .collect()
}

/// One `ft1` line's heart; `None` for any other line.
fn read_time(line: &str) -> Option<(TrackId, i64)> {
    let parts: Vec<&str> = line.split('|').collect();
    if parts.len() != 3 || parts[0] != FORMAT {
        return None;
    }
    let id = kotlin::decode_hex(parts[1])?;
    let at = kotlin::to_long(parts[2])?;
    Some((TrackId::new(id), at))
}

/// One heart a [`FavoriteTimes::move_times`] changed, as it found it: its place among the times
/// (`None`: it had no time), the time, and whether it was a timeless heart passed on by an earlier
/// move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeBefore {
    pub id: String,
    pub place: Option<usize>,
    pub at: Option<i64>,
    pub moved_timeless: bool,
}

/// What a [`FavoriteTimes::move_times`] changed, for [`FavoriteTimes::put_back`]: the survivor and
/// the hearts that left, each as it was, and the survivor's time after the move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimesMove {
    pub survivor: TimeBefore,
    pub survivor_after: Option<i64>,
    pub leaving: Vec<TimeBefore>,
}

impl TimesMove {
    /// The listening history was cleared since the move, and the heart times with it: none of the
    /// times held here may come back. The hearts themselves are put back as hearts without a
    /// time, so their coming back is not stamped as a new heart either.
    pub fn forget_times(&mut self) {
        self.survivor_after = None;
        self.survivor.at = None;
        for t in &mut self.leaving {
            t.at = None;
        }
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
                unread: Vec::new(),
                moved_timeless: HashSet::new(),
            }),
        }
    }

    /// The heart time of every favourite that has one: as the file holds them, or as last read
    /// while it cannot be read (empty when it never could).
    pub fn all(&self) -> LinkedMap<TrackId, i64> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.loaded();
        inner.times.clone().unwrap_or_default()
    }

    /// [added] were hearted at [at_ms], [removed] lost their heart.
    pub fn update(&self, added: &[TrackId], removed: &[TrackId], at_ms: i64) {
        if added.is_empty() && removed.is_empty() {
            return;
        }
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        // Unreadable now: skip this change rather than write a file holding only it.
        inner.change(|map, moved_timeless| {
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
            ((), true)
        });
    }

    /// Transfers the heart time(s) of [hearted_sources] to [survivor] before a file move or a
    /// duplicate merge: the survivor keeps the earliest time, and a timeless one stays timeless.
    /// Gives what it changed (the desktop's own, for a merge's undo); `None` when nothing was
    /// moved or the file cannot be read.
    pub fn move_times(&self, hearted_sources: &[TrackId], survivor: &TrackId) -> Option<TimesMove> {
        let leaving: Vec<&TrackId> = hearted_sources
            .iter()
            .filter(|id| *id != survivor)
            .collect();
        if leaving.is_empty() {
            return None;
        }
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.change(|map, moved_timeless| {
            let before = |map: &LinkedMap<TrackId, i64>,
                          timeless: &HashSet<TrackId>,
                          id: &TrackId| TimeBefore {
                id: id.as_str().to_owned(),
                place: map.keys().position(|k| k == id),
                at: map.get(id).copied(),
                moved_timeless: timeless.contains(id),
            };
            let mut record = TimesMove {
                survivor: before(map, moved_timeless, survivor),
                survivor_after: None,
                leaving: leaving
                    .iter()
                    .map(|id| before(map, moved_timeless, id))
                    .collect(),
            };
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
                record.survivor_after = Some(earliest);
                (record, true)
            } else {
                if !map.contains_key(survivor) {
                    moved_timeless.insert(survivor.clone());
                }
                (record, false)
            }
        })
    }

    /// Undoes a [`move_times`](Self::move_times): the hearts that left get their times back in
    /// their places, and the survivor its own time, each only where the move's result still
    /// stands (a heart given or taken since keeps its time). A heart that left without a time is
    /// remembered as timeless again, so that its coming back is not stamped as a new heart.
    /// Whether everything was put back.
    pub fn put_back(&self, record: &TimesMove) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner
            .change(|map, moved_timeless| {
                let mut whole = true;
                let survivor = TrackId::new(&record.survivor.id);
                if map.get(&survivor).copied() == record.survivor_after.or(record.survivor.at) {
                    match record.survivor.at {
                        Some(at) => {
                            map.insert(survivor.clone(), at);
                        }
                        None => {
                            map.remove(&survivor);
                        }
                    }
                    if record.survivor.moved_timeless {
                        moved_timeless.insert(survivor);
                    } else {
                        moved_timeless.remove(&survivor);
                    }
                } else {
                    whole = false;
                }
                let mut leaving: Vec<&TimeBefore> = record.leaving.iter().collect();
                leaving.sort_by_key(|t| t.place);
                for t in leaving {
                    let id = TrackId::new(&t.id);
                    if map.contains_key(&id) {
                        whole = false;
                        continue;
                    }
                    match (t.at, t.place) {
                        (Some(at), Some(place)) => {
                            map.insert_at(place, id, at);
                        }
                        _ => {
                            moved_timeless.insert(id);
                        }
                    }
                }
                (whole, true)
            })
            .unwrap_or(false)
    }

    /// Forgets the times read (every use reads the file again anyway; this only drops what
    /// [`all`](Self::all) would show while the file cannot be read). What a duplicate
    /// merge's [`move_times`](Self::move_times) remembers of the timeless hearts it passed on is
    /// kept: it is about hearts the favourites list has not caught up with yet, not about the
    /// file, and a merge (which writes the file through this same store) moves the same number.
    pub fn reload(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.times = None;
        inner.unread.clear();
    }

    /// The file was emptied by another writer clearing the listening history (the player): the
    /// times read, the lines kept and what a merge remembers of timeless hearts are forgotten
    /// as [`clear`](Self::clear) forgets them, and nothing is written (the next use reads the
    /// file as it is now).
    pub fn cleared_elsewhere(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.times = None;
        inner.unread.clear();
        inner.moved_timeless.clear();
    }

    /// Forgets every heart time, here and in the file (part of clearing the listening history).
    pub fn clear(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.times = Some(LinkedMap::new());
        inner.unread.clear();
        inner.moved_timeless.clear();
        let _ = inner.store.write(&[]);
    }
}
