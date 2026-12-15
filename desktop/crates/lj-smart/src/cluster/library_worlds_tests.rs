// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The Kotlin test's spread values, kept as written (3.14 is a distance, not pi).
#![allow(clippy::approx_constant)]

//! Port of `LibraryWorldsTest.kt` (`core/smart/src/commonTest/.../smart/cluster`). Each Kotlin
//! test runs on a fresh class instance, so each test here starts its own `Random(19)`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::panic::catch_unwind;

use lj_map::kt::library_vector_fusion::{self, LibraryVectorSource, LibraryVectorSpace};
use lj_playback::random::KotlinRandom;

use super::*;
use crate::cluster::track_clustering::{self, cluster as cluster_vectors};

const DIM: usize = 8;

fn next_double_in(random: &mut KotlinRandom, from: f64, until: f64) -> f64 {
    let r = from + random.next_double() * (until - from);
    if r >= until {
        f64::from_bits(until.to_bits() - 1)
    } else {
        r
    }
}

pub(crate) struct Corpus {
    random: KotlinRandom,
    pub(crate) tracks: Vec<TrackDescriptor>,
    pub(crate) vectors: HashMap<String, Vec<f32>>,
}

pub(crate) fn corpus() -> Corpus {
    Corpus {
        random: KotlinRandom::new(19),
        tracks: Vec::new(),
        vectors: HashMap::new(),
    }
}

/// The Kotlin `add(id, angle, title = "T$id", artist, genre, spread = 0.04)`.
pub(crate) struct Add<'a> {
    pub(crate) title: Option<&'a str>,
    pub(crate) artist: Option<&'a str>,
    pub(crate) genre: Option<&'a str>,
    pub(crate) spread: f64,
}

impl Corpus {
    pub(crate) fn vector(&mut self, angle: f64, spread: f64) -> Vec<f32> {
        (0..DIM)
            .map(|d| {
                let base = match d {
                    0 => angle.cos(),
                    1 => angle.sin(),
                    _ => 0.0,
                };
                let jitter = if spread > 0.0 {
                    next_double_in(&mut self.random, -spread, spread)
                } else {
                    0.0
                };
                (base + jitter) as f32
            })
            .collect()
    }

    pub(crate) fn add(&mut self, id: &str, angle: f64, args: Add<'_>) {
        // `title = "T$id"` by default; `Some("")` here stands for that default.
        let title = match args.title {
            Some("") => Some(format!("T{id}")),
            other => other.map(str::to_string),
        };
        self.tracks.push(TrackDescriptor {
            title,
            artist: args.artist.map(str::to_string),
            genre: args.genre.map(str::to_string),
            ..TrackDescriptor::new(id)
        });
        let v = self.vector(angle, args.spread);
        self.vectors.insert(id.to_string(), v);
    }

    pub(crate) fn discover(
        &self,
        k: usize,
        min_size: usize,
        semantics: &SemanticsById,
    ) -> Vec<LibraryWorld> {
        discover_vectors_k(&self.tracks, &self.vectors, DIM, k, min_size, semantics)
    }

    fn plain(&self, k: usize) -> Vec<LibraryWorld> {
        self.discover(k, 4, &HashMap::new())
    }

    fn single(&self) -> LibraryWorld {
        let mut worlds = self.plain(1);
        assert_eq!(1, worlds.len(), "{:?}", names(&worlds));
        worlds.remove(0)
    }
}

pub(crate) fn add<'a>(artist: Option<&'a str>, genre: Option<&'a str>, spread: f64) -> Add<'a> {
    Add {
        title: Some(""),
        artist,
        genre,
        spread,
    }
}

fn names(worlds: &[LibraryWorld]) -> Vec<String> {
    worlds.iter().map(|w| w.name.clone()).collect()
}

fn name_set(worlds: &[LibraryWorld]) -> BTreeSet<String> {
    worlds.iter().map(|w| w.name.clone()).collect()
}

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| s.to_string()).collect()
}

pub(crate) fn semantics(scores: &[(SemanticLabel, f32)]) -> TrackSemantics {
    let mut output = [0.0f32; TrackSemantics::OUTPUT_SIZE];
    for &(label, value) in scores {
        output[label.model_index()] = value;
    }
    TrackSemantics::from_model_output(&output).unwrap()
}

fn none() -> SemanticsById {
    HashMap::new()
}

fn track(id: &str, genre: Option<&str>) -> TrackDescriptor {
    TrackDescriptor {
        genre: genre.map(str::to_string),
        ..TrackDescriptor::new(id)
    }
}

#[test]
fn large_libraries_get_more_focused_mixes_without_bloating_the_shelf() {
    assert_eq!(1, recommended_k(4));
    assert_eq!(2, recommended_k(8));
    assert_eq!(4, recommended_k(16));
    assert_eq!(7, recommended_k(31));
    assert_eq!(8, recommended_k(209));
    assert_eq!(15, recommended_k(870));
    assert_eq!(16, recommended_k(5_000));
}

fn small_separated_library() -> Corpus {
    let mut c = corpus();
    for (group, genre) in ["Rock", "Electronic", "Jazz", "Classical"]
        .iter()
        .enumerate()
    {
        for index in 0..4 {
            c.add(
                &format!("{group}-{index}"),
                group as f64 * std::f64::consts::PI / 2.0,
                add(None, Some(genre), 0.02),
            );
        }
    }
    c
}

