// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of ArtistKnowledgeTest.kt (core/smart commonTest, `smart.text`), with tests of the
//! SMART-side lookups the Kotlin exercises only through the engine (`entity`, `knownArtists`,
//! `entityFacts`, `namedEntity`, `factsOfEntity`) on both pack layouts.

mod text_support;

use lj_analysis::text::{ArtistFacts, EntityIndex};
use lj_smart::text::artist_sets::{self, KnownArtists};
use lj_smart::text::knowledge::{PackRecords, ENTITY_KEY};
use lj_smart::text::SmartKnowledge;
use text_support::{
    entity_index_bytes, identity_adapter, knowledge_pack_tiny, knowledge_pack_tiny_compact,
};

fn half() -> f32 {
    1f32 / 2f32.sqrt()
}

fn entities() -> Option<EntityIndex> {
    EntityIndex::parse(entity_index_bytes(
        &[("alpha", &[0]), ("beta", &[1]), ("gamma", &[2])],
        3,
    ))
}

fn knowledge() -> SmartKnowledge {
    SmartKnowledge::new(entities(), Some(knowledge_pack_tiny(0)), None)
}

fn assert_vector(expected: &[f32], actual: Option<Vec<f32>>) {
    let values = actual.expect("a descriptor");
    assert_eq!(values.len(), expected.len());
    for (e, v) in expected.iter().zip(&values) {
        assert!((e - v).abs() <= 1e-6, "{expected:?} vs {values:?}");
    }
}

#[test]
fn a_known_artist_gets_its_entity_s_descriptor() {
    let h = half();
    assert_vector(
        &[0.0, h, h, 0.0],
        knowledge().descriptor(Some("Beta"), None, None),
    );
}

#[test]
fn a_collaboration_tag_falls_back_to_its_first_credited_artist() {
    let h = half();
    assert_vector(
        &[h, 0.0, 0.0, h],
        knowledge().descriptor(Some("Alpha & Beta"), Some("Alpha"), None),
    );
}

#[test]
fn an_artist_the_pack_misses_gets_the_adapter_s_guess_from_the_track_s_text_vector() {
    let adapter = identity_adapter(4);
    let knowledge = SmartKnowledge::new(entities(), Some(knowledge_pack_tiny(0)), Some(&adapter));
    let text = [1f32, 0.0, 0.0, 0.0];
    let guess = knowledge
        .descriptor(Some("Nobody"), None, Some(&text))
        .expect("a guess");
    assert!((guess[0] - 1.0).abs() <= 1e-4);
    // A known artist still reads the pack, whatever the text says.
    let h = half();
    assert_vector(
        &[0.0, h, h, 0.0],
        knowledge.descriptor(Some("Beta"), None, Some(&text)),
    );
    // Without a pack the adapter stays silent: it only fills the pack's gaps.
    assert!(SmartKnowledge::new(entities(), None, Some(&adapter))
        .descriptor(Some("Nobody"), None, Some(&text))
        .is_none());
    assert!(knowledge.adapter_descriptor(Some(&text)).is_some());
    assert!(knowledge.adapter_descriptor(None).is_none());
    assert!(SmartKnowledge::new(entities(), None, Some(&adapter))
        .adapter_descriptor(Some(&text))
        .is_none());
}

#[test]
fn unknown_or_unconfident_or_blank_or_pack_less_lookups_have_no_descriptor() {
    let k = knowledge();
    assert!(k.descriptor(Some("Nobody"), None, None).is_none());
    assert!(k.descriptor(Some("Gamma"), None, None).is_none());
    assert!(k.descriptor(None, None, None).is_none());
    assert!(k.descriptor(Some("  "), None, None).is_none());
    assert!(SmartKnowledge::new(entities(), None, None)
        .descriptor(Some("Beta"), None, None)
        .is_none());
}

