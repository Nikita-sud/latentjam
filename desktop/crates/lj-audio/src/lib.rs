// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Default implementations of the core's audio seams that work on every desktop OS: the app's own
//! decoders, the app's own tag code, cpal
//! for the sound device, and a device-less output for tests.

pub mod convert;
mod cpal_output;
mod decoder;
pub mod downmix;
mod durations;
mod null_output;
mod tags;

pub use cpal_output::{CpalOutput, RatePolicy};
pub use decoder::AppDecoders;
pub use null_output::NullOutput;
pub use tags::OwnTagReader;

use lj_core::AudioOutput;

/// Environment variable that replaces the sound device: `null` plays into nothing in real time,
/// `wav:<path>` does the same and records what was played into a 16-bit WAV file.
pub const OUTPUT_ENV: &str = "LATENTJAM_AUDIO_OUTPUT";

/// The output chosen by [`OUTPUT_ENV`], else the system's default sound device.
pub fn default_output() -> Box<dyn AudioOutput> {
    match std::env::var_os(OUTPUT_ENV) {
        Some(v) if v == "null" => {
            eprintln!("[audio] output: null");
            Box::new(NullOutput::new(None))
        }
        Some(v) if v.as_encoded_bytes().starts_with(b"wav:") => {
            // A test switch only, so a lossy reading of an odd path is acceptable.
            let s = v.to_string_lossy();
            let path = std::path::PathBuf::from(s.trim_start_matches("wav:"));
            eprintln!("[audio] output: wav {}", path.display());
            Box::new(NullOutput::new(Some(path)))
        }
        _ => Box::new(CpalOutput::new()),
    }
}
