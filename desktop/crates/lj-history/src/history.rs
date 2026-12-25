// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The device's listening record (port of `ListeningHistory.kt`): the log loaded once, held in
//! memory, appended write-through, with per-track counters kept beside it.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::error::{Error, Result};
use crate::kotlin;
use crate::linked::LinkedMap;
use crate::normalization::{self, join, listen_end, marks_log_start, resumed_end, resumes};
use crate::types::{is_later_format, saturating_duration_add, ListenEvent, TrackId, TrackStats};

/// Append-only line store behind [ListeningHistory]; called only under the history's own lock.
pub trait HistoryStore: Send {
    /// Appends one line durably (the store frames it).
    fn append(&mut self, line: &str) -> io::Result<()>;

    /// After an [append](Self::append) that failed: hands the lines it left in the log all the
    /// same to [consume] (its line whole when only the sync failed, or a part of it), without
    /// reading the rest of the log. The default is for a store whose failed append adds nothing.
    fn read_failed_append(&mut self, _consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        Ok(())
    }

    /// Hands every line to [consume] in order.
    fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()>;

    /// Replaces the whole log with [lines] as one step.
    fn replace_all(&mut self, lines: &mut dyn Iterator<Item = String>) -> io::Result<()> {
        self.clear()?;
        for line in lines {
            self.append(&line)?;
        }
        Ok(())
    }

    /// [replace_all](Self::replace_all), unless the log holds what this store has not read or
    /// written itself (another writer added to it or replaced it since): then nothing is written
    /// and the answer is false, and the history reads the log again before it rewrites it. The
    /// default is for a store no one else writes, and always writes.
    fn replace_all_if_unchanged(
        &mut self,
        lines: &mut dyn Iterator<Item = String>,
    ) -> io::Result<bool> {
        self.replace_all(lines).map(|()| true)
    }

    /// Removes the whole log.
    fn clear(&mut self) -> io::Result<()>;
}

/// Per-track counters over the log, fed one line at a time in log order. A resumed half is folded
/// into the listen it continues: it adds its listening time, and the listen is a skip or a
/// completion as the two halves together are.
#[derive(Clone, Default)]
struct ListenCounts {
    stats: LinkedMap<TrackId, TrackStats>,
    /// The listen the last line belongs to (both halves joined), and where it ended.
    last: Option<ListenEvent>,
    last_end: i64,
}

impl ListenCounts {
    fn new() -> Self {
        ListenCounts {
            stats: LinkedMap::new(),
            last: None,
            last_end: i64::MIN,
        }
    }

    fn add(&mut self, event: &ListenEvent) {
        if let Some(previous) = &self.last {
            if let Some(counted) = self.stats.get(&previous.track_id).copied() {
                if resumes(previous, self.last_end, event) {
                    let whole = join(previous, event);
                    let no_longer_skipped = previous.skipped && !whole.skipped;
                    let updated = TrackStats {
                        completions: counted.completions
                            + i32::from(whole.completed && !previous.completed),
                        skips: counted.skips - i32::from(no_longer_skipped),
                        total_played_ms: saturating_duration_add(
                            counted.total_played_ms,
                            event.listened_ms.unwrap_or(0).max(0),
                        ),
                        listens: counted.listens + i32::from(no_longer_skipped),
                        last_played_at_ms: counted.last_played_at_ms.max(event.started_at_ms),
                        last_listened_at_ms: if whole.skipped {
                            counted.last_listened_at_ms
                        } else {
                            counted.last_listened_at_ms.max(event.started_at_ms)
                        },
                        ..counted
                    };
                    self.stats.insert(previous.track_id.clone(), updated);
                    self.last_end = resumed_end(event);
                    self.last = Some(whole);
                    return;
                }
            }
        }
        aggregate(&mut self.stats, event);
        self.last = Some(event.clone());
        self.last_end = listen_end(event);
    }
}

fn aggregate(stats: &mut LinkedMap<TrackId, TrackStats>, event: &ListenEvent) {
    let previous = stats.get(&event.track_id).copied().unwrap_or_default();
    let next = TrackStats {
        plays: previous.plays + 1,
        completions: previous.completions + i32::from(event.completed),
        skips: previous.skips + i32::from(event.skipped),
        total_played_ms: saturating_duration_add(
            previous.total_played_ms,
            event.effective_listened_ms().max(0),
        ),
        last_played_at_ms: previous.last_played_at_ms.max(event.started_at_ms),
        listens: previous.listens + i32::from(!event.skipped),
        last_listened_at_ms: if event.skipped {
            previous.last_listened_at_ms
        } else {
            previous.last_listened_at_ms.max(event.started_at_ms)
        },
    };
    stats.insert(event.track_id.clone(), next);
}

