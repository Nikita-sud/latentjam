// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Lowers the calling thread's priority, so background work (covers) yields to the sound and the
//! window, and hands freed heap memory back to the system after such work. The functions live in
//! `lj-platform`, shared with the analysis process.

pub use lj_platform::prio::{give_back_freed_memory, lower_this_thread};
