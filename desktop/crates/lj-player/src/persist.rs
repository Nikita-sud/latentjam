// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the player remembers across restarts: the queue and its row, the place in the track, the
//! repeat and shuffle modes (SMART's labels with them), the volume, the crossfade, the equalizer,
//! the sound device chosen and the output level of each output. The phone saves the queue
//! as track ids it looks up in its library again (`ResumePlayback`, AppGraph.kt); the desktop keeps
//! each row whole (file, title, length), so a queue plays at launch before the library is scanned,
//! and a file opened from outside the library comes back too.
//!
//! Two files. [`FILE_NAME`] holds everything, the place included as it was when it was written: up
//! to megabytes, the rows of a long queue twice. While only the row and the position move, the
//! place alone goes to [`PLACE_FILE_NAME`], a hundred bytes. The two are bound by a stamp: every
//! write of the big file carries a new one, and a place counts only for the file whose stamp it
//! names. So whatever happens between two writes, and whichever of the two is older (a crash, a
//! file put back from a copy, an older version of the program that wrote the big file without a
//! stamp), a place never lands on a queue it was not taken from: the big file's own place is
//! used then.
//!
//! An older version reads the big file only. At quit the place is written into it, so that
//! version comes back to the right place too. After a power cut or a kill it finds the queue
//! whole, at the place of the last write of the big file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lj_core::TrackId;
use lj_dsp::equalizer::{BANDS, BAND_LEVEL_RANGE, BASS_RANGE, PREAMP_RANGE};
use lj_dsp::EqSettings;
use lj_playback::crossfade::sanitize_crossfade_seconds;
use lj_playback::model::{RepeatMode, ShuffleMode, TrackDescriptor};
use serde::{Deserialize, Serialize};

use crate::source::{QueueSource, QueueSourceKind};

/// The file's name in the data folder.
pub const FILE_NAME: &str = "playback.json";

/// The name of the file beside it that holds the place alone ([`Place`]).
pub const PLACE_FILE_NAME: &str = "playback-place.json";

/// The longest queue saved, as the phone's `MAX_RESUME_QUEUE` (AppGraph.kt). A longer one is
/// saved as nothing (the phone skips it the same way).
pub const MAX_SAVED_QUEUE: usize = 10_000;

/// Where a track that ends within this of its end counts as played out (`PLAYED_OUT_MARGIN_MS`,
/// ResumePlaybackPersistence.kt).
const PLAYED_OUT_MARGIN_MS: i64 = 1_500;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTrack {
    pub id: String,
    pub path: Option<String>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub duration_ms: Option<i64>,
    pub year: Option<i32>,
    pub track_number: Option<i32>,
    pub disc_number: Option<i32>,
}