/// A listen read from a line of a format later than v6, and that line, unknown fields and all.
struct NewerLine {
    event: Arc<ListenEvent>,
    line: Box<str>,
}

struct Inner<S> {
    store: S,
    loaded: bool,
    events: Vec<Arc<ListenEvent>>,
    aggregates: ListenCounts,
    /// The lines that are no listen to this build, in log order (see [ListeningHistory]).
    unread: Vec<Box<str>>,
    /// The listens read from a later format's line, with their lines (see [ListeningHistory]).
    newer: Vec<NewerLine>,
}

/// The listening history (`DefaultListeningHistory`): loads the log once, keeps events in memory,
/// appends write-through. Every method takes the one lock, so a listen recorded while a merge
/// writes waits for it instead of being overwritten.
///
/// Nothing the log holds is lost by a rewrite ([replace](Self::replace), [merge](Self::merge),
/// [move_listens](Self::move_listens)), though this build may not understand it:
///
/// * A line this build cannot read (damaged, edited by hand, a later format that is not an
///   extension of v6) is no listen here and is never fatal. It is kept as it was read and written
///   back by every rewrite, all such lines first, in the order they had, before every listen. First
///   because the log is read oldest first: there such a line counts as an old listen to a later
///   build that can read it, not as the latest one, and its place does not hang on listens the
///   rewrite may move or drop. New listens are still appended at the end. A torn last line (a crash
///   in the middle of an append) is such a line too: the next append starts on a line of its own,
///   and a rewrite moves the fragment to the front as a whole line.
/// * A line of a format later than v6 is read as its v6 fields (later formats only append). While
///   the listen stands (the same listen, or one equal to it built again) its line is written back
///   verbatim, unknown fields included. Given to another track (a duplicates merge, or its undo)
///   it keeps the line with only the track field changed: that field is the track in every format
///   from v2 on, and the unknown fields belong to the listen, which is the same listen. A listen
///   the rewrite drops goes with its line; one whose other fields the rewrite changes (no rewrite
///   here does) is written anew in this build's format.
/// * Only [clear](Self::clear), which removes the history on purpose, removes such lines.
///
/// A log with no such line (the usual case) holds nothing more than its listens.
pub struct ListeningHistory<S: HistoryStore> {
    inner: Mutex<Inner<S>>,
    watchers: Mutex<Vec<ChangeWatch>>,
}

/// Told after each change of the log (a listen recorded, a merge or a replacement written, the
/// log cleared or read again), on the thread that changed it and outside the history's lock,
/// until it answers false: then it is dropped. The phone's `historyRevision` (AppGraph.kt:193),
/// which advances with each listen recorded and each import.
pub type ChangeWatch = Box<dyn FnMut() -> bool + Send>;

fn first_plausible_start_ms(events: &[Arc<ListenEvent>]) -> Option<i64> {
    let mut first = i64::MAX;
    for event in events {
        let start = event.started_at_ms;
        if start < first && marks_log_start(event) {
            first = start;
        }
    }
    (first != i64::MAX).then_some(first)
}

impl<S: HistoryStore> ListeningHistory<S> {
    pub fn new(store: S) -> Self {
        ListeningHistory {
            inner: Mutex::new(Inner {
                store,
                loaded: false,
                events: Vec::new(),
                aggregates: ListenCounts::new(),
                unread: Vec::new(),
                newer: Vec::new(),
            }),
            watchers: Mutex::new(Vec::new()),
        }
    }

    /// Calls `watch` after every change of the log from now on (see [`ChangeWatch`]).
    pub fn watch(&self, watch: ChangeWatch) {
        self.watchers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(watch);
    }

    fn changed(&self) {
        self.watchers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain_mut(|watch| watch());
    }

    fn lock(&self) -> MutexGuard<'_, Inner<S>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs [f] on the store under the history's lock (tests and diagnostics).
    pub fn with_store<T>(&self, f: impl FnOnce(&mut S) -> T) -> T {
        f(&mut self.lock().store)
    }

