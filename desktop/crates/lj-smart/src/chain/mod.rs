// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The chain package (`core/smart/.../smart/chain/` and a few files beside it): the chain itself
//! ([`SmartChain`]), the metadata fallback, constants, small pure functions, the journey order,
//! the queue theme and the engine's configuration. Each file names the Kotlin file it ports.
//!
//! The chain's own snapshot (`SmartSnapshot.kt`) is ported in [`crate::snapshot`]; the code here
//! reads it through [`space::ChainSpace`], which names exactly what the chain reads from it, and
//! [`snapshot_space::ChainSnapshot`] implements that trait with each row's `TrackMeta`.

// `!(x > y)` keeps Kotlin's NaN behaviour visible, and index loops keep its order of operations.
#![allow(clippy::neg_cmp_op_on_partial_ord, clippy::needless_range_loop)]

pub mod chain_config;
pub mod companion;
pub mod engine_config;
pub mod engine_types;
pub mod journey;
pub mod metadata_fallback;
pub mod rerank;
pub mod smart_chain;
pub mod snapshot_space;
pub mod space;
pub mod theme_pool;
pub mod transition_fit;
pub mod tuning;

pub use companion::CompanionMembership;
pub use engine_config::SmartEngineConfig;
pub use journey::JourneySequencer;
pub use smart_chain::{ChainResult, ChainWalk, PickTrace, SmartChain};
pub use snapshot_space::ChainSnapshot;
pub use space::{ChainSpace, CompanionWeights};
pub use theme_pool::ThemePool;
pub use tuning::{ChainTuning, CompanionPoints};