impl From<&TrackDescriptor> for SavedTrack {
    fn from(t: &TrackDescriptor) -> SavedTrack {
        SavedTrack {
            id: t.id.0.clone(),
            path: t.audio_uri.clone(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            album_artist: t.album_artist.clone(),
            genre: t.genre.clone(),
            duration_ms: t.duration_ms,
            year: t.year,
            track_number: t.track_number,
            disc_number: t.disc_number,
        }
    }
}

impl From<&SavedTrack> for TrackDescriptor {
    fn from(s: &SavedTrack) -> TrackDescriptor {
        TrackDescriptor {
            title: s.title.clone(),
            artist: s.artist.clone(),
            album: s.album.clone(),
            album_artist: s.album_artist.clone(),
            genre: s.genre.clone(),
            duration_ms: s.duration_ms.filter(|d| *d > 0),
            audio_uri: s.path.clone(),
            year: s.year,
            track_number: s.track_number,
            disc_number: s.disc_number,
            ..TrackDescriptor::new(TrackId(s.id.clone()))
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedEqualizer {
    pub enabled: bool,
    pub levels: Vec<i32>,
    pub bass: i32,
    pub preamp: i32,
}

impl Default for SavedEqualizer {
    fn default() -> Self {
        SavedEqualizer::from(&EqSettings::default())
    }
}

impl From<&EqSettings> for SavedEqualizer {
    fn from(e: &EqSettings) -> SavedEqualizer {
        SavedEqualizer {
            enabled: e.enabled,
            levels: e.levels.to_vec(),
            bass: e.bass,
            preamp: e.preamp,
        }
    }
}

impl SavedEqualizer {
    /// The settings, every value brought into its range (a hand-edited file cannot push the
    /// equalizer past what its page allows).
    pub fn settings(&self) -> EqSettings {
        let mut levels = [0; BANDS];
        for (slot, value) in levels.iter_mut().zip(&self.levels) {
            *slot = (*value).clamp(BAND_LEVEL_RANGE.0, BAND_LEVEL_RANGE.1);
        }
        EqSettings {
            enabled: self.enabled,
            levels,
            bass: self.bass.clamp(BASS_RANGE.0, BASS_RANGE.1),
            preamp: self.preamp.clamp(PREAMP_RANGE.0, PREAMP_RANGE.1),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedPlayback {
    pub version: u32,
    pub queue: Vec<SavedTrack>,
    /// The current row, -1 for none.
    pub index: i32,
    pub position_ms: i64,
    /// The queue in its own order, which shuffle off returns to (the phone's source queue).
    pub source_queue: Vec<SavedTrack>,
    /// It was too long to save ([`MAX_SAVED_QUEUE`]), not empty (the phone's
    /// `sourceQueuePersisted`, the other way round).
    pub source_left_out: bool,
    /// "OFF", "ALL" or "ONE".
    pub repeat: String,
    /// Shuffle on or SMART (what files written before SMART said).
    pub shuffle: bool,
    /// "OFF", "ON" or "SMART" (`ShuffleMode.name`); empty in files written before SMART, which
    /// [`shuffle`](Self::shuffle) then decides.
    pub shuffle_mode: String,
    /// Queued rows SMART added only to keep the music going (`smartContinuationIds`).
    pub smart_continuation_ids: Vec<String>,
    /// SMART's plan position of each queued track it recommended (`smartPlanPositions`), so a
    /// recommendation heard after a restart still reaches the history as SMART's.
    pub smart_plan_positions: BTreeMap<String, i32>,
    pub volume: f32,
    pub crossfade_seconds: i32,
    /// "Volume normalization" (`normalizeVolume`; off, as on the phone).
    pub normalize_volume: bool,
    /// "Smart crossfade" (`adaptiveCrossfade`; off, as on the phone).
    pub adaptive_crossfade: bool,
    /// The equalizer. Its `preamp` is the output level of the output that played last; files
    /// written before the level was kept per output hold the one level there was.
    pub equalizer: SavedEqualizer,
    /// Where the music goes: [`lj_audio::OutputChoice::to_stored`] (`"default"` or a device's
    /// id). Empty in files written before the choice existed: the system default.
    pub output_device: String,
    /// The output level of each output, as the phone stores it (`EqualizerPreampRoutes`' v1
    /// text). `None` in files written before levels were kept per output.
    pub output_levels: Option<String>,
    /// What the queue was started from ([`crate::source::QueueSource`]), as the phone saves it
    /// (`ResumePlayback.sourceKind`...): the kind's name, the source's own name (never a search
    /// with "Remember searches" off) and its reference. `None` in files written before.
    pub source_kind: Option<String>,
    pub source_name: Option<String>,
    pub source_reference: Option<String>,
    /// Names this write of the file, for the place file ([`Place::stamp`]). Empty in files of
    /// versions before the place had a file of its own.
    pub stamp: String,
}

/// Where in the queue the music is: the content of [`PLACE_FILE_NAME`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub version: u32,
    /// The [`SavedPlayback::stamp`] of the file whose queue this is a place in.
    pub stamp: String,
    pub index: i32,
    pub position_ms: i64,
}

/// The version of [`Place`] written and read.
const PLACE_VERSION: u32 = 1;

impl Default for SavedPlayback {
    fn default() -> Self {
        SavedPlayback {
            version: 1,
            queue: Vec::new(),
            index: -1,
            position_ms: 0,
            source_queue: Vec::new(),
            source_left_out: false,
            repeat: "OFF".into(),
            shuffle: false,
            shuffle_mode: String::new(),
            smart_continuation_ids: Vec::new(),
            smart_plan_positions: BTreeMap::new(),
            volume: 1.0,
            crossfade_seconds: 0,
            normalize_volume: false,
            adaptive_crossfade: false,
            equalizer: SavedEqualizer::default(),
            output_device: String::new(),
            output_levels: None,
            source_kind: None,
            source_name: None,
            source_reference: None,
            stamp: String::new(),
        }
    }
}

/// The phone's name of a shuffle mode (`ShuffleMode.name`), as the history and the saved file
/// write it.
pub fn shuffle_mode_name(mode: ShuffleMode) -> &'static str {
    match mode {
        ShuffleMode::Off => "OFF",
        ShuffleMode::On => "ON",
        ShuffleMode::Smart => "SMART",
    }
}

pub fn repeat_name(mode: RepeatMode) -> &'static str {
    match mode {
        RepeatMode::Off => "OFF",
        RepeatMode::All => "ALL",
        RepeatMode::One => "ONE",
    }
}

pub fn repeat_from_name(name: &str) -> RepeatMode {
    match name {
        "ALL" => RepeatMode::All,
        "ONE" => RepeatMode::One,
        _ => RepeatMode::Off,
    }
}

impl SavedPlayback {
    /// The saved shuffle mode; a file from before SMART says only whether shuffle was on.
    pub fn mode(&self) -> ShuffleMode {
        match self.shuffle_mode.as_str() {
            "SMART" => ShuffleMode::Smart,
            "ON" => ShuffleMode::On,
            "OFF" => ShuffleMode::Off,
            _ if self.shuffle => ShuffleMode::On,
            _ => ShuffleMode::Off,
        }
    }

    /// What the queue was started from (`savedQueueSource`); a kind of another version is none.
    pub fn source(&self) -> Option<QueueSource> {
        Some(QueueSource {
            kind: QueueSourceKind::from_name(self.source_kind.as_deref()?)?,
            name: self.source_name.clone(),
            reference: self.source_reference.clone(),
        })
    }

    /// The queue as playback takes it back.
    pub fn tracks(&self) -> Vec<TrackDescriptor> {
        self.queue.iter().map(TrackDescriptor::from).collect()
    }

    pub fn source_tracks(&self) -> Vec<TrackDescriptor> {
        self.source_queue
            .iter()
            .map(TrackDescriptor::from)
            .collect()
    }

    /// The row and place a restored queue starts at: the saved ones, except that the last row
    /// played out starts again from 0:00 (`restoredPositionMs`, ResumePlaybackPersistence.kt:127),
    /// so a queue that ended does not come back silent at its end. `None` for an empty queue.
    pub fn start(&self) -> Option<(usize, i64)> {
        if self.queue.is_empty() {
            return None;
        }
        let index = self.index.clamp(0, self.queue.len() as i32 - 1) as usize;
        let saved = self.position_ms.max(0);
        let last_row = index + 1 == self.queue.len();
        let position = match self.queue[index].duration_ms.filter(|d| *d > 0) {
            Some(duration) => {
                let played_out_from = (duration - PLAYED_OUT_MARGIN_MS).max(duration / 2);
                if last_row && saved >= played_out_from {
                    0
                } else {
                    saved
                }
            }
            None => saved,
        };
        Some((index, position))
    }

    /// Values a hand-edited or older file may hold out of range, brought into it.
    fn sanitized(mut self) -> SavedPlayback {
        self.volume = if self.volume.is_finite() {
            self.volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.crossfade_seconds = sanitize_crossfade_seconds(self.crossfade_seconds);
        if self.queue.len() > MAX_SAVED_QUEUE {
            self.queue.clear();
        }
        if self.source_queue.len() > MAX_SAVED_QUEUE {
            self.source_queue.clear();
            self.source_left_out = true;
        }
        self.queue.retain(|t| !t.id.is_empty());
        self.source_queue.retain(|t| !t.id.is_empty());
        // SMART's labels belong to rows of this queue only, and a plan position is at least 1
        // (`decodeResumeQueueState`, AppSettings.kt).
        let queued: std::collections::HashSet<&str> =
            self.queue.iter().map(|t| t.id.as_str()).collect();
        self.smart_continuation_ids
            .retain(|id| queued.contains(id.as_str()));
        self.smart_plan_positions
            .retain(|id, position| *position >= 1 && queued.contains(id.as_str()));
        if self.queue.is_empty() {
            self.index = -1;
            self.position_ms = 0;
        }
        self
    }
}

/// While playing, the place is saved to the 10 s below it, so the file is not written twice a
/// second; paused or stopped, exactly (`resumePositionMs`, ResumePlaybackPersistence.kt:16).
pub fn resume_position_ms(position_ms: i64, playing: bool) -> i64 {
    let position = position_ms.max(0);
    if playing {
        position - position % 10_000
    } else {
        position
    }
}

/// Reads the saved state. A missing, unreadable, truncated or otherwise broken file is `None`:
/// the player starts clean. A file whose bytes do not parse is kept aside as `<name>.bad`, so
/// the next save does not silently write the queue over it; one that cannot be read at all stays
/// where it is and is not written over while it cannot be read (`lj_core::atomic_file`).
pub fn load(path: &Path) -> Option<SavedPlayback> {
    let bytes = match lj_core::atomic_file::read_stored(path) {
        lj_core::atomic_file::Stored::Read(b) => b,
        lj_core::atomic_file::Stored::Missing => return None,
        lj_core::atomic_file::Stored::Unreadable(e) => {
            eprintln!(
                "[player] {} cannot be read: {e}; starting clean, the file is kept",
                path.display()
            );
            return None;
        }
    };
    match serde_json::from_slice::<SavedPlayback>(&bytes) {
        Ok(saved) => Some(saved.sanitized()),
        Err(e) => {
            eprintln!(
                "[player] {} is unreadable, starting clean: {e}",
                path.display()
            );
            let _ = lj_core::atomic_file::keep_aside(path, "player");
            None
        }
    }
}

/// The place file beside the saved state `path`.
pub fn place_path(path: &Path) -> PathBuf {
    path.with_file_name(PLACE_FILE_NAME)
}

/// The place saved apart for `saved` (the content of `path`), if there is one: a place of
/// another stamp, of another version or outside the queue is none. A place file whose bytes do
/// not parse is kept aside, as [`load`] keeps the big one.
pub fn load_place(path: &Path, saved: &SavedPlayback) -> Option<(i32, i64)> {
    let path = place_path(path);
    let bytes = match lj_core::atomic_file::read_stored(&path) {
        lj_core::atomic_file::Stored::Read(b) => b,
        lj_core::atomic_file::Stored::Missing => return None,
        lj_core::atomic_file::Stored::Unreadable(e) => {
            eprintln!("[player] {} cannot be read: {e}", path.display());
            return None;
        }
    };
    let Ok(place) = serde_json::from_slice::<Place>(&bytes) else {
        let _ = lj_core::atomic_file::keep_aside(&path, "player");
        return None;
    };
    let row = usize::try_from(place.index).is_ok_and(|i| i < saved.queue.len());
    (place.version == PLACE_VERSION
        && !saved.stamp.is_empty()
        && place.stamp == saved.stamp
        && row
        && place.position_ms >= 0)
        .then_some((place.index, place.position_ms))
}

/// Writes the place alone, for the saved state `path` last written with `stamp`.
pub fn save_place(path: &Path, stamp: &str, index: i32, position_ms: i64) -> std::io::Result<()> {
    let place = Place {
        version: PLACE_VERSION,
        stamp: stamp.into(),
        index,
        position_ms,
    };
    let bytes = serde_json::to_vec(&place).map_err(std::io::Error::other)?;
    lj_core::atomic_file::write(&place_path(path), &bytes)
}

/// A stamp no other write has: the time, this process and a count of its own.
pub fn new_stamp() -> String {
    static STAMPS: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!(
        "{nanos:x}-{:x}-{:x}",
        std::process::id(),
        STAMPS.fetch_add(1, Ordering::Relaxed)
    )
}

/// Writes the state in one piece (a crash leaves the old file or the new one, never half).
pub fn save(path: &Path, saved: &SavedPlayback) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(saved).map_err(std::io::Error::other)?;
    lj_core::atomic_file::write(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, duration: Option<i64>) -> SavedTrack {
        SavedTrack {
            id: id.into(),
            path: Some(format!("/music/{id}.flac")),
            title: Some(id.to_uppercase()),
            duration_ms: duration,
            ..SavedTrack::default()
        }
    }

    #[test]
    fn the_last_row_played_out_starts_over_and_others_keep_their_place() {
        let mut saved = SavedPlayback {
            queue: vec![track("a", Some(200_000)), track("b", Some(200_000))],
            index: 1,
            position_ms: 199_000,
            ..SavedPlayback::default()
        };
        assert_eq!(saved.start(), Some((1, 0)));
        saved.position_ms = 150_000;
        assert_eq!(saved.start(), Some((1, 150_000)));
        saved.index = 0;
        saved.position_ms = 199_000;
        assert_eq!(saved.start(), Some((0, 199_000)));
        saved.queue.clear();
        assert_eq!(saved.start(), None);
    }

    #[test]
    fn positions_while_playing_are_saved_to_ten_seconds() {
        assert_eq!(resume_position_ms(123_456, true), 120_000);
        assert_eq!(resume_position_ms(123_456, false), 123_456);
        assert_eq!(resume_position_ms(-5, false), 0);
    }

    #[test]
    fn a_hand_edited_file_is_brought_into_range() {
        let text = r#"{"queue":[{"id":"x","duration_ms":5}],"index":7,"volume":9.5,
            "crossfade_seconds":99,"equalizer":{"enabled":true,"levels":[99999,-99999],"bass":-4,"preamp":5}}"#;
        let path = std::env::temp_dir().join(format!("lj-persist-{}.json", std::process::id()));
        std::fs::write(&path, text).unwrap();
        let saved = load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(saved.volume, 1.0);
        assert_eq!(saved.crossfade_seconds, sanitize_crossfade_seconds(99));
        assert_eq!(saved.start(), Some((0, 0)));
        let eq = saved.equalizer.settings();
        assert_eq!(eq.levels[0], BAND_LEVEL_RANGE.1);
        assert_eq!(eq.levels[1], BAND_LEVEL_RANGE.0);
        assert_eq!(eq.levels[2], 0);
        assert_eq!(eq.bass, BASS_RANGE.0);
        assert_eq!(eq.preamp, PREAMP_RANGE.1);
    }

    #[test]
    fn a_torn_file_is_kept_aside_for_the_next_save_not_to_write_over() {
        let dir = std::env::temp_dir().join(format!("lj-persist-torn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("playback.json");
        std::fs::write(&path, br#"{"queue":[{"id":"x""#).unwrap();
        assert!(load(&path).is_none());
        assert!(!path.exists());
        assert_eq!(
            std::fs::read(dir.join("playback.json.bad")).unwrap(),
            br#"{"queue":[{"id":"x""#
        );
        assert!(load(&path).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A saved queue that cannot be read (here: no permission) is not taken for a broken one: it
    /// stays where it is, and the clean start's saves do not write an empty queue over it.
    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_stays_and_is_not_written_over() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("lj-persist-unread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("playback.json");
        let mine = SavedPlayback {
            queue: vec![track("mine", Some(1000))],
            index: 0,
            ..SavedPlayback::default()
        };
        save(&path, &mine).unwrap();
        let before = std::fs::read(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&path).is_ok() {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        assert!(load(&path).is_none());
        assert!(save(&path, &SavedPlayback::default()).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(!dir.join("playback.json.bad").exists());
        assert_eq!(load(&path).unwrap().queue.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