    fn loaded(&self) -> Result<MutexGuard<'_, Inner<S>>> {
        let mut inner = self.lock();
        if !inner.loaded {
            read_log(&mut inner)?;
        }
        Ok(inner)
    }

    /// Appends one finished listening session. Published only once it is in the log: after an
    /// append that failed, what it left there all the same (a line written, then not synced) is,
    /// so that a caller that tries again can see whether the listen is there. The append's error
    /// is returned either way.
    pub fn record(&self, event: ListenEvent) -> Result<()> {
        let appended = {
            let mut inner = self.loaded()?;
            let appended = inner.store.append(&event.serialize());
            if appended.is_ok() {
                inner.aggregates.add(&event);
                inner.events.push(Arc::new(event));
            } else if !take_failed_append(&mut inner) {
                return appended.map_err(Error::Io);
            }
            appended
        };
        self.changed();
        appended.map_err(Error::Io)
    }

    /// Per-track aggregates over the whole log, in order of each track's first line; a copy.
    pub fn stats(&self) -> Result<LinkedMap<TrackId, TrackStats>> {
        Ok(self.loaded()?.aggregates.stats.clone())
    }

    /// The most recent [limit] events, newest first.
    pub fn recent_events(&self, limit: usize) -> Result<Vec<Arc<ListenEvent>>> {
        let inner = self.loaded()?;
        let take = limit.min(inner.events.len());
        Ok(inner.events[inner.events.len() - take..]
            .iter()
            .rev()
            .cloned()
            .collect())
    }

    /// The complete log, oldest first (shared events, a new list).
    pub fn all_events(&self) -> Result<Vec<Arc<ListenEvent>>> {
        Ok(self.loaded()?.events.clone())
    }

    /// When listening began: the earliest start that [marks_log_start], wherever it sits.
    pub fn first_listen_at_ms(&self) -> Result<Option<i64>> {
        Ok(first_plausible_start_ms(&self.loaded()?.events))
    }

    /// Replaces the complete log with [events], oldest first (local backup restore). The lines this
    /// build cannot read stay (see [ListeningHistory]), those another writer added meanwhile
    /// included (the log is read again first, as for [merge](Self::merge)). The listens are
    /// [events], as asked: a listen another writer recorded meanwhile is replaced like the rest.
    pub fn replace(&self, events: Vec<ListenEvent>) -> Result<()> {
        self.replace_shared(events.into_iter().map(Arc::new).collect())
    }

    /// [replace](Self::replace) with listens made shared already.
    pub fn replace_shared(&self, mut replacement: Vec<Arc<ListenEvent>>) -> Result<()> {
        let (written, reread) = {
            let mut inner = self.loaded()?;
            let mut reread = false;
            let mut tries = 0;
            let written = loop {
                match write_all(&mut inner, replacement) {
                    Ok(Written::Done) => break Ok(()),
                    Ok(Written::Changed(back)) => {
                        replacement = back;
                        if let Err(error) = read_again(&mut inner, &mut tries) {
                            break Err(error);
                        }
                        reread = true;
                    }
                    Err(error) => break Err(error),
                }
            };
            (written, reread)
        };
        if written.is_ok() || reread {
            self.changed();
        }
        written
    }

    /// Folds [imported] into the log and persists the result as one indivisible update.
    ///
    /// [combine] receives the current log and [imported], both oldest first, and returns the
    /// replacement, or `None` when nothing changed (then nothing is written; the Kotlin contract's
    /// "returns the very list it was handed"). A replacement longer than [max_events] is refused
    /// before the store is touched. Returns the number of events the log holds afterwards.
    ///
    /// When another writer changed the log since it was read (a second copy of the program on a
    /// data folder whose lock the system cannot keep), the store refuses the rewrite: the log is
    /// read again, with what the other writer added, and [combine] is called again on it. Only the
    /// last call's answer counts, so [combine] must compute it from its arguments alone. After a
    /// few such rounds in a row the merge gives up with an error and writes nothing.
    pub fn merge(
        &self,
        imported: &[Arc<ListenEvent>],
        max_events: usize,
        mut combine: impl FnMut(
            &[Arc<ListenEvent>],
            &[Arc<ListenEvent>],
        ) -> Option<Vec<Arc<ListenEvent>>>,
    ) -> Result<usize> {
        let written = {
            let mut inner = self.loaded()?;
            let mut reread = false;
            let mut tries = 0;
            let written = loop {
                let Some(merged) = combine(&inner.events, imported) else {
                    break Ok(None);
                };
                if merged.len() > max_events {
                    break Err(Error::TooManyEvents {
                        held: merged.len(),
                        max: max_events,
                    });
                }
                let held = merged.len();
                match write_all(&mut inner, merged) {
                    Ok(Written::Done) => break Ok(Some(held)),
                    Ok(Written::Changed(_)) => {
                        if let Err(error) = read_again(&mut inner, &mut tries) {
                            break Err(error);
                        }
                        reread = true;
                    }
                    Err(error) => break Err(error),
                }
            };
            let held_now = inner.events.len();
            (written, reread, held_now)
        };
        let (written, reread, held_now) = written;
        if reread || matches!(written, Ok(Some(_))) {
            self.changed();
        }
        written.map(|held| held.unwrap_or(held_now))
    }

    /// Drops the copy in memory: the log is read from its store again at its next use. For a log
    /// replaced from outside (a local backup restored over it).
    pub fn reload(&self) {
        {
            let mut inner = self.lock();
            inner.loaded = false;
            inner.events = Vec::new();
            inner.aggregates = ListenCounts::new();
            inner.unread = Vec::new();
            inner.newer = Vec::new();
        }
        self.changed();
    }

    /// Removes the complete local listening history, on disk and in memory, the lines this build
    /// cannot read included.
    pub fn clear(&self) -> Result<()> {
        {
            let mut inner = self.loaded()?;
            inner.store.clear()?;
            inner.events.clear();
            inner.aggregates = ListenCounts::new();
            inner.unread = Vec::new();
            inner.newer = Vec::new();
        }
        self.changed();
        Ok(())
    }

    /// Gives every listen of the tracks [from] to the track [to] (merging duplicate copies, issue
    /// #40) and says how many moved. Each listen keeps its place, time and length. A log with no
    /// such listen is not written.
    pub fn move_listens(&self, from: &HashSet<TrackId>, to: &TrackId) -> Result<usize> {
        let leaving: HashSet<&TrackId> = from.iter().filter(|id| *id != to).collect();
        if leaving.is_empty() {
            return Ok(0);
        }
        let mut moved = 0;
        self.merge(&[], usize::MAX, |existing, _| {
            moved = existing
                .iter()
                .filter(|e| leaving.contains(&e.track_id))
                .count();
            if moved == 0 {
                return None;
            }
            Some(
                existing
                    .iter()
                    .map(|e| {
                        if leaving.contains(&e.track_id) {
                            Arc::new(ListenEvent {
                                track_id: to.clone(),
                                ..(**e).clone()
                            })
                        } else {
                            Arc::clone(e)
                        }
                    })
                    .collect(),
            )
        })?;
        Ok(moved)
    }

    /// The most recent [limit] lines as listens, newest first, with a playback paused and resumed
    /// across a trip to the background read as the one listen it was (what SMART and For You read).
    pub fn recent_listens(&self, limit: usize) -> Result<Vec<Arc<ListenEvent>>> {
        let mut recent = self.recent_events(limit)?;
        recent.reverse();
        let mut joined = normalization::join_resumed(&recent);
        joined.reverse();
        Ok(joined)
    }
}

