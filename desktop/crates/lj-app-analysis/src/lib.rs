// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The library analysis in the desktop app.
//!
//! The analysis runs in a process of its own: the app's program started with [`WORKER_ARG`]
//! ([`worker`]). That keeps three things out of the window's process:
//!
//! - a decoder that panics: the release build aborts on a panic, and in this process that ends the
//!   analysis, not the music; the track it was on is named before its decoder runs, tried again
//!   alone, and given up on (remembered as failed until the file changes) when it does it again;
//! - the models' memory: they are loaded when there is something to analyse and go with the
//!   process, which ends a minute after its work is done;
//! - its priority: the whole process runs at a lower priority (nice 10 / utility QoS / below
//!   normal), so the sound and the window come first.
//!
//! [`service::Analysis`] is the scheduler in the app ([`service`]): it starts the process after a
//! scan with the library, passes on the pause (kept across restarts), whether music plays
//! (lj-analysis narrows to one worker with a rest between windows then) and the battery (the
//! phone's rule: wait at 15 % unplugged until 20 % or power; slower on any battery, where the phone
//! slows in Battery Saver), restarts it
//! after a crash, and on exit tells it to cancel, which saves what is done (lj-analysis writes
//! every file to a temporary file, synced, then renamed over the old one, so a process ended at
//! any moment leaves the previous or the new file, never half of one).
//!
//! Track identity is the phone's: the library's key per track, and a sound vector is made again
//! when the file's revision (size and modification time, as the iOS app's own files), its path or
//! its length changes, unless the change is a tag save of this program, which leaves the sound as
//! it was ([`lj_core::tag_saves`]); tracks no longer in a fully readable library lose their rows;
//! hidden tracks keep theirs.

pub mod backend;
pub mod engine;
pub mod eta;
pub mod limit;
pub mod order;
pub mod protocol;
pub mod service;
pub mod worker;

pub use service::{
    locate_models, Analysis, Config, Failure, FailureReason, FirstReply, FirstRows, Slower, State,
    Status, StopReason,
};
pub use worker::{worker_main, WORKER_ARG};

#[cfg(test)]
mod tests;