#[test]
fn sixteen_indexed_tracks_can_form_four_useful_named_worlds_automatically() {
    let library = small_separated_library();
    let worlds = discover_vectors(&library.tracks, &library.vectors, DIM, &none());
    assert_eq!(
        set(&["Rock", "Electronic", "Jazz", "Classical"]),
        name_set(&worlds)
    );
    assert_eq!(
        vec![4, 4, 4, 4],
        worlds.iter().map(|w| w.tracks.len()).collect::<Vec<_>>()
    );
    assert!(worlds
        .iter()
        .all(|w| w.tracks.iter().all(|t| w.supports_name(t))));
    assert!(library.plain(8).len() < worlds.len());
}

#[test]
fn automatic_cluster_count_uses_usable_vector_population_rather_than_unindexed_library_size() {
    let mut library = small_separated_library();
    for index in 0..80 {
        let id = format!("unindexed{index}");
        library.tracks.push(track(&id, Some("Pop")));
        match index % 4 {
            0 => {
                library.vectors.insert(id, vec![0.0; DIM]);
            }
            1 => {
                library.vectors.insert(id, vec![f32::NAN; DIM]);
            }
            2 => {
                library.vectors.insert(id, vec![1.0]);
            }
            _ => {}
        }
    }
    let first: Vec<TrackDescriptor> = library.tracks[..16].to_vec();
    library.tracks.extend(first);
    let worlds = discover_vectors(&library.tracks, &library.vectors, DIM, &none());
    assert_eq!(
        set(&["Rock", "Electronic", "Jazz", "Classical"]),
        name_set(&worlds)
    );
    assert_eq!(16, worlds.iter().map(|w| w.tracks.len()).sum::<usize>());
}

#[test]
fn production_fused_discovery_uses_its_supported_population_when_the_library_is_larger() {
    let mut library = small_separated_library();
    for i in 0..80 {
        library
            .tracks
            .push(track(&format!("unindexed{i}"), Some("Pop")));
    }
    let ids: Vec<String> = library.tracks.iter().map(|t| t.id.clone()).collect();
    let mut space =
        library_vector_fusion::build(&ids, &library.vectors, Some(&library.vectors), DIM, DIM)
            .unwrap();
    assert_eq!(16, space.size());
    let worlds = discover(&library.tracks, &mut space, &none(), &|| true, i64::MAX).unwrap();
    assert_eq!(
        set(&["Rock", "Electronic", "Jazz", "Classical"]),
        name_set(&worlds)
    );
    assert_eq!(
        vec![4, 4, 4, 4],
        worlds.iter().map(|w| w.tracks.len()).collect::<Vec<_>>()
    );
}

#[test]
fn a_world_is_named_after_the_genre_its_members_share() {
    let mut c = corpus();
    for i in 0..10 {
        let artist = format!("Artist{i}");
        c.add(
            &format!("rap{i}"),
            0.3,
            add(Some(&artist), Some("Hip-Hop"), 0.04),
        );
    }
    for i in 0..10 {
        let artist = format!("Band{i}");
        c.add(
            &format!("rock{i}"),
            3.5,
            add(Some(&artist), Some("Hard Rock"), 0.04),
        );
    }
    assert_eq!(set(&["Hip-Hop", "Hard Rock"]), name_set(&c.plain(2)));
}

#[test]
fn spellings_of_one_genre_are_counted_as_one_without_overclaiming_the_medoid_subtype() {
    let mut c = corpus();
    for (prefix, genre, who) in [
        ("a", "Hip-Hop", "Artist"),
        ("b", "Phonk", "Other"),
        ("c", "Trap", "Third"),
    ] {
        for i in 0..5 {
            let artist = format!("{who}{i}");
            c.add(
                &format!("{prefix}{i}"),
                0.3,
                add(Some(&artist), Some(genre), 0.04),
            );
        }
    }
    let world = c.single();
    assert_eq!(15, world.tracks.len());
    assert_eq!("Rap", world.name);
    assert!(world
        .tracks
        .iter()
        .all(|t| genres::normalize(t.genre.as_deref()).as_deref() == Some("rap")));
}

#[test]
fn broad_rap_support_cannot_turn_a_mixed_cluster_into_a_phonk_mix() {
    let mut c = corpus();
    c.add("phonk-medoid", 0.3, add(Some("P0"), Some("Phonk"), 0.0));
    for (prefix, genre, who, n) in [
        ("phonk", "Phonk", "P", 4),
        ("trap", "Trap", "T", 10),
        ("hiphop", "Hip-Hop", "H", 10),
        ("other", "Folk", "F", 7),
    ] {
        for i in 0..n {
            let artist = format!("{who}{i}");
            c.add(
                &format!("{prefix}{i}"),
                0.3,
                add(Some(&artist), Some(genre), 0.0),
            );
        }
    }
    let world = c.single();
    assert_eq!("Rap", world.name);
    assert_eq!(25, world.tracks.len());
    assert!(world
        .tracks
        .iter()
        .all(|t| genres::normalize(t.genre.as_deref()).as_deref() == Some("rap")));
}

#[test]
fn a_supported_subtype_may_name_a_mix_and_contradictory_members_are_removed() {
    let mut c = corpus();
    c.add("phonk-medoid", 0.3, add(Some("P0"), Some("Phonk"), 0.0));
    for (prefix, genre, who, n) in [
        ("phonk", "Phonk", "P", 23),
        ("trap", "Trap", "T", 6),
        ("other", "Folk", "F", 2),
    ] {
        for i in 0..n {
            let artist = format!("{who}{i}");
            c.add(
                &format!("{prefix}{i}"),
                0.3,
                add(Some(&artist), Some(genre), 0.0),
            );
        }
    }
    let world = c.single();
    assert_eq!("Phonk", world.name);
    assert_eq!(24, world.tracks.len());
    assert!(world
        .tracks
        .iter()
        .all(|t| t.genre.as_deref() == Some("Phonk")));
}

