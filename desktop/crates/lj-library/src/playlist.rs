// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/Playlist.kt (Playlist, PlaylistTrackChange, PlaylistStore, DefaultPlaylists,
// reconcilePlaylistAddedOrder, PlaylistSerializer) and the phones' FilePlaylistStore
// (androidMain/iosMain MusicLibrary.*.kt): one playlist per line of `playlists.txt`.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::kt;
use crate::track::TrackId;

/// A user-made playlist with independent manual and addition orders and an optional private cover.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub track_ids: Vec<String>,
    pub created_at_ms: i64,
    /// The listener asked SMART to keep this playlist's tracks together.
    pub include_in_smart: bool,
    /// App-owned cover token; `None` uses artwork from the tracks.
    pub custom_artwork_ref: Option<String>,
    /// Oldest addition first, independent of the editable `track_ids`; every occurrence.
    pub added_track_ids: Vec<String>,
}

impl Playlist {
    /// Kotlin's constructor defaults: no tracks, created at 0, not in SMART, no cover, and the
    /// addition order equal to `track_ids`.
    pub fn new(id: impl Into<String>, name: impl Into<String>, track_ids: Vec<String>) -> Playlist {
        Playlist {
            id: id.into(),
            name: name.into(),
            added_track_ids: track_ids.clone(),
            track_ids,
            created_at_ms: 0,
            include_in_smart: false,
            custom_artwork_ref: None,
        }
    }
}

/// Exact ordered membership around one durable playlist edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistTrackChange {
    pub before: Vec<TrackId>,
    pub after: Vec<TrackId>,
    pub added_before: Vec<TrackId>,
    pub added_after: Vec<TrackId>,
}

impl PlaylistTrackChange {
    /// Kotlin's defaults: the addition orders equal the manual ones.
    pub fn new(before: Vec<TrackId>, after: Vec<TrackId>) -> PlaylistTrackChange {
        PlaylistTrackChange {
            added_before: before.clone(),
            added_after: after.clone(),
            before,
            after,
        }
    }

    pub fn applied_to(&self, playlist: &Playlist) -> Playlist {
        Playlist {
            track_ids: values(&self.after),
            added_track_ids: values(&self.added_after),
            ..playlist.clone()
        }
    }

    pub fn reverted_in(&self, playlist: &Playlist) -> Playlist {
        Playlist {
            track_ids: values(&self.before),
            added_track_ids: values(&self.added_before),
            ..playlist.clone()
        }
    }
}

fn values(ids: &[TrackId]) -> Vec<String> {
    ids.iter().map(|id| id.0.clone()).collect()
}

fn ids(values: &[String]) -> Vec<TrackId> {
    values.iter().cloned().map(TrackId).collect()
}

/// Whole-list storage; playlists are few and small.
pub trait PlaylistStore: Send {
    fn read(&mut self) -> io::Result<Vec<String>>;
    fn write(&mut self, lines: &[String]) -> io::Result<()>;
}

/// Wall-clock milliseconds, for playlist ids and creation stamps.
pub fn now_millis() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

const UNTITLED: &str = "Untitled playlist";

struct State<S> {
    store: S,
    /// The playlists as the store held them at the last read (within the current call).
    playlists: Vec<Playlist>,
    /// Lines this version cannot read: written back after the readable ones at every save.
    unread: Vec<String>,
}

/// The playlists of a [`PlaylistStore`], written through to it on every change. Duplicate tracks
/// are ignored on add. Every method holds one lock for its whole read-change-write, as the
/// Kotlin mutex does, and reads the store again first: what it changes is what the store holds
/// now, not a copy from an earlier call, so a write made since by anyone else (another
/// instance, a backup restore, a duplicate merge, another copy of the program on a folder the
/// system cannot lock) is kept, never written over. A store that cannot be read is not taken
/// for an empty one: the call fails and nothing is written.
pub struct DefaultPlaylists<S: PlaylistStore> {
    state: Mutex<State<S>>,
    clock: Box<dyn Fn() -> i64 + Send + Sync>,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

impl<S: PlaylistStore> DefaultPlaylists<S> {
    pub fn new(store: S) -> Self {
        DefaultPlaylists::with_clock(store, Box::new(now_millis))
    }

    /// With a clock of the caller's, for tests.
    pub fn with_clock(store: S, clock: Box<dyn Fn() -> i64 + Send + Sync>) -> Self {
        DefaultPlaylists {
            state: Mutex::new(State {
                store,
                playlists: Vec::new(),
                unread: Vec::new(),
            }),
            clock,
        }
    }

