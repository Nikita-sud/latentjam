// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of EntityAliasesTest.kt (core/smart commonTest, `smart.text`).

use lj_smart::text::artist_sets::{self, KnownArtists, NoKnownArtists};
use lj_smart::text::EntityAliases;

/// The pack names "Кино" and "Kino" as one entity, and knows "Björk" only in that exact spelling.
struct Pack;

impl KnownArtists for Pack {
    fn canonical(&self, _match_key: i64) -> Option<i64> {
        None
    }

    fn canonical_of(&self, raw: &str) -> Option<i64> {
        match raw {
            "Кино" | "Kino" => Some(7),
            "Björk" => Some(9),
            _ => None,
        }
    }
}

fn keys(credit: &str, known: &dyn KnownArtists) -> Vec<i64> {
    artist_sets::parse_credit(Some(credit), None, known).artists
}

#[test]
fn two_names_of_one_entity_share_a_key() {
    let union = EntityAliases::new(Pack);
    assert_eq!(keys("Кино", &union), keys("Kino", &union));
}

#[test]
fn a_spelling_the_pack_does_not_know_meets_the_one_it_knows() {
    let union = EntityAliases::new(Pack);
    // "Bjork" normalises like "Björk" but only the exact spelling is a pack name: the entity key
    // alone kept them apart.
    assert_ne!(keys("Björk", &Pack), keys("Bjork", &Pack));
    assert_eq!(keys("Björk", &union), keys("Bjork", &union));
}

#[test]
fn unknown_names_keep_their_own_name_hash() {
    let union = EntityAliases::new(Pack);
    assert_eq!(union.canonical_of("Somebody"), None);
    assert_eq!(keys("Somebody", &NoKnownArtists), keys("Somebody", &union));
}
