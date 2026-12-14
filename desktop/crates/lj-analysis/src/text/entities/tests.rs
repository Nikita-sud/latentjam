// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Ports of MusicEntityIndexTest.kt and MusicEntityIndexAssetTest.kt, with the fixture writer of
// EntityIndexBytes.kt.

use super::*;

/// The 48-bit key hash of an already-normalized name.
pub(crate) fn hash(key: &str) -> u64 {
    fnv1a64(key.as_bytes()) & HASH_MASK
}

pub(crate) fn write_int(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

pub(crate) fn write_u24(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 3].copy_from_slice(&value.to_le_bytes()[..3]);
}

/// Normalized names mapped to entity ids (LJENT2), entity count 100.
pub(crate) fn of(mappings: &[(&str, &[i32])]) -> Vec<u8> {
    hashed(
        &mappings
            .iter()
            .map(|(k, ids)| (hash(k), ids.to_vec()))
            .collect::<Vec<_>>(),
        100,
        true,
    )
}

pub(crate) fn hashed(keys: &[(u64, Vec<i32>)], entity_count: u32, sort: bool) -> Vec<u8> {
    let mut ordered = keys.to_vec();
    if sort {
        ordered.sort_by_key(|k| k.0);
    }
    let value_count: usize = ordered.iter().map(|k| k.1.len()).sum();
    let mut bytes = vec![0u8; KEYS_OFFSET + ordered.len() * KEY_SIZE + value_count * 3];
    bytes[..8].copy_from_slice(MAGIC);
    write_int(&mut bytes, 8, ordered.len() as u32);
    write_int(&mut bytes, 12, value_count as u32);
    write_int(&mut bytes, 16, entity_count);
    let mut per_bucket = vec![0u32; BUCKETS + 1];
    for (h, _) in &ordered {
        per_bucket[(h >> 32) as usize + 1] += 1;
    }
    for b in 0..BUCKETS {
        per_bucket[b + 1] += per_bucket[b];
    }
    for (b, &start) in per_bucket.iter().enumerate() {
        write_int(&mut bytes, HEADER_SIZE + b * 4, start);
    }
    let mut value_offset = 0;
    let values_start = KEYS_OFFSET + ordered.len() * KEY_SIZE;
    for (index, (h, ids)) in ordered.iter().enumerate() {
        let key = KEYS_OFFSET + index * KEY_SIZE;
        write_int(&mut bytes, key, (h & 0xffff_ffff) as u32);
        write_u24(&mut bytes, key + 4, value_offset as u32);
        for (o, &id) in ids.iter().enumerate() {
            write_u24(&mut bytes, values_start + (value_offset + o) * 3, id as u32);
        }
        value_offset += ids.len();
    }
    bytes
}

/// The same keys in the LJENT3 layout.
pub(crate) fn compact(mappings: &[(&str, &[i32])], entity_count: u32) -> Vec<u8> {
    let mut ordered: Vec<(u64, Vec<i32>)> = mappings
        .iter()
        .map(|(k, ids)| (hash(k), ids.to_vec()))
        .collect();
    ordered.sort_by_key(|k| k.0);
    let mut stream: Vec<u8> = Vec::new();
    fn varint(stream: &mut Vec<u8>, value: u32) {
        let mut rest = value;
        loop {
            let byte = (rest & 0x7f) as u8;
            rest >>= 7;
            if rest == 0 {
                stream.push(byte);
                return;
            }
            stream.push(byte | 0x80);
        }
    }
    let mut starts = vec![0u32; BUCKETS + 1];
    let mut bucket = 0usize;
    for (h, ids) in &ordered {
        let target = (h >> 32) as usize;
        while bucket <= target {
            starts[bucket] = stream.len() as u32;
            bucket += 1;
        }
        let stored = ((h >> 8) & 0xff_ffff) as u32;
        stream.extend_from_slice(&stored.to_le_bytes()[..3]);
        varint(&mut stream, ids.len() as u32);
        for (i, &id) in ids.iter().enumerate() {
            varint(
                &mut stream,
                if i == 0 { id } else { id - ids[i - 1] } as u32,
            );
        }
    }
    while bucket <= BUCKETS {
        starts[bucket] = stream.len() as u32;
        bucket += 1;
    }
    let mut bytes = vec![0u8; KEYS_OFFSET + stream.len()];
    bytes[..8].copy_from_slice(MAGIC_COMPACT);
    write_int(&mut bytes, 8, ordered.len() as u32);
    write_int(
        &mut bytes,
        12,
        ordered.iter().map(|k| k.1.len() as u32).sum(),
    );
    write_int(&mut bytes, 16, entity_count);
    for (i, &s) in starts.iter().enumerate() {
        write_int(&mut bytes, HEADER_SIZE + i * 4, s);
    }
    bytes[KEYS_OFFSET..].copy_from_slice(&stream);
    bytes
}