    fn locked<T>(&self, f: impl FnOnce(&mut State<S>) -> io::Result<T>) -> io::Result<T> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        load(&mut state)?;
        f(&mut state)
    }

    /// The store itself, e.g. to read back what was written.
    pub fn with_store<T>(&self, f: impl FnOnce(&mut S) -> T) -> T {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        f(&mut state.store)
    }

    pub fn all(&self) -> io::Result<Vec<Playlist>> {
        self.locked(|s| Ok(s.playlists.clone()))
    }

    /// The playlists as the last call read or wrote them; the store is not read.
    pub fn last_read(&self) -> Vec<Playlist> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.playlists.clone()
    }

    /// Whether the last call found lines this version cannot read
    /// ([`holds_unread_playlists`](Self::holds_unread_playlists)); the store is not read.
    pub fn last_read_left_some(&self) -> bool {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        !state.unread.is_empty()
    }

    /// Creates a playlist and its initial membership in one durable write; it goes first.
    pub fn create(&self, name: &str, track_ids: &[TrackId]) -> io::Result<Playlist> {
        self.locked(|s| {
            let mut seen = HashSet::new();
            let tracks: Vec<String> = track_ids
                .iter()
                .map(|t| t.0.clone())
                .filter(|t| !kt::is_blank(t))
                .filter(|t| seen.insert(t.clone()))
                .collect();
            let id = free_new_id(s, (self.clock)());
            let mut created = Playlist::new(id, untitled_or(name), tracks);
            created.created_at_ms = (self.clock)();
            let mut replacement = vec![created.clone()];
            replacement.extend(s.playlists.iter().cloned());
            persist(s, replacement)?;
            Ok(created)
        })
    }

    pub fn rename(&self, id: &str, name: &str) -> io::Result<()> {
        self.locked(|s| {
            if let Some(index) = s.playlists.iter().position(|p| p.id == id) {
                let mut replacement = s.playlists.clone();
                replacement[index].name = untitled_or(name);
                persist(s, replacement)?;
            }
            Ok(())
        })
    }

    pub fn delete(&self, id: &str) -> io::Result<()> {
        self.locked(|s| {
            let replacement: Vec<Playlist> =
                s.playlists.iter().filter(|p| p.id != id).cloned().collect();
            if replacement.len() != s.playlists.len() {
                persist(s, replacement)?;
            }
            Ok(())
        })
    }

    /// Stores a cover reference; `None` or blank restores automatic artwork. `false` when the
    /// playlist is gone.
    pub fn set_artwork(&self, id: &str, artwork_ref: Option<&str>) -> io::Result<bool> {
        self.locked(|s| {
            let Some(index) = s.playlists.iter().position(|p| p.id == id) else {
                return Ok(false);
            };
            let normalized = artwork_ref
                .map(kt::trim)
                .filter(|r| !r.is_empty())
                .map(str::to_string);
            if s.playlists[index].custom_artwork_ref == normalized {
                return Ok(true);
            }
            let mut replacement = s.playlists.clone();
            replacement[index].custom_artwork_ref = normalized;
            persist(s, replacement)?;
            Ok(true)
        })
    }

    /// Moves playlist `id` to `to_index` in the user's ordering; out-of-range indices clamp.
    pub fn move_to(&self, id: &str, to_index: i64) -> io::Result<()> {
        self.locked(|s| {
            let Some(from) = s.playlists.iter().position(|p| p.id == id) else {
                return Ok(());
            };
            let last = s.playlists.len() as i64 - 1;
            let target = to_index.clamp(0, last) as usize;
            if from == target {
                return Ok(());
            }
            let mut reordered = s.playlists.clone();
            let moved = reordered.remove(from);
            reordered.insert(target, moved);
            persist(s, reordered)
        })
    }

    /// Flips whether SMART keeps this playlist's tracks together; the new state.
    pub fn toggle_include_in_smart(&self, id: &str) -> io::Result<bool> {
        self.locked(|s| {
            let Some(index) = s.playlists.iter().position(|p| p.id == id) else {
                return Ok(false);
            };
            let mut replacement = s.playlists.clone();
            replacement[index].include_in_smart = !replacement[index].include_in_smart;
            let state = replacement[index].include_in_smart;
            persist(s, replacement)?;
            Ok(state)
        })
    }

    pub fn add_tracks(&self, id: &str, track_ids: &[TrackId]) -> io::Result<()> {
        self.locked(|s| {
            let Some(index) = s.playlists.iter().position(|p| p.id == id) else {
                return Ok(());
            };
            let existing = &s.playlists[index].track_ids;
            // Seeded with the current contents, so duplicates in this batch are ignored as well.
            let mut seen: HashSet<&str> = existing.iter().map(String::as_str).collect();
            let additions: Vec<String> = track_ids
                .iter()
                .map(|t| t.0.as_str())
                .filter(|t| !kt::is_blank(t))
                .filter(|t| seen.insert(t))
                .map(str::to_string)
                .collect();
            if !additions.is_empty() {
                let mut replacement = s.playlists.clone();
                replacement[index]
                    .track_ids
                    .extend(additions.iter().cloned());
                replacement[index].added_track_ids.extend(additions);
                persist(s, replacement)?;
            }
            Ok(())
        })
    }

    pub fn remove_tracks(
        &self,
        id: &str,
        track_ids: &[TrackId],
    ) -> io::Result<Option<PlaylistTrackChange>> {
        self.locked(|s| {
            let Some(index) = s.playlists.iter().position(|p| p.id == id) else {
                return Ok(None);
            };
            let before = s.playlists[index].track_ids.clone();
            let added_before = s.playlists[index].added_track_ids.clone();
            let removed: HashSet<&str> = track_ids.iter().map(|t| t.0.as_str()).collect();
            let remaining: Vec<String> = before
                .iter()
                .filter(|t| !removed.contains(t.as_str()))
                .cloned()
                .collect();
            let added_after: Vec<String> = added_before
                .iter()
                .filter(|t| !removed.contains(t.as_str()))
                .cloned()
                .collect();
            if remaining.len() != before.len() {
                let mut replacement = s.playlists.clone();
                replacement[index].track_ids = remaining.clone();
                replacement[index].added_track_ids = added_after.clone();
                persist(s, replacement)?;
            }
            Ok(Some(PlaylistTrackChange {
                before: ids(&before),
                after: ids(&remaining),
                added_before: ids(&added_before),
                added_after: ids(&added_after),
            }))
        })
    }

    pub fn remove_track(
        &self,
        id: &str,
        track_id: &TrackId,
    ) -> io::Result<Option<PlaylistTrackChange>> {
        self.remove_tracks(id, std::slice::from_ref(track_id))
    }

    /// Atomic edit of the manual order: only when the playlist still holds `expected` (and, when
    /// given, the addition order `expected_added_order`). Both addition-order arguments are given
    /// or neither (an `InvalidInput` error otherwise, as Kotlin's `require`).
    pub fn replace_tracks_if_unchanged(
        &self,
        id: &str,
        expected: &[TrackId],
        replacement: &[TrackId],
        expected_added_order: Option<&[TrackId]>,
        replacement_added_order: Option<&[TrackId]>,
    ) -> io::Result<bool> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if expected_added_order.is_none() != replacement_added_order.is_none() {
            return Err(invalid("both addition orders or neither"));
        }
        load(&mut state)?;
        let s = &mut *state;
        let Some(index) = s.playlists.iter().position(|p| p.id == id) else {
            return Ok(false);
        };
        let expected_values = values(expected);
        if s.playlists[index].track_ids != expected_values {
            return Ok(false);
        }
        if let Some(order) = expected_added_order {
            if s.playlists[index].added_track_ids != values(order) {
                return Ok(false);
            }
        }
        let replacement_values: Vec<String> = replacement
            .iter()
            .map(|t| t.0.clone())
            .filter(|t| !kt::is_blank(t))
            .collect();
        let added = match replacement_added_order {
            Some(order) => {
                let added = values(order);
                if counts(&added) != counts(&replacement_values) {
                    return Err(invalid("the addition order must hold the same tracks"));
                }
                added
            }
            None => reconcile_playlist_added_order(
                &s.playlists[index].added_track_ids,
                &replacement_values,
            ),
        };
        if replacement_values != expected_values || added != s.playlists[index].added_track_ids {
            let mut changed = s.playlists.clone();
            changed[index].track_ids = replacement_values;
            changed[index].added_track_ids = added;
            persist(s, changed)?;
        }
        Ok(true)
    }

    /// Undo restores both sequences and rejects concurrent changes to either of them.
    pub fn restore_tracks_if_unchanged(
        &self,
        id: &str,
        change: &PlaylistTrackChange,
    ) -> io::Result<bool> {
        self.replace_tracks_if_unchanged(
            id,
            &change.after,
            &change.before,
            Some(&change.added_after),
            Some(&change.added_before),
        )
    }

    /// Puts a deleted playlist back as it was at `index` (clamped); nothing changes when one with
    /// its id is there already. Whether the playlist is in the list now.
    pub fn restore(&self, playlist: &Playlist, index: i64) -> io::Result<bool> {
        self.locked(|s| {
            if s.playlists.iter().all(|p| p.id != playlist.id) {
                let restored = normalized_for_restore(playlist)?;
                let mut replacement = s.playlists.clone();
                let at = index.clamp(0, replacement.len() as i64) as usize;
                replacement.insert(at, restored);
                persist(s, replacement)?;
            }
            Ok(true)
        })
    }

    /// Replaces all user playlists in one durable write (a backup restore).
    pub fn replace_all(&self, playlists: &[Playlist]) -> io::Result<()> {
        self.locked(|s| replace_locked(s, playlists))
    }

    /// Replaces the playlists with what `transform` makes of them, as one step under the lock.
    pub fn update(&self, transform: impl FnOnce(Vec<Playlist>) -> Vec<Playlist>) -> io::Result<()> {
        self.locked(|s| {
            let replaced = transform(s.playlists.clone());
            replace_locked(s, &replaced)
        })
    }

    /// Whether the store holds lines this version cannot read: [`all`](Self::all) does not list
    /// them, so a cleanup of what "no playlist uses" must not conclude that from `all` alone.
    pub fn holds_unread_playlists(&self) -> io::Result<bool> {
        self.locked(|s| Ok(!s.unread.is_empty()))
    }
}