/// Reads lines of a log as [ListenEvent::parse] does, each song's id (and each shuffle mode and
/// parent) kept once however many listens name it.
#[derive(Default)]
pub struct ListenReader {
    ids: HashSet<Arc<str>>,
    texts: HashSet<Arc<str>>,
}

impl ListenReader {
    pub fn read(&mut self, line: &str) -> Option<ListenEvent> {
        let mut intern_id = |id: &str| TrackId(intern(&mut self.ids, id));
        let mut intern_text = |text: &str| intern(&mut self.texts, text);
        ListenEvent::parse_interned(line, &mut intern_id, &mut intern_text)
    }
}

/// Reads the whole log into [inner], replacing what it held; a failed read leaves it as it was.
fn read_log<S: HistoryStore>(inner: &mut Inner<S>) -> io::Result<()> {
    // Lines are parsed as they are read, and each song's id (and each shuffle mode and parent) is
    // kept once.
    let mut parsed: Vec<Arc<ListenEvent>> = Vec::new();
    let mut folded = ListenCounts::new();
    let mut reader = ListenReader::default();
    let mut unread: Vec<Box<str>> = Vec::new();
    let mut newer: Vec<NewerLine> = Vec::new();
    inner.store.read_each(&mut |line| match reader.read(line) {
        Some(event) => {
            folded.add(&event);
            let event = Arc::new(event);
            if is_later_format(line) {
                newer.push(NewerLine {
                    event: Arc::clone(&event),
                    line: Box::from(line),
                });
            }
            parsed.push(event);
        }
        None if line.trim().is_empty() => {}
        None => unread.push(Box::from(line)),
    })?;
    inner.events = parsed;
    inner.aggregates = folded;
    inner.unread = unread;
    inner.newer = newer;
    inner.loaded = true;
    Ok(())
}

