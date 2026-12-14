// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest write/FaultFiles.kt, CrashHarness.kt, WriteFixtures.kt
//
// The harness of the durable-writer tests. Kotlin's `PowerLoss` Error is a panic with a
// `PowerLoss` payload (see `power_loss`); the fixtures reuse the byte builders of the other test
// support dirs, read only. Each test file uses a part of this module.

#![allow(dead_code, unused_imports)]

#[path = "../facts_support/mod.rs"]
pub mod facts;
#[path = "../id3a_support/mod.rs"]
pub mod id3a;
#[path = "../mp4_support/mod.rs"]
pub mod mp4;
#[path = "../xiph_support/mod.rs"]
pub mod xiph;

pub mod crash_harness;
pub mod fault_files;
pub mod power_loss;
pub mod wrappers;
pub mod write_fixtures;

pub use crash_harness::TRACK;
pub use fault_files::{FaultDirectory, FaultFiles, FaultReplacer, NodeFile};
pub use power_loss::{catch_power_loss, PowerLoss};
pub use write_fixtures::Case;

use std::collections::BTreeSet;

/// A set of store names, as Kotlin's `setOf(...)`.
pub fn names(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}
