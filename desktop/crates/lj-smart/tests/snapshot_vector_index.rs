// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The storage half of InMemoryVectorIndexTest.kt and OrderedIdMapTest.kt, against the table the
//! snapshot reads (`lj_analysis::index::VectorTable`, the desktop's `InMemoryVectorIndex`). The
//! nearest-neighbour tests are not here: the snapshot never asks for neighbours.

#![allow(clippy::needless_range_loop)]

use std::collections::HashMap;

use lj_analysis::half;
use lj_analysis::index::VectorTable;
use lj_playback::random::KotlinRandom;

#[test]
fn upsert_replaces_existing_vector() {
    let mut index = VectorTable::new(3, false);
    index.upsert("a", &[1.0, 0.0, 0.0]).unwrap();
    index.upsert("a", &[0.0, 1.0, 0.0]).unwrap();
    assert_eq!(1, index.len());
    assert_eq!(index.vector("a").unwrap(), [0.0, 1.0, 0.0]);
}

#[test]
fn rejects_wrong_dimensions_and_non_finite_vectors() {
    let mut index = VectorTable::new(3, false);
    assert!(index.upsert("a", &[1.0, 0.0]).is_err());
    assert!(index.upsert("a", &[1.0, f32::NAN, 0.0]).is_err());
    assert!(index.upsert("a", &[f32::INFINITY, 0.0, 0.0]).is_err());
    assert_eq!(0, index.len());
}

#[test]
fn vector_returns_a_normalized_copy() {
    let mut index = VectorTable::new(3, false);
    index.upsert("a", &[2.0, 0.0, 0.0]).unwrap();
    let mut stored = index.vector("a").unwrap();
    assert_eq!(stored, [1.0, 0.0, 0.0]);
    stored.fill(0.0);
    assert_eq!(index.vector("a").unwrap(), [1.0, 0.0, 0.0]);
    assert!(index.vector("b").is_none());
}

#[test]
fn zero_vectors_are_stored_as_they_are() {
    let mut index = VectorTable::new(3, false);
    index.upsert("a", &[0.0, 0.0, 0.0]).unwrap();
    assert_eq!(index.vector("a").unwrap(), [0.0, 0.0, 0.0]);
}

#[test]
fn clear_empties_the_index_and_ids_keep_insertion_order() {
    let mut index = VectorTable::new(3, false);
    for id in ["a", "b", "c"] {
        index.upsert(id, &[1.0, 0.0, 0.0]).unwrap();
    }
    let ids = index.ids();
    assert_eq!(ids, ["a", "b", "c"]);
    assert!(index.remove("b"));
    assert_eq!(ids, ["a", "b", "c"], "a copy outlives later removals");
    assert_eq!(index.ids(), ["a", "c"]);
    index.clear();
    assert_eq!(0, index.len());
}

/// `adopt` (a restored row normalised in place) stores exactly what `upsert` stores: the table has
/// one entry point for both. A restored row is normalised once more, which can move it by an ulp.
#[test]
fn adopt_stores_exactly_what_upsert_stores() {
    let rows: [[f32; 3]; 4] = [
        [0.9, 0.1, 0.0],
        [0.3, -0.7, 0.2],
        [0.577_350_26, 0.577_350_26, 0.577_350_26],
        [0.0, 0.0, 0.0],
    ];
    for row in rows {
        let mut a = VectorTable::new(3, false);
        a.upsert("a", &row).unwrap();
        // `normalizeInPlace`: a float sum of squares, a float square root, a division per component.
        let mut sum = 0f32;
        for c in row {
            sum += c * c;
        }
        let norm = sum.sqrt();
        let expected: Vec<f32> = if norm == 0.0 {
            row.to_vec()
        } else {
            row.iter().map(|c| c / norm).collect()
        };
        assert_eq!(
            a.vector("a")
                .unwrap()
                .iter()
                .map(|v| v.to_bits())
                .collect::<Vec<_>>(),
            expected.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );
    }
}

/// HalfFloatTest.aHalfStoreReadsBackTheRoundedFloats, through a half table (rows normalised first).
#[test]
fn a_half_table_reads_back_the_rounded_floats() {
    let mut index = VectorTable::new(4, true);
    let row = [0.1f32, -0.25, 1.0 / 3.0, 0.0];
    index.upsert("a", &row).unwrap();
    let mut sum = 0f32;
    for c in row {
        sum += c * c;
    }
    let norm = sum.sqrt();
    let expected: Vec<f32> = row.iter().map(|c| half::round(c / norm)).collect();
    assert_eq!(index.vector("a").unwrap(), expected);
}

/// OrderedIdMapTest.matchesALinkedHashMapThroughPutsReplacementsAndRemovals: the table's ids keep a
/// `LinkedHashMap`'s order through puts, replacements (which keep their place) and removals.
#[test]
fn ids_keep_a_linked_hash_maps_order_through_puts_replacements_and_removals() {
    let mut random = KotlinRandom::new(20261020);
    let mut table = VectorTable::new(1, false);
    // A LinkedHashMap<TrackId, Int>: insertion order, a replaced key keeps its place.
    let mut order: Vec<String> = Vec::new();
    let mut values: HashMap<String, i32> = HashMap::new();
    for step in 0..60_000 {
        let id = format!("t{}", random.next_int_until(4_000));
        match random.next_int_until(10) {
            0..=5 => {
                if values.insert(id.clone(), step).is_none() {
                    order.push(id.clone());
                }
                table.upsert(&id, &[1.0]).unwrap();
            }
            6..=8 => {
                let had = values.remove(&id).is_some();
                if had {
                    order.retain(|k| k != &id);
                }
                assert_eq!(had, table.remove(&id));
            }
            _ => assert_eq!(values.contains_key(&id), table.contains(&id)),
        }
        if step % 5_000 == 0 {
            let keys = order.clone();
            for key in keys {
                if random.next_int_until(4) != 0 {
                    values.remove(&key);
                    order.retain(|k| k != &key);
                    assert!(table.remove(&key));
                }
            }
        }
        assert_eq!(values.len(), table.len());
    }
    assert_eq!(order, table.ids());
    table.clear();
    assert_eq!(0, table.len());
    assert!(!table.contains("t1"));
}