fn styled(groups: &[(&str, Option<&str>, &str, usize)]) -> Corpus {
    let mut c = corpus();
    for &(prefix, genre, who, n) in groups {
        for i in 0..n {
            let artist = format!("{who}{i}");
            c.add(&format!("{prefix}{i}"), 0.3, add(Some(&artist), genre, 0.0));
        }
    }
    c
}

#[test]
fn a_region_no_single_style_or_pair_can_name_takes_its_two_largest_followings() {
    let c = styled(&[
        ("rock", Some("Hard Rock"), "R", 9),
        ("pop", Some("Pop"), "P", 8),
        ("jazz", Some("Jazz"), "J", 7),
        ("folk", Some("Folk"), "F", 6),
    ]);
    let world = c.single();
    assert_eq!("Rock + Pop \u{2022} Mix", world.name);
    assert_eq!(LibraryWorldNameSource::MajorFamilies, world.name_source);
    assert_eq!(30, world.tracks.len());
}

#[test]
fn marginal_styles_keep_the_honest_placeholder_instead_of_an_arbitrary_pair() {
    let c = styled(&[
        ("a", Some("Ambient"), "A", 6),
        ("b", Some("Blues"), "B", 6),
        ("c", Some("Country"), "C", 6),
        ("d", Some("Reggae"), "D", 6),
        ("e", Some("Techno"), "E", 6),
    ]);
    let world = c.single();
    assert_eq!(LibraryWorldNameSource::Generic, world.name_source);
    assert_eq!(30, world.tracks.len());
}

#[test]
fn one_style_over_half_of_a_region_names_it_on_its_own() {
    let mut c = corpus();
    c.add("centre", 0.3, add(Some("Alone"), Some("Ambient"), 0.0));
    for &(prefix, genre, who, n) in &[
        ("ost", Some("Anime OST"), "C", 19),
        ("rock", Some("Rock"), "R", 3),
        ("pop", Some("Pop"), "P", 3),
        ("untagged", None, "U", 6),
    ] {
        for i in 0..n {
            let artist = format!("{who}{i}");
            c.add(&format!("{prefix}{i}"), 0.3, add(Some(&artist), genre, 0.0));
        }
    }
    let world = c.single();
    assert_eq!("Anime OST \u{2022} Mix", world.name);
    assert_eq!(LibraryWorldNameSource::LeadingStyle, world.name_source);
    assert_eq!(32, world.tracks.len());
    assert_eq!(Some("Anime OST"), world.representative().genre.as_deref());
    assert!(world.supports_name(&track("ost-cover", Some("Anime OST"))));
    assert!(!world.supports_name(&track("rock-cover", Some("Rock"))));
}

#[test]
fn half_of_a_region_is_the_bar_for_a_leading_style() {
    let region = |tagged: usize| {
        styled(&[
            ("ost", Some("Anime OST"), "C", tagged),
            ("untagged", None, "U", 32 - tagged),
        ])
        .single()
    };
    assert_eq!(LibraryWorldNameSource::LeadingStyle, region(16).name_source);
    assert_eq!(LibraryWorldNameSource::Generic, region(15).name_source);
}

#[test]
fn a_leading_style_split_across_subtypes_is_named_by_its_family() {
    let world = styled(&[
        ("film", Some("Film Score"), "F", 10),
        ("anime", Some("Anime Soundtrack"), "A", 8),
        ("untagged", None, "U", 14),
    ])
    .single();
    assert_eq!("Soundtrack \u{2022} Mix", world.name);
    assert_eq!(LibraryWorldNameSource::LeadingStyle, world.name_source);
}

#[test]
fn a_leading_style_with_a_real_second_following_keeps_the_pair_name() {
    let world = styled(&[
        ("rap", Some("Rap"), "R", 17),
        ("dance", Some("Dance"), "D", 4),
        ("untagged", None, "U", 11),
    ])
    .single();
    assert_eq!("Rap + Dance \u{2022} Mix", world.name);
    assert_eq!(LibraryWorldNameSource::MajorFamilies, world.name_source);
}

#[test]
fn a_supported_genre_replaces_a_contradictory_medoid_with_the_nearest_truthful_cover() {
    let mut c = corpus();
    c.add(
        "centre",
        0.3,
        Add {
            title: Some("Drift"),
            artist: Some("Alone"),
            genre: Some("Ambient"),
            spread: 0.0,
        },
    );
    for i in 0..19 {
        let artist = format!("Band{i}");
        c.add(
            &format!("rock{i}"),
            0.3,
            add(Some(&artist), Some("Hard Rock"), 0.04),
        );
    }
    for i in 0..12 {
        let artist = format!("Other{i}");
        c.add(
            &format!("other{i}"),
            3.5,
            add(Some(&artist), Some("Disco"), 0.04),
        );
    }
    let ids: Vec<String> = c.tracks.iter().map(|t| t.id.clone()).collect();
    let original = cluster_vectors(
        &ids,
        &c.vectors,
        DIM,
        2,
        4,
        track_clustering::DEFAULT_ITERATIONS,
    )
    .into_iter()
    .find(|cl| cl.members.iter().any(|m| m == "centre"))
    .unwrap();
    assert_eq!("centre", original.medoid());
    let world = c
        .plain(2)
        .into_iter()
        .find(|w| w.name == "Hard Rock")
        .unwrap();
    let expected = original.members.iter().find(|m| *m != "centre").unwrap();
    assert_eq!(expected, &world.representative().id);
    assert!(world
        .tracks
        .iter()
        .all(|t| t.genre.as_deref() == Some("Hard Rock")));
    assert!(world.tracks.iter().all(|t| world.supports_name(t)));
}

