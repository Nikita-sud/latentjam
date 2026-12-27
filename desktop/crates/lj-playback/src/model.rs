// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The track and player-state types the playback rules speak in (port of the data types of
//! `PlaybackController.kt` and of the fields of the engine's `TrackDescriptor` that playback reads).

use std::collections::{HashMap, HashSet};

pub use lj_core::TrackId;

/// What playback knows of one queued track: the fields of the phone's `TrackDescriptor` that the
/// playback rules read. Everything but the id is optional, as there.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TrackDescriptor {
    pub id: TrackId,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub duration_ms: Option<i64>,
    /// Where the audio is (a file path on the desktop).
    pub audio_uri: Option<String>,
    pub artwork_uri: Option<String>,
    pub year: Option<i32>,
    pub track_number: Option<i32>,
    pub disc_number: Option<i32>,
}

impl TrackDescriptor {
    /// A descriptor that knows nothing but its id.
    pub fn new(id: TrackId) -> TrackDescriptor {
        TrackDescriptor {
            id,
            title: None,
            artist: None,
            album: None,
            album_artist: None,
            genre: None,
            duration_ms: None,
            audio_uri: None,
            artwork_uri: None,
            year: None,
            track_number: None,
            disc_number: None,
        }
    }

    /// The file `audio_uri` is the address of (`lj_core::pathcodec::to_address`).
    pub fn file(&self) -> Option<std::path::PathBuf> {
        self.audio_uri
            .as_deref()
            .map(lj_core::pathcodec::from_address)
    }

    /// A descriptor with only an id and a title (the shape most tests build).
    pub fn titled(id: &str, title: &str) -> TrackDescriptor {
        TrackDescriptor {
            title: Some(title.to_string()),
            ..TrackDescriptor::new(TrackId(id.to_string()))
        }
    }
}

impl From<&lj_core::Track> for TrackDescriptor {
    /// The desktop library's track as playback, and the system's media panel, see it: the artist
    /// is the credit as the tags write it.
    fn from(track: &lj_core::Track) -> TrackDescriptor {
        TrackDescriptor {
            id: track.id.clone(),
            title: Some(track.title.clone()),
            artist: Some(track.credit_line()).filter(|a| !a.trim().is_empty()),
            album: track.album.clone(),
            album_artist: track.album_artist.clone(),
            genre: track.genre.clone(),
            duration_ms: if track.duration_ms > 0 {
                Some(track.duration_ms.min(i64::MAX as u64) as i64)
            } else {
                None
            },
            audio_uri: Some(lj_core::pathcodec::to_address(&track.path)),
            artwork_uri: None,
            year: track.year,
            track_number: track.track_number.map(|n| n.min(i32::MAX as u32) as i32),
            disc_number: track.disc_number.map(|n| n.min(i32::MAX as u32) as i32),
        }
    }
}

/// The shuffle button's three states.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ShuffleMode {
    #[default]
    Off,
    On,
    Smart,
}

impl ShuffleMode {
    /// Every mode, in Kotlin's `entries` order.
    pub const ENTRIES: [ShuffleMode; 3] = [ShuffleMode::Off, ShuffleMode::On, ShuffleMode::Smart];

    /// The mode one press of the button leads to; SMART is skipped while it is switched off.
    pub fn next(self, smart_available: bool) -> ShuffleMode {
        match self {
            ShuffleMode::Off => ShuffleMode::On,
            ShuffleMode::On => {
                if smart_available {
                    ShuffleMode::Smart
                } else {
                    ShuffleMode::Off
                }
            }
            ShuffleMode::Smart => ShuffleMode::Off,
        }
    }

    /// A saved or requested mode as it may run now: SMART becomes plain order while it is off.
    pub fn allowed(self, smart_available: bool) -> ShuffleMode {
        if !smart_available && self == ShuffleMode::Smart {
            ShuffleMode::Off
        } else {
            self
        }
    }
}

/// The repeat button's three states.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

/// Why a track started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StartCause {
    UserPick,
    AutoAdvance,
    SkipNext,
    SkipPrevious,
    Repeat,
    Queued,
}

/// One start of a track, numbered so two starts of the same track differ.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct PlaybackStart {
    pub sequence: i64,
    pub track_id: TrackId,
    pub cause: Option<StartCause>,
}

/// Past this point "previous" restarts the track instead of going back.
pub const PREVIOUS_RESTART_THRESHOLD_MS: i64 = 3_000;

