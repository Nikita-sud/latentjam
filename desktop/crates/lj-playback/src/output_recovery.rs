// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `FileOutputRecovery.kt`: the rules behind getting the file player going again after
//! the system stopped its audio graph (on iOS a change of route or of the output's format stops
//! AVAudioEngine and nothing but the app restarts it). Pure, so tests hold every row; the platform
//! controller only gathers the facts and carries the answers out.

use std::collections::HashSet;

/// One output of the audio route: its id, and whether it is the device's own speaker or earpiece.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct OutputPort {
    pub uid: String,
    pub built_in: bool,
}

impl OutputPort {
    pub fn new(uid: &str, built_in: bool) -> OutputPort {
        OutputPort {
            uid: uid.to_string(),
            built_in,
        }
    }
}

/// Whether an output the music was playing through, other than the device's own, is gone from the
/// route: headphones unplugged, a Bluetooth speaker switched off, AirPlay ended. Music must not
/// carry on from the speaker then; it pauses. `before` is the route playback was last known to
/// sound on (empty when unknown: nothing is known to be lost), `now` the route at this moment.
/// (Kotlin takes two sets; the order of the slices does not matter.)
pub fn private_output_lost(before: &[OutputPort], now: &[OutputPort]) -> bool {
    // No route at all is nothing to play through either.
    if now.is_empty() {
        return !before.is_empty();
    }
    let present: HashSet<&str> = now.iter().map(|port| port.uid.as_str()).collect();
    before
        .iter()
        .any(|port| !port.built_in && !present.contains(port.uid.as_str()))
}

/// What the periodic look at the file player finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileOutputCheck {
    /// As it should be, or a recovery already under way decides.
    Nothing,
    /// The system stopped the graph under a playing track: re-cue and start again.
    Recover,
    /// Not playing and not to be restarted: say paused.
    Pause,
}

/// What to make of the file player while the app means to play (`playing`). `node_playing` is the
/// player node's own flag, `engine_running` the engine's. A stopped engine is the system's doing
/// (the app pauses the node first, and then no longer means to play), so it is restarted rather
/// than reported as a pause, unless `recovery_allowed` says that was tried too often just now.
/// `recovery_pending`: a recovery is between its re-cue and its restart.
pub fn file_output_check(
    playing: bool,
    node_playing: bool,
    engine_running: bool,
    recovery_pending: bool,
    recovery_allowed: bool,
) -> FileOutputCheck {
    match () {
        _ if !playing || recovery_pending => FileOutputCheck::Nothing,
        _ if node_playing && engine_running => FileOutputCheck::Nothing,
        _ if !engine_running => {
            if recovery_allowed {
                FileOutputCheck::Recover
            } else {
                FileOutputCheck::Pause
            }
        }
        _ => FileOutputCheck::Pause,
    }
}

/// What a recovery does once the route has had its moment to settle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutputResume {
    /// Start the re-cued track again.
    Resume,
    /// Nothing: it was paused meanwhile, or another item was loaded and owns the output.
    Leave,
    /// The app still means to play, and must not or cannot: pause, position kept.
    Pause,
}

/// Whether the track re-cued after a stop of the graph starts again. Never over a pause that came
/// meanwhile (the listener's, an interruption's, a device that went away), never for an item loaded
/// since (`same_item`), never into another app's sound (`other_audio_playing`) or an output with no
/// usable format (`output_ready`).
pub fn resume_after_output_change(
    playing: bool,
    same_item: bool,
    file_backend: bool,
    interrupted: bool,
    other_audio_playing: bool,
    output_ready: bool,
    private_output_lost: bool,
) -> OutputResume {
    if !playing || !same_item || !file_backend {
        OutputResume::Leave
    } else if interrupted || other_audio_playing || private_output_lost || !output_ready {
        OutputResume::Pause
    } else {
        OutputResume::Resume
    }
}

/// Whether one more recovery may be tried at `now_ms`, given when the last ones were (`recent_ms`,
/// same clock): an output that stops again as often as it is restarted is left paused instead of
/// being restarted for ever. Times after `now_ms` (a clock that restarted) do not count.
pub fn output_recovery_allowed(recent_ms: &[i64], now_ms: i64) -> bool {
    let recent = recent_ms
        .iter()
        .filter(|&&at| (0..OUTPUT_RECOVERY_WINDOW_MS).contains(&now_ms.wrapping_sub(at)))
        .count();
    recent < OUTPUT_RECOVERY_MAX as usize
}

pub const OUTPUT_RECOVERY_WINDOW_MS: i64 = 10_000;
pub const OUTPUT_RECOVERY_MAX: i32 = 3;

/// How long a re-cued track waits before it starts again: a pause for a device that went away, or
/// an interruption, lands first.
pub const OUTPUT_RECOVERY_SETTLE_MS: i64 = 150;

/// The Music library's persistent id in a track id of the form `ios-media:<id>` (unsigned decimal,
/// as the library scan wrote it), or `None` for any other id, an empty or non-digit id, or one past
/// `u64::MAX`.
pub fn media_library_persistent_id(track_id: &str) -> Option<u64> {
    let digits = track_id.strip_prefix(MEDIA_LIBRARY_ID_PREFIX)?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()
}

const MEDIA_LIBRARY_ID_PREFIX: &str = "ios-media:";

#[cfg(test)]
mod tests;