#[test]
fn a_genre_only_a_minority_shares_is_not_claimed() {
    let mut c = corpus();
    for i in 0..3 {
        let artist = format!("Artist{i}");
        c.add(
            &format!("tagged{i}"),
            0.3,
            add(Some(&artist), Some("Jazz"), 0.04),
        );
    }
    for i in 0..12 {
        let artist = format!("Artist{i}");
        c.add(&format!("untagged{i}"), 0.3, add(Some(&artist), None, 0.04));
    }
    assert_ne!("Jazz", c.single().name);
}

#[test]
fn with_no_shared_genre_a_world_falls_back_to_its_dominant_artist() {
    let mut c = corpus();
    for i in 0..12 {
        c.add(
            &format!("own{i}"),
            0.3,
            add(Some("The Same Band"), None, 0.04),
        );
    }
    for i in 0..3 {
        let artist = format!("Guest{i}");
        c.add(&format!("guest{i}"), 0.3, add(Some(&artist), None, 0.04));
    }
    assert_eq!("The Same Band \u{2022} Mix", c.single().name);
}

#[test]
fn with_nothing_shared_a_world_gets_a_neutral_discovery_label() {
    let mut c = corpus();
    for i in 0..12 {
        let (title, artist) = (format!("Song {i}"), format!("Artist{i}"));
        c.add(
            &format!("t{i}"),
            0.3,
            Add {
                title: Some(&title),
                artist: Some(&artist),
                genre: None,
                spread: 0.04,
            },
        );
    }
    assert_eq!("Discovery mix", c.single().name);
}

#[test]
fn a_supported_decade_sharpens_a_genre_mix_name() {
    let mut c = corpus();
    let tracks: Vec<TrackDescriptor> = (0..12)
        .map(|index| TrackDescriptor {
            title: Some(format!("Song {index}")),
            artist: Some(format!("Artist {index}")),
            genre: Some("Disco".into()),
            year: Some(1970 + index % 8),
            ..TrackDescriptor::new(format!("disco{index}"))
        })
        .collect();
    let vectors: HashMap<String, Vec<f32>> = tracks
        .iter()
        .map(|t| (t.id.clone(), c.vector(0.3, 0.04)))
        .collect();
    let worlds = discover_vectors_k(&tracks, &vectors, DIM, 1, 4, &none());
    assert_eq!(1, worlds.len());
    assert_eq!("Disco \u{2022} 1970s", worlds[0].name);
    assert!(worlds[0].tracks.iter().all(|t| worlds[0].supports_name(t)));
}

#[test]
fn a_narrow_subtype_below_minimum_size_keeps_the_supported_family() {
    let mut c = corpus();
    for i in 0..3 {
        c.add(&format!("phonk{i}"), 0.3, add(None, Some("Phonk"), 0.0));
    }
    c.add("trap", 0.3, add(None, Some("Trap"), 0.0));
    let world = c.single();
    assert_eq!("Rap", world.name);
    assert_eq!(4, world.tracks.len());
}

#[test]
fn a_narrow_decade_below_minimum_size_keeps_the_supported_genre() {
    let mut c = corpus();
    for i in 0..4 {
        c.add(&format!("rock{i}"), 0.3, add(None, Some("Rock"), 0.0));
    }
    for t in &mut c.tracks[..3] {
        t.year = Some(1995);
    }
    let world = c.single();
    assert_eq!("Rock", world.name);
    assert_eq!(4, world.tracks.len());
}

#[test]
fn a_genre_decade_intersection_must_cover_sixty_percent_of_the_original_region() {
    let mut c = corpus();
    for i in 0..6 {
        c.add(&format!("rock{i}"), 0.3, add(None, Some("Rock"), 0.0));
    }
    for i in 0..4 {
        c.add(&format!("other{i}"), 0.3, add(None, Some("Jazz"), 0.0));
    }
    for t in &mut c.tracks[..4] {
        t.year = Some(1995);
    }
    let world = c.single();
    assert_eq!("Rock", world.name);
    assert_eq!(6, world.tracks.len());
}

#[test]
fn a_shared_original_decade_names_untagged_music_without_claiming_a_genre() {
    let mut c = corpus();
    for i in 0..10 {
        let artist = format!("Artist{i}");
        c.add(&format!("track{i}"), 0.3, add(Some(&artist), None, 0.0));
    }
    c.tracks[0].year = Some(2026);
    for t in &mut c.tracks[1..=7] {
        t.original_year = Some(1994);
        t.year = Some(2026);
    }
    let world = c.single();
    assert_eq!("1990s", world.name);
    assert_eq!(LibraryWorldNameSource::Decade, world.name_source);
    assert_eq!("track1", world.representative().id);
    assert_eq!(7, world.tracks.len());
    assert!(world.tracks.iter().all(|t| world.supports_name(t)));
    assert!(!world.supports_name(&c.tracks[0]));
}

#[test]
fn unknown_years_do_not_let_a_minority_invent_a_decade_name() {
    let mut c = corpus();
    for i in 0..10 {
        c.add(&format!("track{i}"), 0.3, add(None, None, 0.0));
    }
    for t in &mut c.tracks[..5] {
        t.year = Some(1995);
    }
    assert_eq!("Discovery mix", c.single().name);
}

#[test]
fn artist_spelling_differences_and_one_odd_medoid_do_not_veto_a_supported_artist() {
    let mut c = corpus();
    c.add("guest", 0.3, add(Some("Someone else"), None, 0.0));
    c.add("main", 0.3, add(Some("The Band"), None, 0.0));
    for i in 0..6 {
        c.add(
            &format!("band{i}"),
            0.3,
            add(Some("  THE BAND  "), None, 0.0),
        );
    }
    let world = c.single();
    assert_eq!("The Band \u{2022} Mix", world.name);
    assert_eq!("main", world.representative().id);
    assert_eq!(7, world.tracks.len());
    assert!(world.tracks.iter().all(|t| world.supports_name(t)));
}

