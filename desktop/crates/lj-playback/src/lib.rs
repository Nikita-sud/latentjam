// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The app's playback rules, ported from its Kotlin `core/playback` package, and the
//! [`session::PlaybackSession`] that renders a queue into output samples with them.
//!
//! Every module below names the Kotlin file it ports. Decisions behave as the Kotlin does and
//! the numeric code keeps Kotlin's `Float`/`Double` types and order of operations (see [`kt`]).

#![forbid(unsafe_code)]

pub mod kt;
pub mod model;
pub mod random;

// Queue and transport rules.
pub mod pending_work;
pub mod playable_request;
pub mod queue_refresh;
pub mod queue_transitions;
pub mod sleep_timer;
pub mod smart_queue;
pub mod starts;
pub mod temporary;

// Transitions between tracks.
pub mod adaptive_crossfade;
pub mod cover_tile;
pub mod crossfade;
pub mod fade_entry;
pub mod gapless;
pub mod segment_completion;
pub mod sound_edges;
pub mod transport_fade;

// Equalizer, level and loudness.
pub mod equalizer;
pub mod frequency_response;
pub mod library_loud_jump;
pub mod loudness;
pub mod native_equalizer;
pub mod peak_limiter;
pub mod preamp_routes;
pub mod resampler;
pub mod software_equalizer;

// Search, output and colour helpers.
pub mod output_recovery;
pub mod search;
pub mod search_fold;
pub mod track_color;

// The renderer.
pub mod ring;
pub mod session;
pub mod source;

pub use model::{
    NowPlaying, PlaybackStart, RepeatMode, ShuffleMode, StartCause, TrackDescriptor, TrackId,
    PREVIOUS_RESTART_THRESHOLD_MS,
};
