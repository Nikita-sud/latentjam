// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Ports of ArtistKnowledgePackTest.kt, ArtistKnowledgeTest.kt (the parts without the adapter) and
// ArtistKnowledgeAssetTest.kt, with the fixture writer of KnowledgePackBytes.kt.

use super::*;
use crate::text::entities;

fn lang_byte(language: Option<&str>) -> u8 {
    language.map_or(0, |l| {
        (LANGUAGES.iter().position(|c| *c == l).unwrap() + 1) as u8
    })
}

fn decade_byte(decade: Option<i32>) -> u8 {
    decade.map_or(0, |d| ((d - 1000) / 10 + 1) as u8)
}

fn header(out: &mut Vec<u8>, version: u32, entities: u32) {
    out.extend_from_slice(b"LJKNOW1\0");
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.push(2);
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&entities.to_le_bytes());
    for _ in 0..2 {
        for v in [0x3C00u16, 0, 0, 0x3C00] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// Dimension 4, two sub-spaces of two, two centroids each ([1, 0] and [0, 1]): entity 0 "Alpha"
/// (codes 0, 1; Romanian; 1980s), 1 "Beta" (1, 0; English; no decade), 2 "Gamma" (confidence 0),
/// then `fillers` confident "Filler n".
pub(crate) fn tiny(fillers: u32) -> Vec<u8> {
    let mut out = Vec::new();
    header(&mut out, 2, 3 + fillers);
    let mut record = |a: u8, b: u8, name: &str, lang: Option<&str>, dec: Option<i32>, conf: u8| {
        out.push(a);
        out.push(b);
        out.extend_from_slice(&(fingerprint(name) as u16).to_le_bytes());
        out.push(lang_byte(lang));
        out.push(0);
        out.push(decade_byte(dec));
        out.push(conf);
    };
    record(0, 1, "Alpha", Some("ro"), Some(1980), 200);
    record(1, 0, "Beta", Some("en"), None, 200);
    record(0, 0, "Gamma", Some("ru"), Some(1990), 0);
    for f in 1..=fillers {
        record(1, 1, &format!("Filler {f}"), None, None, 200);
    }
    out
}

/// [`tiny`] in the version-3 layout.
pub(crate) fn tiny_compact(fillers: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let entities = 3 + fillers as usize;
    header(&mut out, 3, entities as u32);
    let present: Vec<bool> = (0..entities).map(|i| i != 2).collect();
    let words = entities.div_ceil(64);
    for word in 0..words {
        for byte in 0..8 {
            let mut bits = 0u8;
            for bit in 0..8 {
                let id = word * 64 + byte * 8 + bit;
                if id < entities && present[id] {
                    bits |= 1 << bit;
                }
            }
            out.push(bits);
        }
    }
    let blocks = entities.div_ceil(512) + 1;
    for block in 0..blocks {
        let n = (0..(block * 512).min(entities))
            .filter(|&i| present[i])
            .count() as u32;
        out.extend_from_slice(&n.to_le_bytes());
    }
    let mut record = |a: u8, b: u8, name: &str, lang: Option<&str>, dec: Option<i32>| {
        out.push(a);
        out.push(b);
        out.extend_from_slice(&(fingerprint(name) as u16).to_le_bytes());
        out.push(lang_byte(lang));
        out.push(decade_byte(dec));
    };
    record(0, 1, "Alpha", Some("ro"), Some(1980));
    record(1, 0, "Beta", Some("en"), None);
    for f in 1..=fillers {
        record(1, 1, &format!("Filler {f}"), None, None);
    }
    out
}

fn half() -> f32 {
    1f32 / 2f32.sqrt()
}

fn assert_vector(expected: [f32; 4], actual: Option<Vec<f32>>) {
    let values = actual.expect("a descriptor");
    assert_eq!(values.len(), 4);
    for i in 0..4 {
        assert!(
            (expected[i] - values[i]).abs() <= 1e-6,
            "{expected:?} vs {values:?}"
        );
    }
}

/// Both layouts must answer every test alike.
fn both(fillers: u32) -> [KnowledgePack; 2] {
    [
        KnowledgePack::parse(tiny(fillers)).unwrap(),
        KnowledgePack::parse(tiny_compact(fillers)).unwrap(),
    ]
}

#[test]
fn the_entity_whose_own_name_matches_wins_and_otherwise_the_most_popular_confident_one_does() {
    let h = half();
    for pack in both(0) {
        assert_vector([0.0, h, h, 0.0], pack.descriptor(&[0, 1], "Beta"));
        assert_vector([h, 0.0, 0.0, h], pack.descriptor(&[0, 1], "someone else"));
        assert_vector([0.0, h, h, 0.0], pack.descriptor(&[0, 1], "BETA!"));
    }
}

#[test]
fn a_single_word_shared_by_many_names_borrows_nothing() {
    for pack in both(3) {
        assert!(pack.descriptor(&[0, 3, 4, 5], "Silver").is_none());
        assert!(pack.facts(&[0, 3, 4, 5], "Silver").is_none());
        assert!(pack.descriptor(&[0, 2, 3, 4], "Gamma").is_none());
    }
}

#[test]
fn a_single_word_that_names_few_entities_keeps_the_one_it_names() {
    let h = half();
    for pack in both(3) {
        assert_vector([h, 0.0, 0.0, h], pack.descriptor(&[0, 2], "Gamma"));
        assert_vector([0.0, h, h, 0.0], pack.descriptor(&[1], "Ikimonogakari"));
    }
}

#[test]
fn a_name_of_several_words_still_finds_its_band_through_an_alias() {
    let h = half();
    for pack in both(3) {
        assert_vector(
            [h, 0.0, 0.0, h],
            pack.descriptor(&[0, 3, 4, 5], "Connect R"),
        );
    }
}

#[test]
fn an_unconfident_or_unknown_entity_has_no_descriptor() {
    for pack in both(0) {
        assert!(pack.descriptor(&[2], "Gamma").is_none());
        assert!(pack.descriptor(&[7], "Nobody").is_none());
        assert!(pack.descriptor(&[], "Nobody").is_none());
    }
}

#[test]
fn corrupt_or_truncated_or_other_version_assets_are_rejected() {
    let good = tiny(0);
    assert!(KnowledgePack::parse(good[..good.len() - 1].to_vec()).is_none());
    let with = |i: usize, v: u8| {
        let mut b = good.clone();
        b[i] = v;
        KnowledgePack::parse(b)
    };
    assert!(with(0, b'X').is_none());
    assert!(with(8, 1).is_none());
    assert!(with(8, 3).is_none());
    assert!(KnowledgePack::parse(Vec::new()).is_none());
    let compact = tiny_compact(0);
    assert!(KnowledgePack::parse(compact[..compact.len() - 1].to_vec()).is_none());
}

#[test]
fn a_record_cannot_reference_a_centroid_outside_its_codebook() {
    let mut corrupt = tiny(0);
    corrupt[37] = 2;
    assert!(KnowledgePack::parse(corrupt).is_none());
}

#[test]
fn nonfinite_codebook_values_are_rejected_before_reaching_recommendations() {
    let mut corrupt = tiny(0);
    corrupt[21] = 0;
    corrupt[22] = 0x7c;
    assert!(KnowledgePack::parse(corrupt).is_none());
}

#[test]
fn facts_come_from_the_entity_the_descriptor_reads() {
    for pack in both(0) {
        assert_eq!(
            Some(ArtistFacts {
                language: Some("en"),
                decade: None
            }),
            pack.facts(&[0, 1], "Beta")
        );
        assert_eq!(
            Some(ArtistFacts {
                language: Some("ro"),
                decade: Some(1980)
            }),
            pack.facts(&[0, 1], "someone else")
        );
        assert!(pack.facts(&[2], "Gamma").is_none());
        assert!(pack.facts(&[], "Nobody").is_none());
    }
}

#[test]
fn half_floats_decode_exactly() {
    assert_eq!(1f32, half_to_float(0x3C00));
    assert_eq!(-2f32, half_to_float(0xC000));
    assert_eq!(0.5f32, half_to_float(0x3800));
    assert_eq!(5.960_464_5e-8_f32, half_to_float(0x0001));
    assert_eq!(0f32, half_to_float(0x0000));
}

// ArtistKnowledgeTest

fn knowledge(pack: Option<Vec<u8>>) -> ArtistKnowledge {
    let index = entities::tests::hashed(
        &[("alpha", 0), ("beta", 1), ("gamma", 2)]
            .iter()
            .map(|(k, id)| (entities::tests::hash(k), vec![*id]))
            .collect::<Vec<_>>(),
        3,
        true,
    );
    ArtistKnowledge::new(
        EntityIndex::parse(index),
        pack.and_then(KnowledgePack::parse),
    )
}

#[test]
fn a_known_artist_gets_its_entitys_descriptor() {
    let h = half();
    assert_vector(
        [0.0, h, h, 0.0],
        knowledge(Some(tiny(0))).descriptor(Some("Beta"), None),
    );
}

#[test]
fn a_collaboration_tag_falls_back_to_its_first_credited_artist() {
    let h = half();
    assert_vector(
        [h, 0.0, 0.0, h],
        knowledge(Some(tiny(0))).descriptor(Some("Alpha & Beta"), Some("Alpha")),
    );
}

// `an artist the pack misses gets the adapter's guess`: the adapter is not part of the analysis
// pass and is not ported.

#[test]
fn unknown_or_unconfident_or_blank_or_pack_less_lookups_have_no_descriptor() {
    let k = knowledge(Some(tiny(0)));
    assert!(k.descriptor(Some("Nobody"), None).is_none());
    assert!(k.descriptor(Some("Gamma"), None).is_none());
    assert!(k.descriptor(None, None).is_none());
    assert!(k.descriptor(Some("  "), None).is_none());
    assert!(knowledge(None).descriptor(Some("Beta"), None).is_none());
}

#[test]
fn facts_follow_the_same_names_the_descriptor_does() {
    let k = knowledge(Some(tiny(0)));
    assert_eq!(
        Some(ArtistFacts {
            language: Some("en"),
            decade: None
        }),
        k.facts(Some("Beta"), None)
    );
    assert_eq!(
        Some(ArtistFacts {
            language: Some("ro"),
            decade: Some(1980)
        }),
        k.facts(Some("Alpha & Beta"), Some("Alpha"))
    );
    assert!(k.facts(Some("Gamma"), None).is_none());
    assert!(k.facts(Some("Nobody"), None).is_none());
    assert!(knowledge(None).facts(Some("Beta"), None).is_none());
}

// ArtistKnowledgeAssetTest

#[test]
fn the_shipped_pack_knows_where_and_when_well_known_artists_sang() {
    let dir = crate::assets::models_dir();
    let (Ok(index), Ok(pack)) = (
        std::fs::read(dir.join("music_entities_250k.bin")),
        std::fs::read(dir.join("artist_knowledge.bin")),
    ) else {
        eprintln!(
            "note: shipped assets not found in {}; skipped",
            dir.display()
        );
        return;
    };
    let pack = KnowledgePack::parse(pack).expect("the shipped pack must parse");
    let k = ArtistKnowledge::new(EntityIndex::parse(index), Some(pack));
    let f = |l: &'static str, d: i32| {
        Some(ArtistFacts {
            language: Some(l),
            decade: Some(d),
        })
    };
    assert_eq!(f("en", 1980), k.facts(Some("ABBA"), None));
    assert_eq!(f("ru", 1980), k.facts(Some("Кино"), None));
    assert_eq!(f("ro", 1990), k.facts(Some("Ion Suruceanu"), None));
    assert_eq!(
        f("instrumental", 2010),
        k.facts(Some("Ramin Djawadi"), None)
    );
}

#[test]
fn the_language_table_matches_the_builders() {
    let path = crate::testutil::repo_root().join("tools/research/build_artist_knowledge.py");
    let Ok(builder) = std::fs::read_to_string(&path) else {
        eprintln!("note: {} not found; skipped", path.display());
        return;
    };
    let start = builder.find("LANGUAGES = [").expect("list") + "LANGUAGES = [".len();
    let end = start + builder[start..].find(']').unwrap();
    let codes: Vec<&str> = builder[start..end].split('"').skip(1).step_by(2).collect();
    assert_eq!(codes, LANGUAGES);
}
