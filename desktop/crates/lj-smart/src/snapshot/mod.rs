// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The numeric layer under the chain: the library as one press sees it.
//!
//! Ported from the Kotlin `core/smart` (`smart/chain/`): `SmartSnapshot.kt` ([`build`], [`rows`],
//! [`hub`], [`kernel`]), `CentredRows.kt` ([`centred`]), `LibraryEnergy.kt` ([`energy`]),
//! `SemanticZ.kt` ([`semantic_z`]), `Reanchor.kt` ([`reanchor`]), `Rerank.kt` ([`rerank`]) and the
//! pure part of `DefaultSimilarityEngine.snapshotFor` ([`engine`]).
//!
//! The values are the JVM's bit for bit: `Float` is `f32`, `Double` is `f64`, sums run left to right
//! in dimension order, no fused multiply-add, square roots in double where the Kotlin takes them in
//! double. The vector tables the snapshot reads are `lj_analysis::index::VectorTable` (the phone's
//! `InMemoryVectorIndex` over heap or half rows); a press hands their rows over as [`SmartTrack`]s.

pub mod build;
pub mod centred;
pub mod energy;
pub mod engine;
pub mod hub;
pub mod kernel;
pub mod kt;
pub mod reanchor;
pub mod rerank;
pub mod rows;
pub mod semantic_z;

pub use build::{
    BuildOptions, SmartSnapshot, SmartTrack, SnapshotTrack, AUDIO_DIM, DEGENERATE_NORM_EPS,
    DESCRIPTOR_DIM, TEXT_DIM,
};
pub use centred::CentredRows;
pub use kernel::{batch_dots, BatchDotProducts, Portable};
pub use rows::ScaledRows;
