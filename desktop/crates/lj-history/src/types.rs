// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! One listen and its line in `listening_history.log` (port of `HistoryTypes.kt`), the per-track
//! aggregate, and the track facts the statistics read.

use std::fmt;
use std::sync::Arc;

use crate::kotlin;

/// A track's stable identifier (the Kotlin `TrackId` value class). Shared, so a log of a million
/// listens keeps one copy of each song's id.
#[derive(Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrackId(pub Arc<str>);

impl TrackId {
    pub fn new(value: impl AsRef<str>) -> Self {
        TrackId(Arc::from(value.as_ref()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for TrackId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TrackId({:?})", &*self.0)
    }
}

impl From<String> for TrackId {
    fn from(value: String) -> Self {
        TrackId(Arc::from(value))
    }
}

impl From<&str> for TrackId {
    fn from(value: &str) -> Self {
        TrackId::new(value)
    }
}

/// How playback reached a track. Persisted by name; a name this build does not know reads as none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListenStart {
    /// The listener started playback here (a tap in a list, search, For You, a menu or the queue).
    UserPick,
    /// The previous track ended and playback moved on by itself.
    AutoAdvance,
    /// The listener skipped forward and the queue supplied this track.
    SkipNext,
    /// The listener went back to this track.
    SkipPrevious,
    /// Repeat-one played the same track again.
    Repeat,
    /// The previous track ended and playback moved on to a track the listener queued by hand.
    Queued,
}

impl ListenStart {
    pub const ALL: [ListenStart; 6] = [
        ListenStart::UserPick,
        ListenStart::AutoAdvance,
        ListenStart::SkipNext,
        ListenStart::SkipPrevious,
        ListenStart::Repeat,
        ListenStart::Queued,
    ];

    /// The Kotlin enum constant's name, as written in the log.
    pub fn name(self) -> &'static str {
        match self {
            ListenStart::UserPick => "USER_PICK",
            ListenStart::AutoAdvance => "AUTO_ADVANCE",
            ListenStart::SkipNext => "SKIP_NEXT",
            ListenStart::SkipPrevious => "SKIP_PREVIOUS",
            ListenStart::Repeat => "REPEAT",
            ListenStart::Queued => "QUEUED",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|start| start.name() == name)
    }
}

/// Where a listener's pick came from. Persisted by name; an unknown name reads as none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PickSurface {
    Search,
    Queue,
    Collection,
    ForYou,
    External,
}

impl PickSurface {
    pub const ALL: [PickSurface; 5] = [
        PickSurface::Search,
        PickSurface::Queue,
        PickSurface::Collection,
        PickSurface::ForYou,
        PickSurface::External,
    ];

    pub fn name(self) -> &'static str {
        match self {
            PickSurface::Search => "SEARCH",
            PickSurface::Queue => "QUEUE",
            PickSurface::Collection => "COLLECTION",
            PickSurface::ForYou => "FOR_YOU",
            PickSurface::External => "EXTERNAL",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|surface| surface.name() == name)
    }
}

/// How a listen came about, as observed when the track started (`ListenOrigin`). Every field may be
/// unknown; an origin with every field unknown still says the listen was recorded live (v4+).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ListenOrigin {
    pub start: Option<ListenStart>,
    /// 1 is the first track after the plan's seed; none when SMART did not recommend it.
    pub smart_plan_position: Option<i32>,
    /// `playlist:<id>`, `album:<key>`, …; none when the source has no stable id.
    pub parent_id: Option<Arc<str>>,
    pub pick_surface: Option<PickSurface>,
    pub personal_changed: Option<bool>,
}

impl ListenOrigin {
    pub fn new(
        start: Option<ListenStart>,
        smart_plan_position: Option<i32>,
        parent_id: Option<&str>,
    ) -> Self {
        ListenOrigin {
            start,
            smart_plan_position,
            parent_id: parent_id.map(Arc::from),
            pick_surface: None,
            personal_changed: None,
        }
    }

    pub fn of_start(start: ListenStart) -> Self {
        ListenOrigin {
            start: Some(start),
            ..ListenOrigin::default()
        }
    }

    fn is_all_unknown(&self) -> bool {
        self.start.is_none()
            && self.smart_plan_position.is_none()
            && self.parent_id.is_none()
            && self.pick_surface.is_none()
            && self.personal_changed.is_none()
    }
}

