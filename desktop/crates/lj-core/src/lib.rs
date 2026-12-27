// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The part of the desktop app that knows nothing about the operating system, the screen, the sound
//! device or any decoder. Other crates plug into it through the traits in [`traits`].

pub mod atomic_file;
pub mod channel_layout;
pub mod copy_in;
pub mod error;
pub mod filename;
pub mod library;
pub mod model;
pub mod pathcodec;
pub mod reach;
pub mod tag_saves;
pub mod traits;

pub use channel_layout::{ChannelLayout, MatrixMixdown};
pub use error::{Error, Result};
pub use model::{track_key, TagInfo, Track, TrackId};
pub use reach::ScanReach;
pub use traits::{
    AppDirs, Artwork, AudioOutput, Decoder, DecoderFactory, MediaButton, MediaCommand,
    MediaControls, MediaDetails, MediaRepeat, NowPlaying, OutputEvent, PcmFormat, RenderCallback,
    SeekWarmup, TagReader, Wake,
};