#[test]
fn unknown_and_compilation_artist_placeholders_cannot_name_a_region() {
    for artist in ["Unknown", "<unknown>", "Various Artists"] {
        let mut c = corpus();
        for i in 0..8 {
            c.add(&format!("track{i}"), 0.3, add(Some(artist), None, 0.0));
        }
        assert_eq!("Discovery mix", c.single().name, "{artist}");
    }
}

#[test]
fn calibrated_majority_semantics_can_replace_an_unclassified_medoid() {
    let mut c = corpus();
    for i in 0..8 {
        c.add(&format!("track{i}"), 0.3, add(None, None, 0.0));
    }
    let predictions: SemanticsById = c.tracks[1..]
        .iter()
        .map(|t| {
            (
                t.id.clone(),
                semantics(&[(SemanticLabel::GenreHipHop, 0.56)]),
            )
        })
        .collect();
    let worlds = c.discover(1, 4, &predictions);
    assert_eq!(1, worlds.len());
    assert_eq!("Hip-Hop", worlds[0].name);
    assert_eq!("track1", worlds[0].representative().id);
    assert_eq!(7, worlds[0].tracks.len());
}

#[test]
fn the_biggest_world_leads_and_every_world_keeps_its_medoid_first() {
    let mut c = corpus();
    for i in 0..20 {
        let artist = format!("Artist{i}");
        c.add(
            &format!("big{i}"),
            0.3,
            add(Some(&artist), Some("Disco"), 0.04),
        );
    }
    for i in 0..6 {
        let artist = format!("Other{i}");
        c.add(
            &format!("small{i}"),
            3.5,
            add(Some(&artist), Some("Techno"), 0.04),
        );
    }
    let worlds = c.plain(2);
    assert_eq!(vec!["Disco", "Techno"], names(&worlds));
    assert!(worlds.iter().all(|w| w.representative() == &w.tracks[0]));
}

#[test]
fn a_metadata_sparse_embedding_region_can_still_be_offered_without_a_false_claim() {
    let mut c = corpus();
    for i in 0..12 {
        c.add(
            &format!("t{i}"),
            0.3,
            Add {
                title: None,
                artist: None,
                genre: None,
                spread: 0.04,
            },
        );
    }
    assert_eq!("Discovery mix", c.single().name);
}

#[test]
fn tracks_the_index_has_not_reached_yet_are_absent_rather_than_pooled_together() {
    let mut c = corpus();
    for i in 0..10 {
        let artist = format!("Artist{i}");
        c.add(
            &format!("known{i}"),
            0.3,
            add(Some(&artist), Some("Disco"), 0.04),
        );
    }
    for i in 0..10 {
        let artist = format!("Other{i}");
        c.add(
            &format!("known2{i}"),
            3.4,
            add(Some(&artist), Some("Techno"), 0.04),
        );
    }
    let mut library = c.tracks.clone();
    for index in 1..=10 {
        library.push(TrackDescriptor {
            title: Some(format!("Cold {index}")),
            genre: Some("Ska".into()),
            ..TrackDescriptor::new(format!("cold{index}"))
        });
    }
    let worlds = discover_vectors_k(&library, &c.vectors, DIM, 2, 4, &none());
    let named: HashSet<&String> = worlds
        .iter()
        .flat_map(|w| w.tracks.iter().map(|t| &t.id))
        .collect();
    assert!(named.iter().all(|id| !id.starts_with("cold")));
    assert!(worlds.iter().all(|w| w.name != "Ska"));
}

fn titled(
    c: &mut Corpus,
    id: &str,
    angle: f64,
    title: &str,
    artist: Option<&str>,
    genre: Option<&str>,
) {
    c.add(
        id,
        angle,
        Add {
            title: Some(title),
            artist,
            genre,
            spread: 0.0,
        },
    );
}

#[test]
fn corroborated_novelty_routing_splits_music_and_uses_a_truthful_name() {
    let novelty_titles = [
        "Prowler Goku Meme",
        "To Be Continued (Green Screen)",
        "[Unknown TikTok Audio]",
        "Old Town Road (AI Cover)",
        "Goofy Ahh Parody",
    ];
    let mut c = corpus();
    for i in 0..5 {
        let (title, artist) = (format!("Ordinary song {i}"), format!("Band {i}"));
        titled(
            &mut c,
            &format!("music{i}"),
            0.3,
            &title,
            Some(&artist),
            Some("Rock"),
        );
    }
    for (i, title) in novelty_titles.iter().enumerate() {
        let artist = format!("Creator {i}");
        titled(&mut c, &format!("clip{i}"), 0.3, title, Some(&artist), None);
    }
    let predictions: SemanticsById = c
        .tracks
        .iter()
        .map(|t| {
            let s = if t.id.starts_with("clip") {
                semantics(&[
                    (SemanticLabel::Music, 0.70),
                    (SemanticLabel::NoveltyProxy, 0.80),
                    (SemanticLabel::MoodFunny, 0.60),
                ])
            } else {
                semantics(&[(SemanticLabel::Music, 0.95)])
            };
            (t.id.clone(), s)
        })
        .collect();
    let worlds = c.discover(1, 4, &predictions);
    let music: Vec<&LibraryWorld> = worlds
        .iter()
        .filter(|w| w.content == LibraryWorldContent::Music)
        .collect();
    let novelty: Vec<&LibraryWorld> = worlds
        .iter()
        .filter(|w| w.content == LibraryWorldContent::Novelty)
        .collect();
    assert_eq!((1, 1), (music.len(), novelty.len()));
    assert_eq!("Rock", music[0].name);
    assert!(music[0].tracks.iter().all(|t| t.id.starts_with("music")));
    assert_eq!("Meme & Viral Audio", novelty[0].name);
    assert_eq!(LibraryWorldNameSource::Semantic, novelty[0].name_source);
    assert_eq!(
        Some(LibraryWorldSemanticTitle::MemeViralAudio),
        novelty[0].semantic_title
    );
    assert!(novelty[0].tracks.iter().all(|t| t.id.starts_with("clip")));
    let admitted: Vec<&String> = worlds
        .iter()
        .flat_map(|w| w.tracks.iter().map(|t| &t.id))
        .collect();
    let unique: HashSet<&String> = admitted.iter().copied().collect();
    assert_eq!(admitted.len(), unique.len());
    assert_eq!(
        c.tracks.iter().map(|t| &t.id).collect::<HashSet<_>>(),
        unique
    );
}

