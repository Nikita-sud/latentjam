// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the chain's leaves read from the snapshot (`SmartSnapshot.kt`, `SnapshotTrack`,
//! `TrackMeta` in `MetadataRerank.kt`) and from the marked playlists (`CompanionMembership.kt`).
//!
//! Rows are snapshot rows (`Int` in Kotlin, always `>= 0` where these leaves ask).

/// The snapshot as `JourneySequencer.kt`, `ThemePool.kt` and `Rerank.kt` read it.
pub trait ChainSpace {
    /// `SmartSnapshot.size`.
    fn size(&self) -> usize;

    /// `SmartSnapshot.centeredCosine(rowA, rowB)`: the centred audio rows' dot product.
    fn centered_cosine(&self, row_a: usize, row_b: usize) -> f32;

    /// `SmartSnapshot.descriptorCosine(rowA, rowB)`: null when the descriptor space is absent or
    /// either row has no descriptor.
    fn descriptor_cosine(&self, row_a: usize, row_b: usize) -> Option<f32>;

    /// `SmartSnapshot.textCosine(rowA, rowB)`.
    fn text_cosine(&self, row_a: usize, row_b: usize) -> Option<f32>;

    /// `SmartSnapshot.centeredCosines(reference)`: [`Self::centered_cosine`] of `reference` with
    /// every row, the same floats.
    fn centered_cosines(&self, reference: usize) -> Vec<f32>;

    /// `SmartSnapshot.descriptorCosines(reference)`: set where `hasDescriptor` is, 0 elsewhere;
    /// null when the space is absent or `reference` has no descriptor.
    fn descriptor_cosines(&self, reference: usize) -> Option<Vec<f32>>;

    /// `SmartSnapshot.hasDescriptor`.
    fn has_descriptor(&self) -> Option<&[bool]>;

    /// `SnapshotTrack.energy`: the library energy percentile, NaN when unknown.
    fn energy(&self, row: usize) -> f32;

    /// `TrackMeta.sharesArtistWith` between two rows' tracks.
    fn shares_artist(&self, row_a: usize, row_b: usize) -> bool;

    /// `TrackMeta.genreFamilies` (a set: no family twice).
    fn genre_families(&self, row: usize) -> &[String];

    /// `TrackMeta.language`.
    fn language(&self, row: usize) -> Option<&str>;

    /// `TrackMeta.eraYear` (`originalYear ?: year`).
    fn era_year(&self, row: usize) -> Option<i32>;
}

/// What `JourneySequencer.adjust` reads from a `CompanionMembership`.
pub trait CompanionWeights {
    /// `CompanionMembership.sharesGroup`.
    fn shares_group(&self, row_a: usize, row_b: usize) -> bool;

    /// `CompanionMembership.weight`: the specificity of the smallest shared group, 0 for none.
    fn weight(&self, row_a: usize, row_b: usize) -> f32;
}
