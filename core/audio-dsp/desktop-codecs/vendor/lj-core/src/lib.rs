// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Android subset modified by LatentJam. See desktop-codecs/README.md.

use std::path::Path;
pub mod channel_layout;
mod error;

pub use channel_layout::{ChannelLayout, MatrixMixdown};
pub use error::{Error, Result};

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