#[test]
fn acoustic_novelty_proxy_requires_metadata_corroboration() {
    let mut c = corpus();
    for i in 0..8 {
        let (title, artist) = (format!("Memento theme {i}"), format!("Composer {i}"));
        titled(
            &mut c,
            &format!("track{i}"),
            0.3,
            &title,
            Some(&artist),
            Some("Rock"),
        );
    }
    let predictions: SemanticsById = c
        .tracks
        .iter()
        .map(|t| {
            (
                t.id.clone(),
                semantics(&[
                    (SemanticLabel::Music, 0.70),
                    (SemanticLabel::NoveltyProxy, 0.99),
                    (SemanticLabel::MoodFunny, 0.99),
                ]),
            )
        })
        .collect();
    let worlds = c.discover(1, 4, &predictions);
    assert_eq!(1, worlds.len());
    assert_eq!(LibraryWorldContent::Music, worlds[0].content);
    assert_eq!("Rock", worlds[0].name);
    assert_eq!(
        c.tracks.iter().map(|t| &t.id).collect::<HashSet<_>>(),
        worlds[0]
            .tracks
            .iter()
            .map(|t| &t.id)
            .collect::<HashSet<_>>()
    );
}

#[test]
fn dominant_speech_and_effects_scores_route_into_separate_special_worlds() {
    let mut c = corpus();
    for i in 0..4 {
        titled(
            &mut c,
            &format!("music{i}"),
            0.3,
            &format!("Ordinary song {i}"),
            None,
            Some("Rock"),
        );
    }
    for i in 0..4 {
        titled(
            &mut c,
            &format!("speech{i}"),
            0.3,
            &format!("Spoken item {i}"),
            None,
            None,
        );
    }
    for i in 0..4 {
        titled(
            &mut c,
            &format!("effect{i}"),
            0.3,
            &format!("Transient item {i}"),
            None,
            None,
        );
    }
    let predictions: SemanticsById = c
        .tracks
        .iter()
        .map(|t| {
            let s = if t.id.starts_with("speech") {
                semantics(&[
                    (SemanticLabel::Music, 0.08),
                    (SemanticLabel::Speech, 0.72),
                    (SemanticLabel::SoundEffects, 0.60),
                ])
            } else if t.id.starts_with("effect") {
                semantics(&[
                    (SemanticLabel::Music, 0.08),
                    (SemanticLabel::Speech, 0.60),
                    (SemanticLabel::SoundEffects, 0.72),
                ])
            } else {
                semantics(&[
                    (SemanticLabel::Music, 0.92),
                    (SemanticLabel::Speech, 0.12),
                    (SemanticLabel::SoundEffects, 0.12),
                ])
            };
            (t.id.clone(), s)
        })
        .collect();
    let worlds = c.discover(1, 4, &predictions);
    let contents: HashSet<LibraryWorldContent> = worlds.iter().map(|w| w.content).collect();
    assert_eq!(
        [
            LibraryWorldContent::Music,
            LibraryWorldContent::Spoken,
            LibraryWorldContent::SoundEffects
        ]
        .into_iter()
        .collect::<HashSet<_>>(),
        contents
    );
    for (content, prefix) in [
        (LibraryWorldContent::Music, "music"),
        (LibraryWorldContent::Spoken, "speech"),
        (LibraryWorldContent::SoundEffects, "effect"),
    ] {
        let only: Vec<&LibraryWorld> = worlds.iter().filter(|w| w.content == content).collect();
        assert_eq!(1, only.len());
        assert!(only[0].tracks.iter().all(|t| t.id.starts_with(prefix)));
    }
}

#[test]
fn small_corroborated_novelty_groups_combine_into_one_useful_category() {
    let mut c = corpus();
    for i in 0..4 {
        titled(
            &mut c,
            &format!("rock{i}"),
            0.0,
            &format!("Rock song {i}"),
            None,
            Some("Rock"),
        );
    }
    for i in 0..2 {
        titled(
            &mut c,
            &format!("left-meme{i}"),
            0.0,
            &format!("Left Meme Clip {i}"),
            None,
            None,
        );
    }
    for i in 0..4 {
        titled(
            &mut c,
            &format!("electronic{i}"),
            3.14,
            &format!("Electronic song {i}"),
            None,
            Some("Electronic"),
        );
    }
    for i in 0..2 {
        titled(
            &mut c,
            &format!("right-meme{i}"),
            3.14,
            &format!("Right Meme Clip {i}"),
            None,
            None,
        );
    }
    let worlds = c.plain(2);
    let novelty: Vec<&LibraryWorld> = worlds
        .iter()
        .filter(|w| w.content == LibraryWorldContent::Novelty)
        .collect();
    assert_eq!(1, novelty.len());
    assert_eq!(4, novelty[0].tracks.len());
    assert!(novelty[0].tracks.iter().all(|t| t.id.contains("meme")));
    assert_eq!(
        1,
        worlds
            .iter()
            .filter(|w| w.name == "Meme & Viral Audio")
            .count()
    );
    assert_eq!(
        2,
        worlds
            .iter()
            .filter(|w| w.content == LibraryWorldContent::Music)
            .count()
    );
}

