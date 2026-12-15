// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The leaves of the chain package (`core/smart/.../smart/chain/` and a few files beside it):
//! constants, small pure functions, the journey order, the queue theme and the engine's
//! configuration. Each file names the Kotlin file it ports.
//!
//! The chain's own snapshot (`SmartSnapshot.kt`) is ported elsewhere; the code here reads it
//! through [`space::ChainSpace`], which names exactly what these leaves read from it, so the full
//! port can implement that trait for its snapshot. [`reference_space`] is a small stand-in
//! (centred rows computed as `SmartSnapshot.build` computes them) for the tests and the golden
//! check; it should merge into the snapshot port later.

// `!(x > y)` keeps Kotlin's NaN behaviour visible, and index loops keep its order of operations.
#![allow(clippy::neg_cmp_op_on_partial_ord, clippy::needless_range_loop)]

pub mod chain_config;
pub mod companion;
pub mod engine_config;
pub mod engine_types;
pub mod journey;
pub mod reference_space;
pub mod rerank;
pub mod snapshot_space;
pub mod space;
pub mod theme_pool;
pub mod transition_fit;
pub mod tuning;

pub use companion::CompanionMembership;
pub use engine_config::SmartEngineConfig;
pub use journey::JourneySequencer;
pub use snapshot_space::ChainSnapshot;
pub use space::{ChainSpace, CompanionWeights};
pub use theme_pool::ThemePool;
pub use tuning::{ChainTuning, CompanionPoints};