/// One completed listening session for one track (`ListenEvent`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ListenEvent {
    pub track_id: TrackId,
    pub started_at_ms: i64,
    /// Furthest playhead position observed; where the listener left the track is
    /// [`leaving_position_ms`](ListenEvent::leaving_position_ms).
    pub played_ms: i64,
    pub track_duration_ms: Option<i64>,
    /// Reached 85 % of the track.
    pub completed: bool,
    /// Not completed and abandoned before 30 s.
    pub skipped: bool,
    /// Shuffle mode when the track started ("OFF", "ON", "SMART").
    pub shuffle_mode: Option<Arc<str>>,
    /// Time actually heard; none for legacy (v1/v2) events.
    pub listened_ms: Option<i64>,
    /// None for legacy events recorded before origins were logged.
    pub origin: Option<ListenOrigin>,
    /// Where the playhead stood when the listen ended, if the listener had gone back from
    /// [`played_ms`](ListenEvent::played_ms) by then; none when it ended there, and when unknown.
    /// Only for going on with the track: statistics and SMART do not read it.
    pub left_at_ms: Option<i64>,
}

const FORMAT_V1: &str = "v1";
const FORMAT_V2: &str = "v2";
const FORMAT_V3: &str = "v3";
const FORMAT_V4: &str = "v4";
const FORMAT_V5: &str = "v5";
const FORMAT_V6: &str = "v6";
const V4_FIELDS: usize = 12;
const V5_FIELDS: usize = 14;
const V6_FIELDS: usize = 15;

fn is_later_version(version: &str, than: i32) -> bool {
    match version.strip_prefix('v') {
        // `drop(1).toIntOrNull() ?: 0` on the UTF-16 string.
        Some(rest) => kotlin::to_int(rest).unwrap_or(0) > than,
        None => false,
    }
}

/// Whether [line] is written in a format later than v6 (told by its first field alone). A later
/// line that [ListenEvent::parse] reads may hold fields this build does not know.
pub(crate) fn is_later_format(line: &str) -> bool {
    is_later_version(line.split('|').next().unwrap_or(""), 6)
}

/// `toLongOrNull()?.takeIf { it >= 0 }`.
fn non_negative(field: &str) -> Option<i64> {
    kotlin::to_long(field).filter(|value| *value >= 0)
}

impl ListenEvent {
    /// A listen with no mode, no listened time and no origin (the Kotlin constructor's defaults).
    pub fn new(
        track_id: impl Into<TrackId>,
        started_at_ms: i64,
        played_ms: i64,
        track_duration_ms: Option<i64>,
        completed: bool,
        skipped: bool,
    ) -> Self {
        ListenEvent {
            track_id: track_id.into(),
            started_at_ms,
            played_ms,
            track_duration_ms,
            completed,
            skipped,
            shuffle_mode: None,
            listened_ms: None,
            origin: None,
            left_at_ms: None,
        }
    }

    pub fn with_shuffle_mode(mut self, mode: &str) -> Self {
        self.shuffle_mode = Some(Arc::from(mode));
        self
    }

    pub fn with_listened_ms(mut self, listened_ms: i64) -> Self {
        self.listened_ms = Some(listened_ms);
        self
    }

    pub fn with_origin(mut self, origin: ListenOrigin) -> Self {
        self.origin = Some(origin);
        self
    }

    /// Honest elapsed duration when recorded by v3+, the playhead for legacy events.
    pub fn effective_listened_ms(&self) -> i64 {
        self.listened_ms.unwrap_or(self.played_ms)
    }

    /// Where the listener left the track, as far as the log knows: the place to go on from.
    pub fn leaving_position_ms(&self) -> i64 {
        self.left_at_ms.unwrap_or(self.played_ms)
    }

    /// The shuffle mode as a string slice.
    pub fn shuffle(&self) -> Option<&str> {
        self.shuffle_mode.as_deref()
    }

    /// A listen another service recorded (a ListenBrainz import), told by the importer's
    /// fingerprint: no origin (or an all-unknown one), no listen time, not skipped, a start on a
    /// whole second, played exactly the track's length (0 when unknown), completed exactly when that
    /// length is known.
    pub fn is_imported(&self) -> bool {
        self.origin
            .as_ref()
            .is_none_or(ListenOrigin::is_all_unknown)
            && self.listened_ms.is_none()
            && !self.skipped
            && self.started_at_ms % 1000 == 0
            && self.played_ms == self.track_duration_ms.unwrap_or(0)
            && self.completed == self.track_duration_ms.is_some()
    }