/// Adds to memory the lines a failed append left in the log, read as [read_log] reads them;
/// whether there was a listen among them. When they cannot be read, memory stays as it was.
fn take_failed_append<S: HistoryStore>(inner: &mut Inner<S>) -> bool {
    let mut lines: Vec<String> = Vec::new();
    let read = inner
        .store
        .read_failed_append(&mut |line| lines.push(line.to_owned()));
    if read.is_err() {
        return false;
    }
    let before = inner.events.len();
    let mut reader = ListenReader::default();
    for line in lines {
        match reader.read(&line) {
            Some(event) => {
                inner.aggregates.add(&event);
                let event = Arc::new(event);
                if is_later_format(&line) {
                    inner.newer.push(NewerLine {
                        event: Arc::clone(&event),
                        line: line.into_boxed_str(),
                    });
                }
                inner.events.push(event);
            }
            None if line.trim().is_empty() => {}
            None => inner.unread.push(line.into_boxed_str()),
        }
    }
    inner.events.len() > before
}

/// Rounds of "the log changed meanwhile, read it again" one rewrite goes through before it gives
/// up. Another writer appends a listen every few minutes at most and a rewrite takes well under a
/// second, so a second round already is rare; four in a row means something keeps rewriting it.
const REWRITE_ROUNDS: usize = 4;

/// After the store refused a rewrite because the log changed meanwhile: reads it again, or gives
/// up once [REWRITE_ROUNDS] are used.
fn read_again<S: HistoryStore>(inner: &mut Inner<S>, rounds: &mut usize) -> Result<()> {
    *rounds += 1;
    if *rounds >= REWRITE_ROUNDS {
        return Err(Error::Io(io::Error::other(
            "the listening history kept being changed by another writer while it was rewritten; \
             nothing was written",
        )));
    }
    read_log(inner)?;
    Ok(())
}

/// What [write_all] did.
enum Written {
    Done,
    /// The log changed since it was read: nothing was written, and here is the replacement back.
    Changed(Vec<Arc<ListenEvent>>),
}

fn intern(pool: &mut HashSet<Arc<str>>, value: &str) -> Arc<str> {
    if let Some(shared) = pool.get(value) {
        return Arc::clone(shared);
    }
    let shared: Arc<str> = Arc::from(value);
    pool.insert(Arc::clone(&shared));
    shared
}

/// Publishes [replacement] to the store and then to memory; a failed write, or one the store
/// refused because the log changed meanwhile, leaves memory as it was. The lines this build cannot
/// read go first, and a later format's line stands for its listen (see [ListeningHistory]).
fn write_all<S: HistoryStore>(
    inner: &mut Inner<S>,
    replacement: Vec<Arc<ListenEvent>>,
) -> Result<Written> {
    let mut aggregates = ListenCounts::new();
    for event in &replacement {
        aggregates.add(event);
    }
    let Inner {
        store,
        unread,
        newer,
        ..
    } = inner;
    // Lines are serialized as the store asks for them.
    let newer = if unread.is_empty() && newer.is_empty() {
        if !store.replace_all_if_unchanged(&mut replacement.iter().map(|e| e.serialize()))? {
            return Ok(Written::Changed(replacement));
        }
        Vec::new()
    } else {
        let mut kept = kept_newer_lines(newer, &replacement);
        let written = store.replace_all_if_unchanged(
            &mut unread.iter().map(|line| line.to_string()).chain(
                replacement.iter().enumerate().map(|(i, e)| {
                    kept.get(&i)
                        .map_or_else(|| e.serialize(), |line| line.to_string())
                }),
            ),
        )?;
        if !written {
            return Ok(Written::Changed(replacement));
        }
        let mut indices: Vec<usize> = kept.keys().copied().collect();
        indices.sort_unstable();
        indices
            .into_iter()
            .filter_map(|i| {
                kept.remove(&i).map(|line| NewerLine {
                    event: Arc::clone(&replacement[i]),
                    line,
                })
            })
            .collect()
    };
    inner.newer = newer;
    inner.events = replacement;
    inner.aggregates = aggregates;
    Ok(Written::Done)
}