#[test]
fn aliases_and_membership_use_data_ids_rather_than_artist_rules() {
    let index = EntityIndex::parse(of(&[
        ("viktor tsoi", &[17, 42]),
        ("виктор", &[17, 42]),
        ("кино", &[42]),
        ("kino", &[42]),
    ]))
    .unwrap();
    assert_eq!(index.resolve("Viktor Tsoi"), [17, 42]);
    assert_eq!(index.resolve("KINO"), [42]);
    assert!(index.matches("Виктор", Some("КИНО")));
    assert!(index.matches("Viktor Tsoi", Some("Kino")));
    assert!(!index.matches("Виктор", Some("Unrelated artist")));
    assert!(index.resolve("unrelated").is_empty());
}

#[test]
fn a_key_reads_its_values_up_to_the_next_key_and_the_last_key_up_to_the_end() {
    let index = EntityIndex::parse(of(&[("alpha", &[1]), ("beta", &[2, 3, 4])])).unwrap();
    assert_eq!(index.resolve("beta"), [2, 3, 4]);
    assert_eq!(index.resolve("alpha"), [1]);
}

#[test]
fn normalization_is_script_preserving_and_does_not_call_every_cyrillic_name_russian() {
    assert_eq!(normalize("  ПЁТР—Ильич "), "петр ильич");
    assert_eq!(normalize("Кіно"), "кіно");
    assert_ne!(normalize("Кіно"), normalize("Кино"));
}

#[test]
fn normalization_keeps_the_superscripts_and_the_supplementary_letters_the_pack_builder_keeps() {
    assert_eq!("girls²", normalize("Girls²"));
    assert_eq!("h₂o", normalize("H₂O"));
    assert_eq!("8½ souvenirs", normalize("8½ Souvenirs"));
    assert_eq!("聖飢魔ⅱ", normalize("聖飢魔Ⅱ"));
    assert_eq!("𠮷野家", normalize("𠮷野家"));
    assert_eq!("a𝐛c", normalize("A𝐛C"));
    // The Kotlin also checks a lone surrogate ("a\uD800b" -> "a b"); a Rust string cannot hold
    // one, and the desktop's tags reach it as valid UTF-8, so that case does not arise here.
    assert_eq!("a b", normalize("a💧b"));
}

#[test]
fn the_supplementary_planes_follow_the_pack_builders_categories_exactly() {
    assert_eq!("a\u{10000}b", normalize("A\u{10000}B"));
    let math = normalize("x\u{1D400}y");
    let units: Vec<u16> = math.encode_utf16().collect();
    assert_eq!(units.len(), 4);
    assert_eq!(units[0], u16::from(b'x'));
    assert_eq!(units[3], u16::from(b'y'));
    assert_eq!("a b", normalize("a\u{1D800}b"));
    assert_eq!("a b", normalize("a\u{1FB00}b"));
    assert_eq!("a b", normalize("a\u{10D24}b"));
    assert_eq!("a b", normalize("a\u{1D455}b"));
    assert_eq!("a b", normalize("a\u{10FFFF}b"));
}

#[test]
fn a_name_with_a_superscript_resolves_to_the_key_built_from_that_name() {
    let index = EntityIndex::parse(of(&[("girls²", &[7])])).unwrap();
    assert_eq!(index.resolve("Girls²"), [7]);
    assert!(index.resolve("Girls").is_empty());
}

#[test]
fn corrupt_packs_fail_closed() {
    let good = of(&[("name", &[1])]);
    assert!(EntityIndex::parse(good.clone()).is_some());
    assert!(EntityIndex::parse(vec![1, 2, 3]).is_none());
    assert!(EntityIndex::parse(good[..24].to_vec()).is_none());
    assert!(EntityIndex::parse(good[..good.len() - 1].to_vec()).is_none());
    let mut bad = good.clone();
    bad[5] = b'1';
    assert!(EntityIndex::parse(bad).is_none());
}

