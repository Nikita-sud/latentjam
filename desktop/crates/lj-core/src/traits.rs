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

/// How far back a seek starts decoding so that the decoder's state has settled at the target.
///
/// It is chosen by whoever opens a decoder ([`Decoder::set_seek_warmup`]) and matters to HE-AAC
/// only: what steers its high band and its stereo image is sent now and then, not with every
/// packet, so a decoder that starts mid-stream lacks it until it comes by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeekWarmup {
    /// The warm-up the analysis' stored sound vectors were made with. After a seek HE-AAC v2 may
    /// be mono until the stream's next parametric stereo header, and HE-AAC in Matroska may lack
    /// its highs until the next SBR header. Its samples must not change: it is the default so
    /// that nobody gets other ones by accident.
    #[default]
    Frozen,
    /// Back to the headers the target needs, within a bound: what a listener should hear.
    /// Playback asks for it.
    Full,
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
    /// Chooses the warm-up of the seeks that follow; [`SeekWarmup::Frozen`] until it is called.
    /// Only the AAC decoders (MP4, ADTS, Matroska) have two; the others ignore it.
    fn set_seek_warmup(&mut self, _warmup: SeekWarmup) {}
}

/// Opens decoders. One per process; the player calls it for every track.
pub trait DecoderFactory: Send {
    fn open(&self, path: &Path) -> Result<Box<dyn Decoder>>;
}

/// The audio-thread side of playback: fills an interleaved `f32` buffer (whole frames, at the
/// format [`AudioOutput::open`] returned) with the next samples. Called from the device's own
/// thread: it must not allocate, lock or block.
pub type RenderCallback = Box<dyn FnMut(&mut [f32]) + Send + 'static>;

/// Wakes the thread that drives an output (the player's): called from another thread when there
/// is news for it to take in, so that thread can sleep with no timer until then. It must be quick
/// and must not block.
pub type Wake = std::sync::Arc<dyn Fn() + Send + Sync>;

/// Something the device reported that the player must act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputEvent {
    /// The system moved the stream to another device, or the device changed its format: open again
    /// and play on at whatever format the device has now.
    DeviceChanged,
    /// The device went away (unplugged, disabled). Open again on whatever is the default now.
    DeviceLost(String),
    /// What the music played through was pulled out or switched off (headphones, a Bluetooth
    /// speaker): pause, so that it does not go on aloud through whatever is the default now, and
    /// open again there.
    Unplugged,
    /// Nothing broke: the output should be opened again because of the listener's choice (another
    /// device was chosen, or the chosen device came back while the default stood in for it). Open
    /// again keeping the place and whether it plays; this is not an error to show.
    Reopen,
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
    /// Called whenever [`poll_event`](Self::poll_event) may have something new (the device
    /// reported, the list of devices changed), so the player need not ask on a timer. Never from
    /// the render callback. An output that reports nothing on its own may ignore it.
    fn set_wake(&mut self, wake: Wake) {
        let _ = wake;
    }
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
/// the file when it is a JPEG or PNG, else a PNG made from it (lj-platform
/// `pictures::media_artwork`); shared, sent once when the track changes.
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

/// The repeat mode, for controls that show and change it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MediaRepeat {
    #[default]
    Off,
    /// The whole queue.
    All,
    /// The playing track.
    One,
}

/// What some system media controls show beyond [`NowPlaying`] (MPRIS on Linux shows all of it;
/// the macOS and Windows panels none). Sent when any of it changes, followed by a
/// `set_now_playing`, with which it takes effect (so a new track's details and its title go out
/// together).
#[derive(Clone, Debug, PartialEq)]
pub struct MediaDetails {
    /// The playing track's id in the app (the library's key): tells two tracks apart even when
    /// their titles are the same.
    pub track_id: String,
    /// The audio file.
    pub path: Option<PathBuf>,
    /// Every artist, one per entry (where [`NowPlaying::artist`] is the one credit line).
    pub artists: Vec<String>,
    pub album_artists: Vec<String>,
    pub genres: Vec<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub repeat: MediaRepeat,
    /// Whether the queue plays in a shuffled order (any shuffle mode).
    pub shuffle: bool,
    /// 0.0 to 1.0.
    pub volume: f32,
    pub can_go_next: bool,
    pub can_go_previous: bool,
}

impl Default for MediaDetails {
    fn default() -> Self {
        MediaDetails {
            track_id: String::new(),
            path: None,
            artists: Vec::new(),
            album_artists: Vec::new(),
            genres: Vec::new(),
            track_number: None,
            disc_number: None,
            repeat: MediaRepeat::Off,
            shuffle: false,
            volume: 1.0,
            can_go_next: true,
            can_go_previous: true,
        }
    }
}

impl MediaDetails {
    /// The values of a field stored as one text with its values joined by "; " (the tag readers'
    /// way with several genres or album artists); blank values are dropped.
    pub fn split_joined(text: &str) -> Vec<String> {
        text.split("; ")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
            .collect()
    }
}

/// What some system media controls ask of the program beyond the transport buttons (MPRIS on
/// Linux: its properties can be set, and it can open a file, raise the window or quit).
#[derive(Clone, Debug, PartialEq)]
pub enum MediaCommand {
    SetRepeat(MediaRepeat),
    SetShuffle(bool),
    /// 0.0 or more; 1.0 is full volume.
    SetVolume(f32),
    /// Play this file.
    OpenFile(PathBuf),
    /// Bring the window to the front.
    Raise,
    Quit,
}

/// System media controls: lj-platform implements it for macOS ("Now Playing"), Windows (the
/// System Media Transport Controls) and Linux (MPRIS over D-Bus).
pub trait MediaControls: Send {
    fn set_now_playing(&mut self, now: Option<&NowPlaying>);
    fn set_button_handler(&mut self, handler: Box<dyn Fn(MediaButton) + Send>);
    /// The playing track's cover, or none (no track, or a file without one). Called when the
    /// track changes, before its `set_now_playing`. Controls that show no artwork ignore it.
    fn set_artwork(&mut self, artwork: Option<Artwork>) {
        let _ = artwork;
    }
    /// More about the track and the player (see [`MediaDetails`]); with no track, the player's
    /// own settings or `None`. Takes effect with the next `set_now_playing`. Controls that show
    /// none of it ignore it.
    fn set_details(&mut self, details: Option<&MediaDetails>) {
        let _ = details;
    }
    /// Where the commands of [`MediaCommand`] go. Controls that send none ignore it; MPRIS offers
    /// `Raise` and `Quit` to clients only once a handler is set.
    fn set_command_handler(&mut self, handler: Box<dyn Fn(MediaCommand) + Send>) {
        let _ = handler;
    }
}

/// Where the app keeps what it must remember (`data`) and what it can rebuild (`cache`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDirs {
    pub data: PathBuf,
    pub cache: PathBuf,
}