    /// The log line: v3 without an origin, v4 with one, v5 when it knows the pick surface or the
    /// personal flag, v6 when it knows the place the listener went back to: all of v5's fields, then
    /// that one, so a build that stops at v5 reads it as its v5 prefix. A listen without an origin
    /// stays v3 and loses the place. Identifiers are hex-escaped before the `|` delimiters are added.
    pub fn serialize(&self) -> String {
        let mut fields: Vec<String> = Vec::with_capacity(V6_FIELDS);
        let v6 = self.left_at_ms.is_some();
        let v5 = v6
            || self
                .origin
                .as_ref()
                .is_some_and(|o| o.pick_surface.is_some() || o.personal_changed.is_some());
        fields.push(
            match (&self.origin, v5, v6) {
                (None, _, _) => FORMAT_V3,
                (Some(_), _, true) => FORMAT_V6,
                (Some(_), true, false) => FORMAT_V5,
                (Some(_), false, false) => FORMAT_V4,
            }
            .to_owned(),
        );
        fields.push(kotlin::encode_hex(self.track_id.as_str()));
        fields.push(self.started_at_ms.to_string());
        fields.push(self.played_ms.to_string());
        fields.push(
            self.track_duration_ms
                .map(|d| d.to_string())
                .unwrap_or_default(),
        );
        fields.push(if self.completed { "1" } else { "0" }.to_owned());
        fields.push(if self.skipped { "1" } else { "0" }.to_owned());
        fields.push(
            self.shuffle_mode
                .as_deref()
                .map(kotlin::encode_hex)
                .unwrap_or_default(),
        );
        fields.push(self.listened_ms.map(|l| l.to_string()).unwrap_or_default());
        if let Some(origin) = &self.origin {
            fields.push(
                origin
                    .start
                    .map(|s| s.name().to_owned())
                    .unwrap_or_default(),
            );
            fields.push(
                origin
                    .smart_plan_position
                    .map(|p| p.to_string())
                    .unwrap_or_default(),
            );
            fields.push(
                origin
                    .parent_id
                    .as_deref()
                    .map(kotlin::encode_hex)
                    .unwrap_or_default(),
            );
            if v5 {
                fields.push(
                    origin
                        .pick_surface
                        .map(|s| s.name().to_owned())
                        .unwrap_or_default(),
                );
                fields.push(
                    origin
                        .personal_changed
                        .map(|p| if p { "1" } else { "0" }.to_owned())
                        .unwrap_or_default(),
                );
            }
            if let Some(left_at_ms) = self.left_at_ms {
                fields.push(left_at_ms.to_string());
            }
        }
        fields.join("|")
    }

    /// Reads a log line; `None` for a corrupt line or an unknown version (the reader skips it).
    ///
    /// A line from a version newer than v5 is read as its v5 prefix and v6's place, because later
    /// versions only append fields. A place that is missing or makes no sense is unknown: it costs
    /// the place, not the listen.
    pub fn parse(line: &str) -> Option<ListenEvent> {
        Self::parse_interned(line, &mut |id| TrackId::new(id), &mut |text| {
            Arc::from(text)
        })
    }