#[test]
fn a_special_route_below_minimum_size_is_omitted_instead_of_leaking_into_music() {
    let mut c = corpus();
    for i in 0..6 {
        titled(
            &mut c,
            &format!("music{i}"),
            0.3,
            &format!("Song {i}"),
            None,
            Some("Rock"),
        );
    }
    for i in 0..2 {
        titled(
            &mut c,
            &format!("meme{i}"),
            0.3,
            &format!("Meme Clip {i}"),
            None,
            None,
        );
    }
    let worlds = c.plain(1);
    assert_eq!(1, worlds.len());
    assert_eq!(LibraryWorldContent::Music, worlds[0].content);
    assert!(worlds[0].tracks.iter().all(|t| t.id.starts_with("music")));
}

#[test]
fn only_held_out_precise_semantic_genres_can_name_metadata_sparse_music() {
    let mut c = corpus();
    for i in 0..8 {
        titled(
            &mut c,
            &format!("track{i}"),
            0.3,
            &format!("Track {i}"),
            None,
            None,
        );
    }
    let with = |p: f32| -> SemanticsById {
        c.tracks
            .iter()
            .map(|t| (t.id.clone(), semantics(&[(SemanticLabel::GenreHipHop, p)])))
            .collect()
    };
    assert_eq!("Hip-Hop", c.discover(1, 4, &with(0.551))[0].name);
    assert_eq!("Discovery mix", c.discover(1, 4, &with(0.549))[0].name);
}

#[test]
fn uncalibrated_semantic_outputs_cannot_make_a_mix_title_claim() {
    let mut c = corpus();
    for i in 0..8 {
        titled(
            &mut c,
            &format!("track{i}"),
            0.3,
            &format!("Track {i}"),
            None,
            None,
        );
    }
    let predictions: SemanticsById = c
        .tracks
        .iter()
        .map(|t| {
            (
                t.id.clone(),
                semantics(&[
                    (SemanticLabel::GenrePop, 0.99),
                    (SemanticLabel::GenreMetal, 0.99),
                    (SemanticLabel::Instrumental, 0.99),
                ]),
            )
        })
        .collect();
    let worlds = c.discover(1, 4, &predictions);
    assert_eq!(1, worlds.len());
    assert_eq!("Discovery mix", worlds[0].name);
    assert_eq!(LibraryWorldNameSource::Generic, worlds[0].name_source);
    assert_eq!(None, worlds[0].semantic_title);
}

