// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `GenreBlendWorldsTest.kt` (`core/smart/src/commonTest/.../smart/cluster`).

use std::collections::{HashMap, HashSet};

use super::*;

fn world(genres: &[Option<&str>]) -> LibraryWorld {
    let tracks: Vec<TrackDescriptor> = genres
        .iter()
        .enumerate()
        .map(|(index, genre)| TrackDescriptor {
            title: Some(format!("Example {index}")),
            genre: genre.map(str::to_string),
            ..TrackDescriptor::new(format!("synthetic-{index}"))
        })
        .collect();
    let vectors: HashMap<String, Vec<f32>> = tracks
        .iter()
        .map(|t| (t.id.clone(), vec![1.0, 0.0, 0.0, 0.0]))
        .collect();
    let mut worlds = discover_vectors_k(&tracks, &vectors, 4, 1, 4, &HashMap::new());
    assert_eq!(1, worlds.len());
    worlds.remove(0)
}

fn genres(parts: &[(usize, Option<&'static str>)]) -> Vec<Option<&'static str>> {
    parts
        .iter()
        .flat_map(|&(n, g)| std::iter::repeat_n(g, n))
        .collect()
}

fn cover(id: &str, genre: Option<&str>) -> TrackDescriptor {
    TrackDescriptor {
        genre: genre.map(str::to_string),
        ..TrackDescriptor::new(id)
    }
}

fn families(world: &LibraryWorld) -> HashSet<&str> {
    world.blend_families.iter().map(String::as_str).collect()
}

#[test]
fn a_supported_blend_names_the_region_without_dropping_its_coherent_minority() {
    let world = world(&genres(&[
        (20, Some("Jazz")),
        (45, Some("Pop")),
        (30, Some("Rock")),
        (5, Some("Pop; Rock")),
    ]));
    assert_eq!("Pop / Rock", world.name);
    assert_eq!(LibraryWorldNameSource::GenreBlend, world.name_source);
    assert_eq!(HashSet::from(["pop", "rock"]), families(&world));
    assert_eq!(100, world.tracks.len());
    assert_eq!(
        100,
        world
            .tracks
            .iter()
            .map(|t| &t.id)
            .collect::<HashSet<_>>()
            .len()
    );
    assert_eq!(Some("Pop"), world.representative().genre.as_deref());
    assert!(world.supports_name(&cover("rock-cover", Some("Rock"))));
    assert!(!world.supports_name(&cover("jazz-cover", Some("Jazz"))));
}

#[test]
fn overlapping_genre_votes_do_not_count_the_same_tracks_twice() {
    let world = world(&genres(&[(15, Some("Pop; Rock")), (16, None)]));
    assert_eq!(LibraryWorldNameSource::Generic, world.name_source);
}

#[test]
fn the_two_genres_need_their_own_substantial_groups() {
    let world = world(&genres(&[
        (45, Some("Pop; Rock")),
        (9, Some("Pop")),
        (13, Some("Rock")),
        (33, None),
    ]));
    assert_eq!(LibraryWorldNameSource::LeadingStyle, world.name_source);
    assert_eq!("Rock \u{2022} Mix", world.name);
}

#[test]
fn two_styles_below_combined_coverage_cannot_hide_missing_evidence() {
    let world = world(&genres(&[
        (6, Some("Pop")),
        (6, Some("Rock")),
        (6, Some("Jazz")),
        (12, None),
    ]));
    assert_eq!(LibraryWorldNameSource::Generic, world.name_source);
}

#[test]
fn a_small_secondary_style_cannot_dress_up_a_weak_majority() {
    let world = world(&genres(&[(51, Some("Rap")), (2, Some("Folk")), (47, None)]));
    assert_eq!(LibraryWorldNameSource::LeadingStyle, world.name_source);
    assert_eq!("Rap \u{2022} Mix", world.name);
    assert_eq!(100, world.tracks.len());
}

#[test]
fn a_weak_pair_keeps_all_members_but_its_representative_and_cover_support_the_name() {
    let first = world(&genres(&[
        (20, Some("Jazz")),
        (30, Some("Pop")),
        (20, Some("Rock")),
        (30, None),
    ]));
    assert_eq!(LibraryWorldNameSource::MajorFamilies, first.name_source);
    assert_eq!("Pop + Jazz \u{2022} Mix", first.name);
    let unsupported_first = world(&genres(&[
        (19, Some("Jazz")),
        (30, Some("Pop")),
        (21, Some("Rock")),
        (30, None),
    ]));
    assert_eq!("Pop + Rock \u{2022} Mix", unsupported_first.name);
    assert_eq!(100, unsupported_first.tracks.len());
    assert_eq!(
        100,
        unsupported_first
            .tracks
            .iter()
            .map(|t| &t.id)
            .collect::<HashSet<_>>()
            .len()
    );
    assert_eq!(
        Some("Pop"),
        unsupported_first.representative().genre.as_deref()
    );
    assert_eq!(HashSet::from(["pop", "rock"]), families(&unsupported_first));
    assert!(unsupported_first.supports_name(&cover("pop-cover", Some("Pop"))));
    assert!(unsupported_first.supports_name(&cover("rock-cover", Some("Rock"))));
    assert!(!unsupported_first.supports_name(&cover("jazz-cover", Some("Jazz"))));
    assert!(!unsupported_first.supports_name(&cover("unknown-cover", None)));
    assert_eq!("synthetic-19", unsupported_first.representative().id);
    let rest: Vec<String> = (0..100)
        .filter(|&i| i != 19)
        .map(|i| format!("synthetic-{i}"))
        .collect();
    assert_eq!(
        rest,
        unsupported_first.tracks[1..]
            .iter()
            .map(|t| t.id.clone())
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_pure_genre_keeps_priority_over_a_blend() {
    let world = world(&genres(&[(6, Some("Pop")), (4, Some("Rock"))]));
    assert_eq!("Pop", world.name);
    assert_eq!(LibraryWorldNameSource::Genre, world.name_source);
}

#[test]
fn each_side_must_meet_the_minimum_support_count_even_in_a_small_library() {
    assert_eq!(
        LibraryWorldNameSource::Generic,
        world(&[Some("Pop"), Some("Pop"), Some("Rock"), Some("Rock")]).name_source
    );
    assert_eq!(
        LibraryWorldNameSource::GenreBlend,
        world(&genres(&[(4, Some("Pop")), (4, Some("Rock"))])).name_source
    );
}

#[test]
fn equal_coverage_prefers_stable_centrality_order() {
    let world = world(&genres(&[
        (8, Some("Pop")),
        (6, Some("Rock")),
        (6, Some("Jazz")),
    ]));
    assert_eq!("Pop / Rock", world.name);
}

#[test]
fn a_playlist_can_still_override_a_blend_and_clears_its_genre_claim() {
    let original = world(&genres(&[(4, Some("Pop")), (4, Some("Rock"))]));
    let ids: HashSet<String> = original.tracks.iter().map(|t| t.id.clone()).collect();
    let renamed = named_after_groups(
        vec![original],
        &[("Example playlist".into(), ids)],
        GROUP_NAME_CONTAINMENT,
        &[],
    );
    assert_eq!("Example playlist", renamed[0].name);
    assert_eq!(LibraryWorldNameSource::Playlist, renamed[0].name_source);
    assert!(renamed[0].blend_families.is_empty());
}

#[test]
fn an_explicit_meme_genre_routes_novelty_even_when_the_title_says_nothing() {
    let world = world(&genres(&[(4, Some("Internet meme"))]));
    assert_eq!(LibraryWorldContent::Novelty, world.content);
    assert_eq!(
        Some(LibraryWorldSemanticTitle::MemeViralAudio),
        world.semantic_title
    );
}

#[test]
fn an_explicit_sound_effects_genre_stays_out_of_ordinary_music_regions() {
    let world = world(&genres(&[(4, Some("Sound Effects"))]));
    assert_eq!(LibraryWorldContent::SoundEffects, world.content);
    assert_eq!(
        Some(LibraryWorldSemanticTitle::SoundEffects),
        world.semantic_title
    );
}