fn counts(values: &[String]) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for v in values {
        *out.entry(v.as_str()).or_insert(0) += 1;
    }
    out
}

fn untitled_or(name: &str) -> String {
    let trimmed = kt::trim(name);
    if trimmed.is_empty() {
        UNTITLED.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Reads the store, at the start of every call. A line that is no playlist here (a later version's, a damaged one, one
/// whose id is blank) goes to `unread`, to be written back as it was.
///
/// Two playlists with one id (a clock stepped back between two creations, a store edited by
/// hand, two lines put together from two devices) are both kept: the first keeps the id, every
/// later one is read under `<id>-<n>`, the smallest `n` from 2 that no playlist of the store,
/// readable or not, has. It keeps everything else, its cover reference included, so the cover
/// stays named and is not swept. The new id is written at the next save; until then every read
/// of the same lines gives the same id. Kept unread instead, the playlist would vanish from the
/// list while it stayed in the file, and a cover only it named would be discarded as nobody's by
/// a cover change of the visible one.
fn load<S: PlaylistStore>(s: &mut State<S>) -> io::Result<()> {
    let lines = s.store.read()?;
    let mut parsed = Vec::new();
    let mut unread = Vec::new();
    for line in lines {
        match PlaylistSerializer::parse(&line).filter(|p| !kt::is_blank(&p.id)) {
            Some(playlist) => parsed.push(normalized_for_restore(&playlist)?),
            None => {
                if !kt::is_blank(&line) {
                    unread.push(line);
                }
            }
        }
    }
    let mut taken: HashSet<String> = parsed.iter().map(|p| p.id.clone()).collect();
    taken.extend(unread.iter().flat_map(|line| ids_in_unread(line)));
    let mut seen_ids = HashSet::new();
    for playlist in &mut parsed {
        if !seen_ids.insert(playlist.id.clone()) {
            let mut n: u64 = 2;
            let free = loop {
                let candidate = format!("{}-{n}", playlist.id);
                if !taken.contains(&candidate) {
                    break candidate;
                }
                n += 1;
            };
            taken.insert(free.clone());
            seen_ids.insert(free.clone());
            playlist.id = free;
        }
    }
    s.playlists = parsed;
    s.unread = unread;
    Ok(())
}

/// The ids a line this version cannot read may hold, so that no new id takes one: the second
/// field decoded from hex (every format from v2 on), and the first as it is (v1).
pub fn ids_in_unread(line: &str) -> Vec<String> {
    let parts: Vec<&str> = line.split(FIELD).collect();
    let mut out = vec![parts[0].to_string()];
    if let Some(id) = parts.get(1).and_then(|field| kt::decode_hex(field)) {
        out.push(id);
    }
    out
}

/// `pl-<clock>-<count>` as the phones make it, or, when a playlist of the store has that id
/// already (the clock stepped back, a restored playlist), `pl-<clock>-<k>` for the first larger
/// `k` that is free.
fn free_new_id<S>(s: &State<S>, clock: i64) -> String {
    let taken: HashSet<String> = s
        .playlists
        .iter()
        .map(|p| p.id.clone())
        .chain(s.unread.iter().flat_map(|line| ids_in_unread(line)))
        .collect();
    let mut k = s.playlists.len();
    loop {
        let candidate = format!("pl-{clock}-{k}");
        if !taken.contains(&candidate) {
            return candidate;
        }
        k += 1;
    }
}

/// Commits durable state and its cache together; a failed write leaves the cache untouched.
fn persist<S: PlaylistStore>(s: &mut State<S>, replacement: Vec<Playlist>) -> io::Result<()> {
    let mut lines: Vec<String> = replacement
        .iter()
        .map(PlaylistSerializer::serialize)
        .collect();
    lines.extend(s.unread.iter().cloned());
    s.store.write(&lines)?;
    s.playlists = replacement;
    Ok(())
}

fn replace_locked<S: PlaylistStore>(s: &mut State<S>, playlists: &[Playlist]) -> io::Result<()> {
    let replacement = playlists
        .iter()
        .map(normalized_for_restore)
        .collect::<io::Result<Vec<Playlist>>>()?;
    let unique: HashSet<&str> = replacement.iter().map(|p| p.id.as_str()).collect();
    if unique.len() != replacement.len() {
        return Err(invalid("Playlist ids must be unique"));
    }
    persist(s, replacement)
}

fn normalized_for_restore(playlist: &Playlist) -> io::Result<Playlist> {
    if kt::is_blank(&playlist.id) {
        return Err(invalid("Playlist id cannot be blank"));
    }
    let tracks: Vec<String> = playlist
        .track_ids
        .iter()
        .filter(|t| !kt::is_blank(t))
        .cloned()
        .collect();
    Ok(Playlist {
        id: playlist.id.clone(),
        name: untitled_or(&playlist.name),
        added_track_ids: reconcile_playlist_added_order(&playlist.added_track_ids, &tracks),
        track_ids: tracks,
        created_at_ms: playlist.created_at_ms,
        include_in_smart: playlist.include_in_smart,
        custom_artwork_ref: playlist
            .custom_artwork_ref
            .as_deref()
            .map(kt::trim)
            .filter(|r| !r.is_empty())
            .map(str::to_string),
    })
}

/// Retains addition chronology for live occurrences and appends genuinely new membership.
pub fn reconcile_playlist_added_order(added: &[String], membership: &[String]) -> Vec<String> {
    let mut remaining = counts(membership);
    let mut take = |id: &String| -> bool {
        match remaining.get_mut(id.as_str()) {
            Some(count) if *count > 0 => {
                *count -= 1;
                true
            }
            _ => false,
        }
    };
    let mut out: Vec<String> = added.iter().filter(|id| take(id)).cloned().collect();
    let missing: Vec<String> = membership.iter().filter(|id| take(id)).cloned().collect();
    out.extend(missing);
    out
}

/// One playlist per line. Fields are separated by a unit separator, every text field and id is
/// hex-encoded UTF-8, so a playlist called "Rock | Metal" survives.
pub struct PlaylistSerializer;

const FIELD: char = '\u{1F}';
const TRACK: char = ',';

impl PlaylistSerializer {
    pub fn serialize(playlist: &Playlist) -> String {
        let join = |list: &[String]| {
            list.iter()
                .map(|t| kt::encode_hex(t))
                .collect::<Vec<_>>()
                .join(",")
        };
        [
            "v5".to_string(),
            kt::encode_hex(&playlist.id),
            kt::encode_hex(&playlist.name),
            playlist.created_at_ms.to_string(),
            join(&playlist.track_ids),
            if playlist.include_in_smart { "1" } else { "0" }.to_string(),
            kt::encode_hex(playlist.custom_artwork_ref.as_deref().unwrap_or("")),
            join(&playlist.added_track_ids),
        ]
        .join(&FIELD.to_string())
    }

    pub fn parse(line: &str) -> Option<Playlist> {
        let parts: Vec<&str> = line.split(FIELD).collect();
        match parts.first().copied() {
            Some("v5") => parse_v5(&parts),
            Some("v4") => parse_v4(&parts),
            Some("v3") => parse_v3(&parts),
            Some("v2") => parse_v2(&parts),
            _ => parse_v1(&parts),
        }
    }
}

/// Legacy rows initialize chronology from their existing order; a damaged addition order falls
/// back to it without losing the playlist.
fn parse_v5(parts: &[&str]) -> Option<Playlist> {
    if !(7..=8).contains(&parts.len()) {
        return None;
    }
    let playlist = parse_v4(&parts[..7])?;
    let added = match parts.get(7) {
        None => playlist.track_ids.clone(),
        Some(field) => {
            let mut added = Vec::new();
            for encoded in field.split(TRACK).filter(|e| !e.is_empty()) {
                match kt::decode_hex(encoded) {
                    Some(id) => added.push(id),
                    None => return Some(playlist),
                }
            }
            added
        }
    };
    let added_track_ids = reconcile_playlist_added_order(&added, &playlist.track_ids);
    Some(Playlist {
        added_track_ids,
        ..playlist
    })
}

/// Missing or damaged optional artwork falls back to automatic without losing the playlist.
fn parse_v4(parts: &[&str]) -> Option<Playlist> {
    if !(6..=7).contains(&parts.len()) {
        return None;
    }
    let playlist = parse_v3(&parts[..6])?;
    Some(Playlist {
        custom_artwork_ref: parts
            .get(6)
            .and_then(|field| kt::decode_hex(field))
            .filter(|r| !kt::is_blank(r)),
        ..playlist
    })
}

/// v3 = v2 plus the SMART opt-in flag.
fn parse_v3(parts: &[&str]) -> Option<Playlist> {
    if parts.len() != 6 || (parts[5] != "0" && parts[5] != "1") {
        return None;
    }
    let playlist = parse_v2(&parts[..5])?;
    Some(Playlist {
        include_in_smart: parts[5] == "1",
        ..playlist
    })
}

fn parse_v2(parts: &[&str]) -> Option<Playlist> {
    if parts.len() != 5 {
        return None;
    }
    let id = kt::decode_hex(parts[1]).filter(|id| !id.is_empty())?;
    let name = kt::decode_hex(parts[2])?;
    let created_at_ms = kt::to_long_or_null(parts[3])?;
    let track_ids = parts[4]
        .split(TRACK)
        .filter(|e| !e.is_empty())
        .map(kt::decode_hex)
        .collect::<Option<Vec<String>>>()?;
    let mut playlist = Playlist::new(id, name, track_ids);
    playlist.created_at_ms = created_at_ms;
    Some(playlist)
}

/// Reader for the delimiter-based format written by older app versions.
fn parse_v1(parts: &[&str]) -> Option<Playlist> {
    if parts.len() != 4 || parts[0].is_empty() {
        return None;
    }
    let created_at_ms = kt::to_long_or_null(parts[2])?;
    let track_ids = parts[3]
        .split(TRACK)
        .filter(|e| !e.is_empty())
        .map(str::to_string)
        .collect();
    let mut playlist = Playlist::new(parts[0], parts[1], track_ids);
    playlist.created_at_ms = created_at_ms;
    Some(playlist)
}

/// The phones' store: `playlists.txt`, the lines joined with `\n`, replaced whole at each write.
pub struct FilePlaylistStore {
    path: PathBuf,
}

/// The file name both phones use, in their app's private files folder.
pub const PLAYLISTS_FILE_NAME: &str = "playlists.txt";

impl FilePlaylistStore {
    pub fn new(path: impl Into<PathBuf>) -> FilePlaylistStore {
        FilePlaylistStore { path: path.into() }
    }

    /// `playlists.txt` in `dir`.
    pub fn in_dir(dir: &Path) -> FilePlaylistStore {
        FilePlaylistStore::new(dir.join(PLAYLISTS_FILE_NAME))
    }
}

impl PlaylistStore for FilePlaylistStore {
    fn read(&mut self) -> io::Result<Vec<String>> {
        match std::fs::read(&self.path) {
            Ok(bytes) => Ok(read_lines(&String::from_utf8_lossy(&bytes))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        lj_core::atomic_file::write(&self.path, lines.join("\n").as_bytes())
    }
}

/// Kotlin's `File.readLines()` (`BufferedReader.readLine`): lines end at `\n`, `\r` or `\r\n`;
/// a final terminator adds no empty line, and an empty file has none.
pub fn read_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                out.push(text[start..i].to_string());
                i += 1;
                start = i;
            }
            b'\r' => {
                out.push(text[start..i].to_string());
                i += 1;
                if bytes.get(i) == Some(&b'\n') {
                    i += 1;
                }
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < bytes.len() {
        out.push(text[start..].to_string());
    }
    out
}
