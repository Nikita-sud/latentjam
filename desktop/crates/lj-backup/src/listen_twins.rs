// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/LocalBackup.kt — withUnknownListens; app/sync/SyncListens.kt — listenKey,
// ListenTwins; app/ListenBrainzImport.kt — doubleScrobbleWindow.

//! Which listens of a backup the log does not hold yet, when either may have a listen in another
//! form: counted for another copy of the song, or heard in LatentJam on one side and imported on the
//! other, which got it from a scrobbler. The rule is the importer's: of an imported listen and one
//! heard in the app within two minutes the latter stays, and of two imported ones that are too close
//! to be two plays the more exact, then the earlier.
//!
//! Listens that stand side by side in one log are not compared: what it holds, it holds for a
//! reason (a repeat of a short song, cut to the minute). Two heard in the app are never one, unless
//! they are the same listen.

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use lj_history::{ListenEvent, TrackId};
use lj_library::TrackDescriptor;

use crate::kt::normalized_identity;

/// How close an imported listen may start to one heard in the app and still be it
/// (`IN_APP_WINDOW_MS`).
const IN_APP_WINDOW_MS: i64 = 2 * 60_000;
/// How close two imported listens may start and still be one submitted twice
/// (`DOUBLE_SCROBBLE_MS`).
const DOUBLE_SCROBBLE_MS: i64 = 120_000;
const MINUTE_MS: i64 = 60_000;

/// `existing`, then those of `imported` that are not in it, without the listens that are another
/// form of one of the other side. Those of `imported` are made one at a time, so a log brought back
/// to its device is not held a second time.
pub(crate) fn union(
    existing: &[Arc<ListenEvent>],
    imported: impl Iterator<Item = ListenEvent>,
    tracks: &[TrackDescriptor],
) -> Vec<Arc<ListenEvent>> {
    let mut songs = Songs::new(tracks);
    // Each listen of the log, and whether the backup has it too.
    let mut known: HashMap<Listen, bool> = HashMap::with_capacity(existing.len());
    for event in existing {
        known
            .entry(songs.listen(Arc::clone(event)))
            .or_insert(false);
    }
    let mut arriving: Vec<Listen> = Vec::new();
    for event in imported {
        let listen = songs.listen(Arc::new(event));
        match known.get_mut(&listen) {
            Some(shared) => *shared = true,
            None => arriving.push(listen),
        }
    }
    if arriving.is_empty() {
        return existing.to_vec();
    }

    // Only what the other side may have in another form: listens of a song that arrives, and none
    // that both sides hold.
    let mut arrives = vec![false; songs.windows.len()];
    for listen in &arriving {
        arrives[listen.song] = true;
    }
    let mut twins = Twins::default();
    for (index, event) in existing.iter().enumerate() {
        let listen = songs.listen(Arc::clone(event));
        if arrives[listen.song] && known.get(&listen) != Some(&true) {
            twins.add(HELD, index, &listen);
        }
    }
    drop(known);
    for (index, listen) in arriving.iter().enumerate() {
        twins.add(ARRIVING, index, listen);
    }
    let [held_gone, arriving_gone] = twins.gone([existing.len(), arriving.len()], &songs.windows);

    let mut out = Vec::with_capacity(existing.len() + arriving.len());
    out.extend(
        existing
            .iter()
            .zip(&held_gone)
            .filter(|(_, gone)| !**gone)
            .map(|(event, _)| Arc::clone(event)),
    );
    out.extend(
        arriving
            .into_iter()
            .zip(&arriving_gone)
            .filter(|(_, gone)| !**gone)
            .map(|(listen, _)| listen.event),
    );
    out
}

/// A number for each song: copies of one title and artist are one, as for the importer. A track
/// without a title, or one the library does not have, is a song of its own.
struct Songs<'a> {
    tracks: HashMap<&'a str, &'a TrackDescriptor>,
    by_track: HashMap<TrackId, usize>,
    by_name: HashMap<(String, Option<String>), usize>,
    /// By song: how close two imported listens may start and still be one, less than its shortest
    /// copy lasts, so a back-to-back repeat stays two (`doubleScrobbleWindow`).
    windows: Vec<i64>,
}

