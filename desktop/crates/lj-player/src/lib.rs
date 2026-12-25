// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The desktop player: the playback session (lj-playback) fed by the app's decoders through a
//! converter that keeps gapless joins continuous ([`chain`]), sounding through an
//! [`lj_core::AudioOutput`] that pulls samples, driven by commands on a thread of its own
//! ([`Player`]), remembered across restarts ([`persist`]), written to the listening history
//! ([`history`]) and shown in the system's media controls. A SMART queue is topped up through
//! a [`SmartPlanner`] ([`smart`]).

pub mod chain;
mod core;
pub mod history;
pub mod levels;
pub mod loudness;
pub mod opener;
pub mod persist;
mod player;
pub mod queue_row;
pub mod smart;
mod source;
mod state;

pub use crate::core::{
    expand_opened, expand_opened_with, read_artwork, Clock, Listener, PlayerConfig, PlayerCore,
    OPEN_DEPTH, OPEN_LIMIT,
};
pub use player::Player;
pub use queue_row::QueueRow;
pub use smart::{ChannelPlanner, SmartAnswer, SmartPlanner, SmartRequest};
pub use source::{QueueSource, QueueSourceKind};
pub use state::{
    ClearOutcome, Command, FailedFile, HistoryClearing, PlayerErrorKind, PlayerState, SleepRequest,
    DEVICE_ERROR,
};

pub use lj_history::types::PickSurface;
pub use lj_playback::model::{RepeatMode, ShuffleMode, TrackDescriptor, TrackId};
pub use lj_playback::sleep_timer::SleepTimerState;
