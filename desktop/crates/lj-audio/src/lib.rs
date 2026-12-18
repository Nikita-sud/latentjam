// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Default implementations of the core's audio seams that work on every desktop OS: the app's own
//! decoders, the app's own tag code, cpal
//! for the sound device, and a device-less output for tests.

pub mod convert;
#[cfg(target_os = "macos")]
mod coreaudio_ffi;
mod cpal_output;
mod decoder;
mod device_watch;
pub mod downmix;
mod durations;
mod null_output;
mod output_device;
mod tags;
#[cfg(windows)]
mod wasapi_watch;

pub use cpal_output::{CpalOutput, RatePolicy};
pub use decoder::AppDecoders;
pub use device_watch::{on_output_devices_changed, output_devices_watched};
pub use null_output::NullOutput;
pub use output_device::{
    list_output_devices, refresh_output_devices, OutputChoice, OutputDevice, OutputDeviceId,
    OutputKind, OutputSelection, REOPEN_CHOICE_CHANGED, REOPEN_CHOSEN_BACK, SYSTEM_DEFAULT_STORED,
};
pub use tags::OwnTagReader;

use lj_core::AudioOutput;

/// Environment variable that replaces the sound device: `null` plays into nothing in real time,
/// `wav:<path>` does the same and records what was played into a 16-bit WAV file.
pub const OUTPUT_ENV: &str = "LATENTJAM_AUDIO_OUTPUT";

/// The output chosen by [`OUTPUT_ENV`], else the system's default sound device.
pub fn default_output() -> Box<dyn AudioOutput> {
    default_output_with(OutputSelection::default())
}

/// The output chosen by [`OUTPUT_ENV`], else the sound device `selection` names (the null and WAV
/// outputs ignore it). Keep a clone of `selection` to change the device while it plays.
pub fn default_output_with(selection: OutputSelection) -> Box<dyn AudioOutput> {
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
        _ => Box::new(CpalOutput::with_selection(
            RatePolicy::from_env(),
            selection,
        )),
    }
}