/// Which listens of [replacement] (by index) are written as the later format's line they were read
/// from: the same shared listen first; then a listen built again with every field equal but
/// perhaps the track, whose line then gets the new track ([with_track]), or the place it was left
/// at, which a backup does not carry. Each line stands for one listen at most.
fn kept_newer_lines(
    newer: &[NewerLine],
    replacement: &[Arc<ListenEvent>],
) -> HashMap<usize, Box<str>> {
    let mut kept: HashMap<usize, Box<str>> = HashMap::new();
    if newer.is_empty() {
        return kept;
    }
    let by_identity: HashMap<*const ListenEvent, usize> = newer
        .iter()
        .enumerate()
        .map(|(n, kept)| (Arc::as_ptr(&kept.event), n))
        .collect();
    let mut used = vec![false; newer.len()];
    for (i, event) in replacement.iter().enumerate() {
        if let Some(&n) = by_identity.get(&Arc::as_ptr(event)) {
            if !used[n] {
                used[n] = true;
                kept.insert(i, newer[n].line.clone());
            }
        }
    }
    let mut by_time: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (n, line) in newer.iter().enumerate().filter(|(n, _)| !used[*n]) {
        by_time
            .entry((line.event.started_at_ms, line.event.played_ms))
            .or_default()
            .push(n);
    }
    if by_time.is_empty() {
        return kept;
    }
    for (i, event) in replacement.iter().enumerate() {
        if kept.contains_key(&i) {
            continue;
        }
        let Some(candidates) = by_time.get_mut(&(event.started_at_ms, event.played_ms)) else {
            continue;
        };
        let Some(at) = candidates
            .iter()
            .position(|&n| equal_but_the_track(&newer[n].event, event))
        else {
            continue;
        };
        let n = candidates.remove(at);
        let read = &newer[n];
        let line = if read.event.track_id == event.track_id {
            read.line.clone()
        } else {
            with_track(&read.line, &event.track_id)
        };
        kept.insert(i, line);
    }
    kept
}

fn equal_but_the_track(read: &ListenEvent, written: &ListenEvent) -> bool {
    let ListenEvent {
        track_id: _,
        started_at_ms,
        played_ms,
        track_duration_ms,
        completed,
        skipped,
        shuffle_mode,
        listened_ms,
        origin,
        left_at_ms,
    } = written;
    read.started_at_ms == *started_at_ms
        && read.played_ms == *played_ms
        && read.track_duration_ms == *track_duration_ms
        && read.completed == *completed
        && read.skipped == *skipped
        && read.shuffle_mode == *shuffle_mode
        && read.listened_ms == *listened_ms
        && read.origin == *origin
        && (left_at_ms.is_none() || read.left_at_ms == *left_at_ms)
}

/// [line] with its second field, the hex-escaped track id, now [track]'s. A later format's line
/// that was read holds at least fourteen fields.
fn with_track(line: &str, track: &TrackId) -> Box<str> {
    let mut fields = line.splitn(3, '|');
    let (Some(version), Some(_), Some(rest)) = (fields.next(), fields.next(), fields.next()) else {
        return Box::from(line);
    };
    format!("{version}|{}|{rest}", kotlin::encode_hex(track.as_str())).into_boxed_str()
}

/// A [HistoryStore] in memory (tests, and a history kept off while recording is disabled).
#[derive(Clone, Debug, Default)]
pub struct MemoryHistoryStore {
    pub lines: Arc<Mutex<Vec<String>>>,
}

impl MemoryHistoryStore {
    pub fn new(lines: Vec<String>) -> Self {
        MemoryHistoryStore {
            lines: Arc::new(Mutex::new(lines)),
        }
    }

    pub fn snapshot(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl HistoryStore for MemoryHistoryStore {
    fn append(&mut self, line: &str) -> io::Result<()> {
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(line.to_owned());
        Ok(())
    }

    fn read_each(&mut self, consume: &mut dyn FnMut(&str)) -> io::Result<()> {
        let lines = self.snapshot();
        lines.iter().for_each(|line| consume(line));
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        Ok(())
    }
}

/// Counts of the events per track id, used by tests that compare a reload with the live history.
pub fn count_by_track(events: &[Arc<ListenEvent>]) -> HashMap<TrackId, usize> {
    let mut counts = HashMap::new();
    for event in events {
        *counts.entry(event.track_id.clone()).or_insert(0) += 1;
    }
    counts
}
