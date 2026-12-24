// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The text and metadata layer of the SMART chain: artist credits as sets of keys, the artist
//! knowledge and its adapter, genre families, title and version keys, the metadata multipliers
//! and the queue classes, with the engine's helpers that build a track's metadata.
//!
//! | Kotlin (core/smart, `smart`) | here |
//! |---|---|
//! | `text/ArtistSets.kt` | [`artist_sets`] |
//! | `text/EntityAliases.kt` | [`entity_aliases`] |
//! | `text/ArtistKnowledge.kt`, `text/ArtistKnowledgePack.kt` (what `lj-analysis` lacks) | [`knowledge`] |
//! | `text/ArtistAdapter.kt` | [`adapter`] |
//! | `text/HtmlEntities.kt` | [`html_entities`] |
//! | `text/CreditSegments.kt` | [`credit_segments`] |
//! | `Genres.kt`, `chain/GenreSets.kt` | [`genres`] |
//! | `chain/MetadataRerank.kt`, `HabitSlots.artistKey` | [`metadata`] |
//! | `chain/QueueClasses.kt` | [`queue_classes`] |
//! | `DefaultSimilarityEngine.kt` text helpers | [`engine_text`] |
//! | `UnicodeNormalization.kt`, `UnicodeCategory.android.kt` | [`unicode`] |
//!
//! Kotlin/JVM string and regex behaviour is [`crate::kt::strings`]; `Math.tanh` is
//! [`crate::kt::fdlibm`]. The Kotlin reference is the JVM (JDK 21: Unicode 15.0 tables, ASCII `\s` and `\b`).

pub mod adapter;
pub mod artist_sets;
pub mod credit_segments;
pub mod engine_text;
pub mod entity_aliases;
pub mod genres;
pub mod html_entities;
pub mod knowledge;
pub mod metadata;
pub mod queue_classes;

pub use adapter::ArtistAdapter;
pub use artist_sets::{ArtistSet, KnownArtistTable, KnownArtists, NoKnownArtists};
pub use engine_text::{AlbumGuess, ArtistExclusion, EngineText};
pub use entity_aliases::EntityAliases;
pub use knowledge::SmartKnowledge;
pub use lj_library::text_unicode as unicode;
pub use metadata::{TrackMeta, TrackMetaFields};
pub use queue_classes::QueueClasses;
