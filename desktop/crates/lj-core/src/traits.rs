// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The seams: each trait is implemented once for every OS (or once for all of them) outside the
//! core, so the core never touches a device, a decoder library or an OS API.

use std::path::{Path, PathBuf};

use crate::channel_layout::ChannelLayout;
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
    /// Where each channel of [`read`](Self::read)'s output plays. Decoders give their channels in
    /// the canonical order (see [`crate::channel_layout`]); the default is the conventional layout
    /// for the channel count, which a decoder overrides when its file names other speakers.
    fn channel_layout(&self) -> ChannelLayout {
        ChannelLayout::default_for(self.format().channels)
    }
}

/// Opens decoders. One per process; the player calls it for every track.
pub trait DecoderFactory: Send {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>>;
}

/// The audio-thread side of playback: fills an interleaved `f32` buffer (whole frames, at the
/// format [`AudioOutput::open`] returned) with the next samples. Called from the device's own
/// thread: it must not allocate, lock or block.
pub type RenderCallback = Box<dyn FnMut(&mut [f32]) + Send + 'static>;

/// Something the device reported that the player must act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputEvent {
    /// The system moved the stream to another device, or the device changed its format: open again
    /// and play on at whatever format the device has now.
    DeviceChanged,
    /// The device went away (unplugged, disabled). Open again on whatever is the default now.
    DeviceLost(String),
}

/// A sound device (or a stand-in for one) that pulls interleaved `f32` from a render callback.
///
/// The player opens it, learns the format the device runs at, builds its renderer for exactly that
/// format and hands it over with [`start`](Self::start); from then on the device's thread calls the
/// renderer whenever it needs samples. Nothing converts after the callback: rate and channel
/// conversion happen before it, where allocation is allowed.
pub trait AudioOutput: Send {
    /// Opens the default device (dropping any stream already running) and returns the format the
    /// render callback will be called with. `preferred` is the format of the music about to play;
    /// an output only follows it where that changes no setting outside the app.
    fn open(&mut self, preferred: PcmFormat) -> Result<PcmFormat>;
    /// Starts calling `render` from the audio thread, at the format [`open`](Self::open) returned.
    fn start(&mut self, render: RenderCallback) -> Result<()>;
    /// Stops (`true`) or resumes calling the render callback, which is kept. A stopped stream
    /// costs no processor time.
    fn set_paused(&mut self, paused: bool);
    /// Stops the stream and drops the render callback.
    fn stop(&mut self);
    /// The next thing the device reported, if any.
    fn poll_event(&mut self) -> Option<OutputEvent>;
    /// The format [`open`](Self::open) would give now, without touching the running stream: after
    /// a [`OutputEvent::DeviceChanged`] the player opens again only when this differs from the
    /// format it plays at.
    fn device_format(&mut self, preferred: PcmFormat) -> Result<PcmFormat>;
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

/// The playing track's cover for the system media controls: the picture exactly as embedded in
/// the file (JPEG or PNG bytes), shared, sent once when the track changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Artwork {
    pub bytes: std::sync::Arc<[u8]>,
    /// "image/jpeg" or "image/png".
    pub mime: String,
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

/// System media controls: macOS and Windows implement it in lj-platform; Linux (MPRIS over D-Bus)
/// does not yet.
pub trait MediaControls: Send {
    fn set_now_playing(&mut self, now: Option<&NowPlaying>);
    fn set_button_handler(&mut self, handler: Box<dyn Fn(MediaButton) + Send>);
    /// The playing track's cover, or none (no track, or a file without one). Called when the
    /// track changes, before its `set_now_playing`. Controls that show no artwork ignore it.
    fn set_artwork(&mut self, artwork: Option<Artwork>) {
        let _ = artwork;
    }
}

/// Where the app keeps what it must remember (`data`) and what it can rebuild (`cache`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDirs {
    pub data: PathBuf,
    pub cache: PathBuf,
}