#[test]
fn hashes_must_be_strictly_sorted_within_a_bucket_for_binary_search() {
    let bucket = 0x1234u64 << 32;
    let sorted = vec![(bucket | 5, vec![1]), (bucket | 9, vec![2])];
    assert!(EntityIndex::parse(hashed(&sorted, 100, true)).is_some());
    let reversed: Vec<_> = sorted.iter().rev().cloned().collect();
    assert!(EntityIndex::parse(hashed(&reversed, 100, false)).is_none());
    let twice = vec![sorted[0].clone(), sorted[0].clone()];
    assert!(EntityIndex::parse(hashed(&twice, 100, true)).is_none());
}

#[test]
fn the_bucket_directory_must_cover_every_key_in_order() {
    let bytes = of(&[("alpha", &[1]), ("beta", &[2])]);
    let mut a = bytes.clone();
    write_int(&mut a, KEYS_OFFSET - 4, 1);
    assert!(EntityIndex::parse(a).is_none());
    let mut b = bytes.clone();
    write_int(&mut b, 24 + 4, 3);
    assert!(EntityIndex::parse(b).is_none());
}

#[test]
fn every_entity_value_slice_must_be_bounded_sorted_and_refer_to_a_known_entity() {
    let two = of(&[("alpha", &[1]), ("beta", &[2])]);
    let mut a = two.clone();
    write_u24(&mut a, KEYS_OFFSET + 4, 1);
    assert!(EntityIndex::parse(a).is_none());
    let mut b = two.clone();
    write_u24(&mut b, KEYS_OFFSET + KEY_SIZE + 4, 0);
    assert!(EntityIndex::parse(b).is_none());
    let mut c = two.clone();
    write_u24(&mut c, KEYS_OFFSET + KEY_SIZE + 4, 5);
    assert!(EntityIndex::parse(c).is_none());
    assert!(EntityIndex::parse(of(&[("name", &[2, 1])])).is_none());
    assert!(EntityIndex::parse(of(&[("name", &[1, 1])])).is_none());
    assert!(EntityIndex::parse(of(&[("name", &[100])])).is_none());
}

// `a resolver says whether it has an index to answer from`: the desktop has no lazy resolver
// wrapper; `EntityIndex::parse` returning `None` is that answer, tested above.

#[test]
fn the_compact_layout_resolves_exactly_alike() {
    let mappings: &[(&str, &[i32])] = &[
        ("viktor tsoi", &[17, 42]),
        ("кино", &[42]),
        ("beta", &[2, 3, 40]),
    ];
    let full = EntityIndex::parse(of(mappings)).unwrap();
    let small = EntityIndex::parse(compact(mappings, 1000)).unwrap();
    for name in ["Viktor Tsoi", "КИНО", "beta", "unknown"] {
        assert_eq!(small.resolve(name), full.resolve(name), "{name}");
    }
    let wide: &[(&str, &[i32])] = &[("kino", &[42]), ("beta", &[2, 3, 400])];
    let small = EntityIndex::parse(compact(wide, 1000)).unwrap();
    assert_eq!(small.resolve("beta"), [2, 3, 400]);
    // An id at or past the entity count fails closed one lookup at a time.
    let tight = EntityIndex::parse(compact(wide, 100)).unwrap();
    assert!(tight.resolve("beta").is_empty());
    assert_eq!(tight.resolve("kino"), [42]);
}

fn asset(name: &str) -> Option<Vec<u8>> {
    let path = crate::assets::models_dir().join(name);
    match std::fs::read(&path) {
        Ok(b) => Some(b),
        Err(_) => {
            eprintln!("note: {} not found; skipped", path.display());
            None
        }
    }
}

// MusicEntityIndexAssetTest
#[test]
fn a_member_name_finds_their_group_in_either_script() {
    let Some(bytes) = asset("music_entities_250k.bin") else {
        return;
    };
    let index = EntityIndex::parse(bytes).expect("the shipped index must parse");
    assert!(index.matches("Виктор Цой", Some("Кино")));
    assert!(index.matches("Viktor Tsoi", Some("КИНО")));
    assert!(!index.matches("Виктор Цой", Some("Сплин")));
}

#[test]
fn artists_below_the_musicbrainz_cut_come_from_the_wikidata_tail() {
    let Some(bytes) = asset("music_entities_250k.bin") else {
        return;
    };
    let index = EntityIndex::parse(bytes).unwrap();
    let ids = index.resolve("Ion Suruceanu");
    assert!(
        !ids.is_empty() && ids.iter().all(|&i| i >= 250_000),
        "{ids:?}"
    );
}