impl<'a> Songs<'a> {
    fn new(tracks: &'a [TrackDescriptor]) -> Songs<'a> {
        Songs {
            tracks: tracks.iter().map(|t| (t.id.0.as_str(), t)).collect(),
            by_track: HashMap::new(),
            by_name: HashMap::new(),
            windows: Vec::new(),
        }
    }

    fn listen(&mut self, event: Arc<ListenEvent>) -> Listen {
        let song = match self.by_track.get(&event.track_id) {
            Some(&song) => song,
            None => self.number(&event.track_id),
        };
        Listen { event, song }
    }

    fn number(&mut self, id: &TrackId) -> usize {
        let track = self.tracks.get(id.as_str()).copied();
        let next = self.windows.len();
        let song = match track.and_then(|t| normalized_identity(t.title.as_deref())) {
            Some(title) => {
                let artist = normalized_identity(track.and_then(|t| t.artist.as_deref()));
                match self.by_name.entry((title, artist)) {
                    Entry::Occupied(known) => *known.get(),
                    Entry::Vacant(new) => *new.insert(next),
                }
            }
            None => next,
        };
        if song == next {
            self.windows.push(DOUBLE_SCROBBLE_MS);
        }
        if let Some(duration) = track.and_then(|t| t.duration_ms).filter(|&d| d > 0) {
            self.windows[song] = self.windows[song].min(duration - 1);
        }
        self.by_track.insert(id.clone(), song);
        song
    }
}

/// A listen as two logs know it for the same (`listenKey`): the copy of the song it is counted for
/// is not looked at, nor where it was picked. Nor is the track's length, which each side has from
/// its own file; an imported listen has that length for what was played as well, and is told by its
/// second alone.
struct Listen {
    event: Arc<ListenEvent>,
    song: usize,
}

impl Hash for Listen {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.song.hash(state);
        self.event.started_at_ms.hash(state);
    }
}

impl PartialEq for Listen {
    fn eq(&self, other: &Self) -> bool {
        let (a, b) = (&*self.event, &*other.event);
        if self.song != other.song || a.started_at_ms != b.started_at_ms {
            return false;
        }
        match (a.is_imported(), b.is_imported()) {
            (true, true) => true,
            (false, false) => {
                a.played_ms == b.played_ms
                    && a.listened_ms == b.listened_ms
                    && a.completed == b.completed
                    && a.skipped == b.skipped
            }
            _ => false,
        }
    }
}

impl Eq for Listen {}

const HELD: usize = 0;
const ARRIVING: usize = 1;

/// An imported listen that may be another form of one of the other side. In the order the more
/// exact come first (one not cut to the minute), then the earlier, then the device's.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Imported {
    cut_to_minute: bool,
    started_at_ms: i64,
    side: usize,
    index: usize,
    song: usize,
}

/// The listens of both sides that are compared (`ListenTwins`), each side apart.
#[derive(Default)]
struct Twins {
    /// When each song was heard in the app.
    heard: [HashMap<usize, BTreeSet<i64>>; 2],
    imported: Vec<Imported>,
}

impl Twins {
    fn add(&mut self, side: usize, index: usize, listen: &Listen) {
        let started_at_ms = listen.event.started_at_ms;
        if listen.event.is_imported() {
            self.imported.push(Imported {
                cut_to_minute: started_at_ms % MINUTE_MS == 0,
                started_at_ms,
                side,
                index,
                song: listen.song,
            });
        } else {
            self.heard[side]
                .entry(listen.song)
                .or_default()
                .insert(started_at_ms);
        }
    }

    /// Of each side's listens (`counts` of them), which go for one of the other side that stays.
    /// One heard in the app always stays. A listen is looked up among those that stay, never paired
    /// with each: many of one song in one minute cost no more than others.
    fn gone(mut self, counts: [usize; 2], windows: &[i64]) -> [Vec<bool>; 2] {
        let mut gone = counts.map(|count| vec![false; count]);
        let mut staying: [HashMap<usize, BTreeSet<i64>>; 2] = Default::default();
        self.imported.sort_unstable();
        for listen in &self.imported {
            let other = 1 - listen.side;
            let near = |starts: &HashMap<usize, BTreeSet<i64>>, window: i64| {
                starts.get(&listen.song).is_some_and(|starts| {
                    let from = listen.started_at_ms.saturating_sub(window);
                    let until = listen.started_at_ms.saturating_add(window);
                    starts.range(from..=until).next().is_some()
                })
            };
            if near(&self.heard[other], IN_APP_WINDOW_MS)
                || near(&staying[other], windows[listen.song])
            {
                gone[listen.side][listen.index] = true;
            } else {
                staying[listen.side]
                    .entry(listen.song)
                    .or_default()
                    .insert(listen.started_at_ms);
            }
        }
        gone
    }
}
