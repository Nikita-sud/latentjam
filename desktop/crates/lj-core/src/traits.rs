// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The seams: each trait is implemented once for every OS (or once for all of them) outside the
//! core, so the core never touches a device, a decoder library or an OS API.

use std::path::{Path, PathBuf};

use crate::model::TagInfo;
use crate::Result;

/// Reads tags and the duration of one file.
pub trait TagReader: Send + Sync {
    fn read(&self, path: &Path) -> Result<TagInfo>;
}

/// The shape of decoded audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PcmFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

/// Decodes one open file into interleaved `f32` samples.
pub trait Decoder: Send {
    fn format(&self) -> PcmFormat;
    /// Total length if the container says so.
    fn duration_ms(&self) -> Option<u64>;
    /// Replaces the content of `out` with the next block of interleaved samples and returns the
    /// number of frames in it. `Ok(0)` means the end of the file.
    fn read(&mut self, out: &mut Vec<f32>) -> Result<usize>;
    /// Moves to `ms` from the start and returns where it actually landed.
    fn seek(&mut self, ms: u64) -> Result<u64>;
}

/// Opens decoders. One per process; the player calls it for every track.
pub trait DecoderFactory: Send {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>>;
}

/// A sound device (or a stand-in for one) that plays interleaved `f32`.
pub trait AudioOutput: Send {
    /// Opens the device for `format`, or reopens it when the format changes. Resets
    /// [`played_frames`](Self::played_frames).
    fn configure(&mut self, format: PcmFormat) -> Result<()>;
    /// Queues samples, blocking while the device's buffer is full. Must not be called while paused.
    fn write(&mut self, samples: &[f32]) -> Result<()>;
    /// The track's last samples have been written: anything the output still holds back (a
    /// resampler's tail) must now be queued. `written_frames` covers it afterwards.
    fn end_of_track(&mut self) -> Result<()> {
        Ok(())
    }
    fn set_paused(&mut self, paused: bool);
    /// Frames the device has taken since the last `configure` or `flush`.
    fn played_frames(&self) -> u64;
    /// Frames written since the last `configure` or `flush`.
    fn written_frames(&self) -> u64;
    /// Drops queued audio and resets both counters, for seek and track changes.
    fn flush(&mut self);
    fn close(&mut self);
}

/// What the system media controls (MPRIS, SMTC, Now Playing) show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub position_ms: u64,
    pub playing: bool,
}

/// A button pressed in the system media controls or on a keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaButton {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,
    SeekTo(u64),
}

/// System media controls. Declared now so every OS fills the same shape later; nothing implements
/// it yet.
pub trait MediaControls: Send {
    fn set_now_playing(&mut self, now: Option<&NowPlaying>);
    fn set_button_handler(&mut self, handler: Box<dyn Fn(MediaButton) + Send>);
}

/// Where the app keeps what it must remember (`data`) and what it can rebuild (`cache`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDirs {
    pub data: PathBuf,
    pub cache: PathBuf,
}