    /// [parse] with the ids and the shuffle mode / parent strings handed out by [intern_id] and
    /// [intern_text], so a loader can share one allocation between equal values.
    pub(crate) fn parse_interned(
        line: &str,
        intern_id: &mut dyn FnMut(&str) -> TrackId,
        intern_text: &mut dyn FnMut(&str) -> Arc<str>,
    ) -> Option<ListenEvent> {
        let raw: Vec<&str> = line.split('|').collect();
        let has_v5_prefix = is_later_version(raw[0], 5) && raw.len() >= V5_FIELDS;
        let left_at = if has_v5_prefix {
            raw.get(V5_FIELDS).copied()
        } else {
            None
        };
        let parts: Vec<&str> = if has_v5_prefix {
            let mut parts = Vec::with_capacity(V5_FIELDS);
            parts.push(FORMAT_V5);
            parts.extend_from_slice(&raw[1..V5_FIELDS]);
            parts
        } else {
            raw
        };
        let version = parts[0];
        let expected = match version {
            FORMAT_V1 | FORMAT_V2 => 8,
            FORMAT_V3 => 9,
            FORMAT_V4 => V4_FIELDS,
            FORMAT_V5 => V5_FIELDS,
            _ => return None,
        };
        if parts.len() != expected {
            return None;
        }
        let id = if version == FORMAT_V1 {
            parts[1].to_owned()
        } else {
            kotlin::decode_hex(parts[1])?
        };
        let mode = if parts[7].is_empty() {
            None
        } else if version != FORMAT_V1 {
            Some(kotlin::decode_hex(parts[7])?)
        } else {
            Some(parts[7].to_owned())
        };
        let started_at_ms = non_negative(parts[2])?;
        let played_ms = non_negative(parts[3])?;
        let duration_ms = if parts[4].is_empty() {
            None
        } else {
            Some(non_negative(parts[4])?)
        };
        if !matches!(parts[5], "0" | "1") || !matches!(parts[6], "0" | "1") {
            return None;
        }
        let listened_ms = match parts.get(8) {
            Some(field) if !field.is_empty() => Some(non_negative(field)?),
            _ => None,
        };
        let origin = if version != FORMAT_V4 && version != FORMAT_V5 {
            None
        } else {
            let start = if parts[9].is_empty() {
                None
            } else {
                ListenStart::from_name(parts[9])
            };
            let smart_plan_position = if parts[10].is_empty() {
                None
            } else {
                Some(kotlin::to_int(parts[10]).filter(|p| *p >= 1)?)
            };
            let parent_id = if parts[11].is_empty() {
                None
            } else {
                Some(intern_text(&kotlin::decode_hex(parts[11])?))
            };
            let pick_surface = match parts.get(12) {
                Some(name) if !name.is_empty() => PickSurface::from_name(name),
                _ => None,
            };
            let personal_changed = match parts.get(13).copied() {
                Some("1") => Some(true),
                Some("0") => Some(false),
                Some("") | None => None,
                Some(_) => return None,
            };
            Some(ListenOrigin {
                start,
                smart_plan_position,
                parent_id,
                pick_surface,
                personal_changed,
            })
        };
        Some(ListenEvent {
            track_id: intern_id(&id),
            started_at_ms,
            played_ms,
            track_duration_ms: duration_ms,
            completed: parts[5] == "1",
            skipped: parts[6] == "1",
            shuffle_mode: mode.map(|m| intern_text(&m)),
            listened_ms,
            origin,
            left_at_ms: left_at
                .and_then(kotlin::to_long)
                .filter(|at| (0..played_ms).contains(at)),
        })
    }
}

/// Adds non-negative listening durations without wrapping a corrupt or extreme total below zero
/// (`saturatingDurationAdd`).
pub fn saturating_duration_add(left: i64, right: i64) -> i64 {
    if right >= i64::MAX.wrapping_sub(left) {
        i64::MAX
    } else {
        left.wrapping_add(right)
    }
}

/// Per-track aggregates over the whole log (`TrackStats`).
///
/// [plays] counts every start, skipped ones included; [listens] only those that were not skipped
/// (what the listener sees as a play count); [last_listened_at_ms] is the latest such start (0 when
/// every start was skipped).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TrackStats {
    pub plays: i32,
    pub completions: i32,
    pub skips: i32,
    pub total_played_ms: i64,
    pub last_played_at_ms: i64,
    pub listens: i32,
    pub last_listened_at_ms: i64,
}

impl TrackStats {
    /// The Kotlin constructor's defaults: `listens = plays`, `lastListenedAtMs = lastPlayedAtMs`.
    pub fn new(
        plays: i32,
        completions: i32,
        skips: i32,
        total_played_ms: i64,
        last_played_at_ms: i64,
    ) -> Self {
        TrackStats {
            plays,
            completions,
            skips,
            total_played_ms,
            last_played_at_ms,
            listens: plays,
            last_listened_at_ms: last_played_at_ms,
        }
    }
}

/// The facts about a library track the statistics read: the fields of the app's `TrackDescriptor`
/// that this module touches.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackDescriptor {
    pub id: TrackId,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i32>,
    pub original_year: Option<i32>,
    /// The tags' ARTISTS list, when read.
    pub artists: Vec<String>,
    pub track_number: Option<i32>,
}

impl TrackDescriptor {
    pub fn new(id: impl Into<TrackId>) -> Self {
        TrackDescriptor {
            id: id.into(),
            ..TrackDescriptor::default()
        }
    }

    pub fn with_artist(mut self, artist: &str) -> Self {
        self.artist = Some(artist.to_owned());
        self
    }
}

/// A long computation asked to stop (the Kotlin `cancellationCheck` threw).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

/// Called every 1,024 events by long computations; an `Err` stops them.
pub type CancellationCheck<'a> = &'a mut dyn FnMut() -> Result<(), Cancelled>;
