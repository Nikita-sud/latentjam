// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! `lj-analysis`: the library analysis of the desktop app, computed and stored as the phone does
//! it, so a backup's analysis files move between the two.
//!
//! - [`audio`]: a track's 960-d sound vector (three 10-s windows, `mnv4_audio.onnx`).
//! - [`text`]: the trusted text string, its tokenizer and the 384-d text vector.
//! - [`semantic`]: the semantic head's energy score over the stored sound vectors.
//! - [`store`]: the phone's `LJIX` files (float and half rows, segments, one file per version).
//! - [`library`]: the tables, their identities and invalidation, and their files.
//! - [`scheduler`]: the background pass (workers, pause/resume/cancel, playback throttling).
//!
//! ```no_run
//! use std::sync::{Arc, Mutex};
//! use lj_analysis::{library::Library, scheduler::{Analyzer, Models, Options}};
//! let models = Models::load(std::path::Path::new("ml"))?;
//! let library = Arc::new(Mutex::new(Library::open_dir(std::path::Path::new("data"))));
//! let tracks = Vec::new(); // the library's tracks
//! let pass = Analyzer::start(Arc::clone(&library), models, tracks, Options::default());
//! pass.set_playback_active(true);
//! let progress = pass.wait();
//! let vector = library.lock().unwrap().audio_vector("track-key");
//! # let _ = (progress, vector);
//! # Ok::<(), lj_analysis::Error>(())
//! ```

#![forbid(unsafe_code)]

pub mod assets;
pub mod audio;
pub mod bytes;
pub mod half;
pub mod identity;
pub mod index;
pub mod library;
pub mod scheduler;
pub mod semantic;
pub mod store;
pub mod text;
mod unicode;

/// The Unicode version of the character tables the tokenizer and the text rules use (Android's
/// ICU differs by device; see the crate's notes).
pub use unicode::{kotlin_is_blank, UNICODE_VERSION};

#[cfg(test)]
mod kotlin_random;
#[cfg(test)]
mod testutil;

use std::fmt;

/// A model or asset that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A model file is missing, unreadable, of another version, or failed to run.
    Model(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Model(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}
