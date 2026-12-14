// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `LibraryLoudJump.kt`: whether a Music-library song on iOS is cued paused instead of
//! started. Apple's player takes no output level from the app, so a song it plays sounds at full
//! level whatever level was saved for the output. Pure, so tests hold every row.

/// The output level from which a song at full level is a jump the listener decides on: 6 dB
/// down, or more.
pub const LIBRARY_LOUD_JUMP_MILLIBELS: i32 = -600;

/// Whether a Music-library song about to start is cued paused, so the listener decides to hear
/// it at full level. `output_level_millibels` is the level saved for the output in use,
/// `output_key` that output's key.
///
/// It is no jump only for whoever already hears Apple's player on this very output:
/// `library_heard_last` says the last sound heard from the app came from Apple's player (or the
/// listener pressed Play on one of its songs; a start the app made by itself counts once
/// confirmed); `heard_on_output_key` names the output that was on. After the app's own engine,
/// after nothing, on another output, or when either output is unknown, it is a jump.
pub fn library_loud_jump(
    output_level_millibels: i32,
    output_key: Option<&str>,
    library_heard_last: bool,
    heard_on_output_key: Option<&str>,
) -> bool {
    if output_level_millibels > LIBRARY_LOUD_JUMP_MILLIBELS {
        return false;
    }
    let already_heard_here =
        library_heard_last && output_key.is_some() && output_key == heard_on_output_key;
    !already_heard_here
}

#[cfg(test)]
mod tests;
