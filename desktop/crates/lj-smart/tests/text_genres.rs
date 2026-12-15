// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Ports of GenresTest.kt (core/smart commonTest, `smart`) and GenreSetsTest.kt (`smart.chain`).

use lj_smart::text::genres;

fn set(values: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = values.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

fn families(genre: &str) -> Vec<String> {
    sorted(genres::families(Some(genre)))
}

fn normalize(genre: &str) -> Option<String> {
    genres::normalize(Some(genre))
}

// GenresTest

#[test]
fn aliases_match_tokens_instead_of_fragments_inside_unrelated_words() {
    assert_eq!(normalize("Chiptune").as_deref(), Some("chiptune"));
    assert_eq!(normalize("Trapeze").as_deref(), Some("trapeze"));
    assert_eq!(normalize("Popular").as_deref(), Some("popular"));
}

#[test]
fn punctuation_separated_aliases_still_resolve_and_alias_priority_is_stable() {
    assert_eq!(normalize("Hip-Hop").as_deref(), Some("rap"));
    assert_eq!(normalize("Brazilian Phonk").as_deref(), Some("rap"));
    assert_eq!(normalize("Pop / Rock").as_deref(), Some("rock"));
}

#[test]
fn compound_dance_and_pop_names_join_their_families_without_substring_matching() {
    for genre in ["Eurodance", "HI-NRG", "Hi NRG", "Hard Trance"] {
        assert_eq!(normalize(genre).as_deref(), Some("dance"), "{genre}");
    }
    assert_eq!(normalize("Europop").as_deref(), Some("pop"));
    assert_eq!(normalize("Eurodancer").as_deref(), Some("eurodancer"));
    assert_eq!(
        normalize("Transcendental").as_deref(),
        Some("transcendental")
    );
    assert_eq!(normalize("Eurodance Rock").as_deref(), Some("rock"));
}

#[test]
fn families_of_a_joined_tag_carry_every_value() {
    let tag = "Electronic; Rock; Trip Hop; Alternative Rock; Hip Hop";
    assert_eq!(families(tag), set(&["electronic", "rock", "hiphop"]));
    let named = genres::name_families(Some(tag));
    assert!(named.iter().any(|n| n == "dance"));
    assert!(named.iter().any(|n| n == "rock"));
    assert!(named.iter().any(|n| n == "rap"));
}

#[test]
fn families_of_a_single_tag_equals_its_normalization() {
    assert_eq!(
        genres::name_families(Some("Phonk")),
        vec![normalize("Phonk").expect("phonk")]
    );
    assert_eq!(families("Phonk"), set(&["hiphop"]));
    assert_eq!(families("Metalcore"), set(&["metal", "rock"]));
    assert!(genres::families(None).is_empty());
    assert!(families("<unknown>").is_empty());
    assert!(genres::name_families(Some("<unknown>")).is_empty());
}

#[test]
fn ost_and_video_game_tags_map_to_soundtrack_without_token_collisions() {
    assert_eq!(normalize("Anime OST").as_deref(), Some("soundtrack"));
    assert_eq!(normalize("Video Game Music").as_deref(), Some("soundtrack"));
    assert_eq!(normalize("Ghost").as_deref(), Some("ghost"));
    assert_eq!(normalize("Lost").as_deref(), Some("lost"));
}

// GenreSetsTest

#[test]
fn electronic_styles_named_with_rock_words_stay_electronic() {
    let de = set(&["dance", "electronic"]);
    assert_eq!(families("UK Garage"), de);
    assert_eq!(families("Happy Hardcore"), de);
    assert_eq!(families("Progressive House"), de);
    assert_eq!(families("Psytrance"), de);
    assert_eq!(families("Nightcore"), de);
    assert_eq!(families("Hardcore Hip-Hop"), set(&["hiphop"]));
    assert_eq!(families("Emo Rap"), set(&["hiphop"]));
    assert_eq!(families("Horrorcore"), set(&["hiphop"]));
    assert_eq!(families("Symphonic Metal"), set(&["metal", "rock"]));
    assert_eq!(families("Dub Techno"), de);
    assert!(!families("New Romantic").iter().any(|f| f == "classical"));
    assert_eq!(
        genres::overlap(&families("Progressive House"), &families("Rock")),
        0f32
    );
}

#[test]
fn the_rock_words_still_mean_rock_on_their_own() {
    assert_eq!(families("Garage Rock"), set(&["rock"]));
    assert_eq!(families("Progressive Rock"), set(&["rock"]));
    assert_eq!(families("Hardcore Punk"), set(&["punk", "rock"]));
}

#[test]
fn sub_genres_carry_their_parent_and_unknown_values_keep_themselves() {
    assert_eq!(families("Metalcore"), set(&["metal", "rock"]));
    assert_eq!(families("Vaporsomething"), set(&["vaporsomething"]));
    assert_eq!(
        genres::overlap(&set(&["rock"]), &set(&["metal", "rock"])),
        1f32
    );
}