/// What the player shows: the phone's `NowPlaying`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct NowPlaying {
    pub track: Option<TrackDescriptor>,
    pub is_playing: bool,
    pub shuffle_mode: ShuffleMode,
    pub repeat_mode: RepeatMode,
    pub position_ms: i64,
    pub duration_ms: i64,
    pub queue: Vec<TrackDescriptor>,
    /// -1 when no row plays.
    pub queue_index: i32,
    pub source_queue: Vec<TrackDescriptor>,
    /// Kotlin defaults this to `is_playing`; build with [`NowPlaying::new`] to keep that.
    pub show_pause_button: bool,
    pub smart_continuation_ids: HashSet<TrackId>,
    pub smart_plan_positions: HashMap<TrackId, i32>,
    pub playback_start: Option<PlaybackStart>,
    pub paused_at_item_end: bool,
}

impl NowPlaying {
    /// The Kotlin defaults: nothing queued (`queue_index` -1), the pause button following `is_playing`.
    pub fn new(is_playing: bool) -> NowPlaying {
        NowPlaying {
            is_playing,
            queue_index: -1,
            show_pause_button: is_playing,
            ..NowPlaying::default()
        }
    }
}

/// A track SMART picked, with its place in SMART's plan when it has one.
#[derive(Clone, Debug, PartialEq)]
pub struct SmartChoice {
    pub track: TrackDescriptor,
    pub plan_position: Option<i32>,
}

/// SMART as the player asks it for the next track (the phone's suspending interface, made
/// synchronous: the desktop calls it off the audio thread).
pub trait NextTrackChooser {
    fn choose(
        &mut self,
        current: &TrackDescriptor,
        recent_ids: &[TrackId],
        candidates: &[TrackDescriptor],
    ) -> Option<SmartChoice>;

    fn continuation(
        &mut self,
        _current: &TrackDescriptor,
        _recent_ids: &[TrackId],
        _candidates: &[TrackDescriptor],
    ) -> Option<TrackDescriptor> {
        None
    }
}

/// A track that would not play.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackFailure {
    pub track_id: TrackId,
    pub unsupported_format: bool,
    pub title: Option<String>,
    /// What went wrong, in words (the desktop shows it; the phone's type has no such field).
    pub message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    // ShuffleModeCycleTest.kt (3 tests).

    #[test]
    fn the_cycle_is_off_shuffle_smart_and_back() {
        assert_eq!(ShuffleMode::On, ShuffleMode::Off.next(true));
        assert_eq!(ShuffleMode::Smart, ShuffleMode::On.next(true));
        assert_eq!(ShuffleMode::Off, ShuffleMode::Smart.next(true));
    }

    #[test]
    fn with_smart_switched_off_the_cycle_has_no_smart_step() {
        assert_eq!(ShuffleMode::On, ShuffleMode::Off.next(false));
        assert_eq!(ShuffleMode::Off, ShuffleMode::On.next(false));
        for start in ShuffleMode::ENTRIES {
            let mut mode = start;
            for _ in 0..6 {
                mode = mode.next(false);
                assert!(mode != ShuffleMode::Smart, "from {start:?}");
            }
        }
    }

    #[test]
    fn a_saved_or_requested_smart_mode_becomes_plain_order_while_smart_is_off() {
        assert_eq!(ShuffleMode::Off, ShuffleMode::Smart.allowed(false));
        assert_eq!(ShuffleMode::On, ShuffleMode::On.allowed(false));
        assert_eq!(ShuffleMode::Off, ShuffleMode::Off.allowed(false));
        for mode in ShuffleMode::ENTRIES {
            assert_eq!(mode, mode.allowed(true));
        }
    }

    #[test]
    fn a_library_track_maps_onto_a_descriptor() {
        let track = lj_core::Track {
            id: TrackId("k".into()),
            path: std::env::temp_dir().join("a.flac"),
            title: "T".into(),
            artists: vec!["A".into(), "B".into()],
            credit: None,
            album: Some("Al".into()),
            album_artist: None,
            track_number: Some(3),
            disc_number: None,
            year: Some(1999),
            original_year: None,
            genre: None,
            duration_ms: 0,
            file_size: 1,
            mtime_ms: 0,
            added_ms: 0,
        };
        let d = TrackDescriptor::from(&track);
        assert_eq!(d.artist.as_deref(), Some("A, B"));
        assert_eq!(d.duration_ms, None);
        assert_eq!(d.track_number, Some(3));
        assert_eq!(d.year, Some(1999));
        // As the tags write it: what the system's media panel shows.
        let credit = Some("A feat. B".to_string());
        let d = TrackDescriptor::from(&lj_core::Track {
            credit: credit.clone(),
            ..track
        });
        assert_eq!(d.artist, credit);
    }
}