#[test]
fn facts_follow_the_same_names_the_descriptor_does() {
    let k = knowledge();
    assert_eq!(
        k.facts(Some("Beta"), None),
        Some(ArtistFacts {
            language: Some("en"),
            decade: None
        })
    );
    assert_eq!(
        k.facts(Some("Alpha & Beta"), Some("Alpha")),
        Some(ArtistFacts {
            language: Some("ro"),
            decade: Some(1980)
        })
    );
    assert!(k.facts(Some("Gamma"), None).is_none());
    assert!(k.facts(Some("Nobody"), None).is_none());
    assert!(SmartKnowledge::new(entities(), None, None)
        .facts(Some("Beta"), None)
        .is_none());
}

// The SMART-side lookups.

#[test]
fn the_entity_is_the_one_the_descriptor_reads() {
    let k = knowledge();
    assert_eq!(k.entity(Some("Beta"), None), Some(1));
    assert_eq!(k.entity(Some("Alpha & Beta"), Some("Alpha")), Some(0));
    assert_eq!(k.entity(Some("Gamma"), None), None);
    assert_eq!(k.entity(Some(" "), Some("Beta")), Some(1));
    assert_eq!(
        SmartKnowledge::new(entities(), None, None).entity(Some("Beta"), None),
        None
    );
    assert_eq!(
        SmartKnowledge::new(None, Some(knowledge_pack_tiny(0)), None).entity(Some("Beta"), None),
        None
    );
}

#[test]
fn known_artists_key_an_exactly_named_confident_entity() {
    for pack in [knowledge_pack_tiny(0), knowledge_pack_tiny_compact(0)] {
        let k = SmartKnowledge::new(entities(), Some(pack), None);
        let known = k.known_artists();
        assert_eq!(known.canonical_of("Beta"), Some(ENTITY_KEY | 1));
        assert_eq!(known.canonical_of("BETA!"), Some(ENTITY_KEY | 1));
        assert_eq!(known.canonical_of("Gamma"), None, "unconfident");
        assert_eq!(known.canonical_of("Nobody"), None);
        assert_eq!(known.canonical(5), None);
        let set = artist_sets::parse_credit(Some("Alpha & Beta"), None, &known);
        assert_eq!(set.artists, vec![ENTITY_KEY, ENTITY_KEY | 1]);
        assert_eq!(
            k.entity_facts(ENTITY_KEY),
            Some(ArtistFacts {
                language: Some("ro"),
                decade: Some(1980)
            })
        );
        assert_eq!(
            k.entity_facts(ENTITY_KEY | 1),
            Some(ArtistFacts {
                language: Some("en"),
                decade: None
            })
        );
        assert_eq!(k.entity_facts(ENTITY_KEY | 2), None, "unconfident");
        assert_eq!(k.entity_facts(ENTITY_KEY | 7), None, "out of range");
        assert_eq!(k.entity_facts(1), None, "a name hash");
        assert_eq!(
            k.entity_facts(ENTITY_KEY | (1 << 31)),
            None,
            "not a 31-bit id"
        );
        assert_eq!(k.entity_facts(-1), None);
    }
    let none = SmartKnowledge::new(entities(), None, None);
    assert_eq!(none.known_artists().canonical_of("Beta"), None);
    assert_eq!(none.entity_facts(ENTITY_KEY | 1), None);
}

#[test]
fn a_named_entity_is_a_whole_name_match_never_a_member_or_a_word() {
    for pack in [knowledge_pack_tiny(3), knowledge_pack_tiny_compact(3)] {
        let records = PackRecords::parse(pack).expect("records");
        assert_eq!(records.named_entity(&[0, 1], "Beta"), Some(1));
        assert_eq!(records.named_entity(&[0, 1], "someone else"), None);
        assert_eq!(records.named_entity(&[2], "Gamma"), None);
        assert_eq!(records.named_entity(&[9, -1, 3], "Filler 1"), Some(3));
        assert_eq!(records.named_entity(&[], "Beta"), None);
        assert!(records.confident(0) && !records.confident(2) && records.confident(5));
        assert!(!records.confident(6) && !records.confident(-1));
    }
    assert!(PackRecords::parse(vec![1, 2, 3]).is_none());
}