#[test]
fn a_low_confidence_boundary_track_is_trimmed_rather_than_used_to_fill_a_mix() {
    let mut tracks = Vec::new();
    let mut vectors = HashMap::new();
    let mut add = |id: String, x: f32, y: f32| {
        tracks.push(TrackDescriptor {
            title: Some(id.clone()),
            artist: Some(id.clone()),
            genre: Some("Disco".into()),
            ..TrackDescriptor::new(id.clone())
        });
        vectors.insert(id, vec![x, y, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    };
    for i in 0..8 {
        add(format!("left{i}"), 1.0, 0.0);
    }
    for i in 0..8 {
        add(format!("right{i}"), -1.0, 0.0);
    }
    add("boundary".into(), 0.0, 1.0);
    let ids: Vec<String> = tracks.iter().map(|t| t.id.clone()).collect();
    let clustered = cluster_vectors(
        &ids,
        &vectors,
        DIM,
        2,
        4,
        track_clustering::DEFAULT_ITERATIONS,
    );
    let all: Vec<&track_clustering::TrackClusterMembership> =
        clustered.iter().flat_map(|c| &c.memberships).collect();
    let boundary = all.iter().find(|m| m.track_id == "boundary").unwrap();
    let core_min = all
        .iter()
        .filter(|m| m.track_id != "boundary")
        .map(|m| m.centroid_similarity)
        .fold(f32::INFINITY, f32::min);
    assert!(boundary.centroid_similarity < core_min, "{boundary:?}");
    let worlds = discover_vectors_k(&tracks, &vectors, DIM, 2, 4, &none());
    let admitted: Vec<&String> = worlds
        .iter()
        .flat_map(|w| w.tracks.iter().map(|t| &t.id))
        .collect();
    assert_eq!(16, admitted.len());
    assert!(admitted.iter().all(|id| *id != "boundary"));
}

#[test]
fn an_empty_library_has_no_worlds() {
    assert!(discover_vectors(&[], &HashMap::new(), DIM, &none()).is_empty());
    let mut c = corpus();
    for i in 0..6 {
        c.add(&format!("t{i}"), 0.3, add(None, Some("Disco"), 0.04));
    }
    assert!(discover_vectors(&c.tracks, &HashMap::new(), DIM, &none()).is_empty());
}

#[test]
fn a_non_positive_minimum_size_is_rejected_rather_than_reaching_k_means() {
    let mut c = corpus();
    for i in 0..6 {
        c.add(&format!("t{i}"), 0.3, add(None, Some("Disco"), 0.04));
    }
    let ids: Vec<String> = c.tracks.iter().map(|t| t.id.clone()).collect();
    assert!(catch_unwind(|| cluster_vectors(&ids, &c.vectors, DIM, 2, 0, 20)).is_err());
    let empty = HashMap::new();
    let refused = catch_unwind(|| cluster_vectors(&ids, &empty, DIM, 8, 0, 20)).unwrap_err();
    let message = refused
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_default();
    assert!(
        message.contains("Minimum cluster size must be positive"),
        "{message}"
    );
    let rows = vec![1.0f32; ids.len() * DIM];
    assert!(catch_unwind(|| {
        let mut space = LibraryVectorSpace::new(
            ids.clone(),
            rows.clone(),
            DIM,
            LibraryVectorSource::Audio,
            0,
        );
        track_clustering::cluster_space(&mut space, 2, 0, 20, &|| true)
    })
    .is_err());
    assert!(catch_unwind(|| c.discover(2, 0, &HashMap::new())).is_err());
}

#[test]
fn style_blend_beats_shared_release_decade() {
    let mut c = corpus();
    for i in 0..4 {
        c.add(
            &format!("game{i}"),
            0.3,
            add(Some("Jeremy Soule"), Some("Video Game Music"), 0.0),
        );
    }
    for i in 0..4 {
        let artist = format!("Rock{i}");
        c.add(
            &format!("rock{i}"),
            0.3,
            add(Some(&artist), Some("Rock"), 0.0),
        );
    }
    for i in 0..4 {
        let artist = format!("Pop{i}");
        c.add(
            &format!("pop{i}"),
            0.3,
            add(Some(&artist), Some("Pop"), 0.0),
        );
    }
    for t in &mut c.tracks[..9] {
        t.year = Some(2011);
    }
    let world = c.single();
    assert_eq!(LibraryWorldNameSource::GenreBlend, world.name_source);
    assert_ne!("2010s", world.name);
}

#[test]
fn duplicate_music_world_titles_disambiguate_with_distinct_subgenre_qualifiers() {
    let mut c = corpus();
    for &(prefix, genre, artist, n, angle) in &[
        ("hard", "Hard Rock", "BandA", 5, 0.2),
        ("rockA", "Rock", "BandA", 3, 0.2),
        ("popA", "Pop Rock", "BandA", 2, 0.2),
        ("russ", "Russian Rock", "BandB", 5, 3.2),
        ("rockB", "Rock", "BandB", 3, 3.2),
        ("punkB", "Punk Rock", "BandB", 2, 3.2),
    ] {
        for i in 0..n {
            c.add(
                &format!("{prefix}{i}"),
                angle,
                add(Some(artist), Some(genre), 0.01),
            );
        }
    }
    let worlds = c.plain(2);
    assert_eq!(2, worlds.len());
    assert_eq!(
        set(&["Rock \u{2022} Hard Rock", "Rock \u{2022} Russian Rock"]),
        name_set(&worlds)
    );
    assert!(worlds.iter().all(|w| w.supports_name(w.representative())));
    let hard = worlds
        .iter()
        .find(|w| w.name == "Rock \u{2022} Hard Rock")
        .unwrap();
    assert!(hard.supports_name(&track("hr", Some("Hard Rock"))));
    assert!(!hard.supports_name(&track("pr", Some("Pop Rock"))));
}

#[test]
fn disambiguated_worlds_promote_a_qualifier_supporting_representative_and_reset_orphaned_suffixes_after_playlist_rename(
) {
    let mut c = corpus();
    c.add("plain0", 0.2, add(Some("BandA"), Some("Rock"), 0.0));
    for i in 0..3 {
        c.add(
            &format!("plainA{i}"),
            0.2,
            add(Some("BandA"), Some("Rock"), 0.02),
        );
    }
    for i in 0..5 {
        c.add(
            &format!("punk{i}"),
            0.2,
            add(Some("BandA"), Some("Punk Rock"), 0.02),
        );
    }
    for i in 0..9 {
        c.add(
            &format!("gym{i}"),
            3.2,
            add(Some("BandB"), Some("Rock"), 0.01),
        );
    }
    let discovered = c.plain(2);
    let punk = discovered
        .iter()
        .find(|w| w.name == "Rock \u{2022} Punk Rock")
        .unwrap();
    assert_eq!(Some("Punk Rock"), punk.representative().genre.as_deref());
    assert!(punk.supports_name(punk.representative()));
    let gym: HashSet<String> = (0..9).map(|i| format!("gym{i}")).collect();
    let after = named_after_groups(
        discovered,
        &[("Gym".into(), gym)],
        GROUP_NAME_CONTAINMENT,
        &[],
    );
    assert_eq!(set(&["Gym", "Rock"]), name_set(&after));
}

#[test]
fn genre_decade_title_and_cover_invariant_survive_mixed_or_missing_years_after_incremental_joins() {
    let disco = |id: &str, title: &str, artist: &str, year: Option<i32>| TrackDescriptor {
        title: Some(title.into()),
        artist: Some(artist.into()),
        genre: Some("Disco".into()),
        year,
        ..TrackDescriptor::new(id)
    };
    let seventies: Vec<TrackDescriptor> = (0..6)
        .map(|i| {
            disco(
                &format!("d70_{i}"),
                &format!("Boogie {i}"),
                &format!("Band {i}"),
                Some(1978),
            )
        })
        .collect();
    let yearless = disco("d_none", "Unknown Cut", "Band X", None);
    let eighties = disco("d_80", "Late Groove", "Band Y", Some(1982));
    let mut tracks = seventies.clone();
    tracks.push(yearless.clone());
    tracks.push(eighties.clone());
    let joined = LibraryWorld::new("Disco \u{2022} 1970s", tracks);
    assert_eq!(None, joined.disambiguation_suffix());
    assert!(joined.supports_name(&seventies[1]));
    assert!(!joined.supports_name(&yearless));
    assert!(!joined.supports_name(&eighties));
    let retitled = named_after_groups(vec![joined], &[], GROUP_NAME_CONTAINMENT, &[]);
    assert_eq!("Disco \u{2022} 1970s", retitled[0].name);
}
