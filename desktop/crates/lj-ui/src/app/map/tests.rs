// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The phone's Map tests (MapTabTest.kt, MapLensesTest.kt, MapInteractionTest.kt,
//! MapIndexingHelpTest.kt and the page parts of MapPageCacheTest.kt), each named after its
//! Kotlin test, over the logic ported from them; then the desktop's own view.

use std::collections::HashMap;
use std::sync::Arc;

use lj_app_analysis::{State, Status, StopReason};
use lj_history::library_stats::{summarize, LibraryListening, RegionListening};
use lj_history::linked::LinkedMap;
use lj_history::types::{TrackId as HistoryId, TrackStats};
use lj_smart::cluster::{LibraryWorld, LibraryWorldNameSource, LibraryWorldSemanticTitle};
use lj_smart::TrackDescriptor;
use lj_smart_service::map::MapLayout;

use super::labels::*;
use super::lens::*;
use super::page::*;
use super::present::{indexing_help, IndexingHelp};
use super::view::*;

fn dot_at(id: &str, x: f32, y: f32, region: i32) -> MapDot {
    MapDot {
        id: Arc::from(id),
        x,
        y,
        region,
        plays: 0,
        skip_rate: 0.0,
        listens: 0,
    }
}

fn dot(id: &str) -> MapDot {
    dot_at(id, 0.5, 0.5, 0)
}

/// MapLensesTest's `dot(region, plays, skipRate)`: listens default to plays.
fn ldot(region: i32, plays: i32, skip_rate: f32) -> MapDot {
    MapDot {
        plays,
        listens: plays,
        skip_rate,
        ..dot_at("t", 0.5, 0.5, region)
    }
}

fn listening(
    track_count: i32,
    never_played: i32,
    half: i32,
    regions: Vec<RegionListening>,
    darkest: Option<i32>,
    skippiest: Option<i32>,
    max_plays: i32,
) -> LibraryListening {
    LibraryListening {
        track_count,
        never_played,
        tracks_for_half_of_plays: half,
        regions,
        darkest_region: darkest,
        skippiest_region: skippiest,
        max_plays,
    }
}

fn rl(region: i32, tracks: i32, never: i32, plays: i32, skip: f32) -> RegionListening {
    RegionListening {
        region,
        track_count: tracks,
        never_played: never,
        plays,
        skip_rate: skip,
    }
}

fn empty_listening() -> LibraryListening {
    listening(0, 0, 0, Vec::new(), None, None, 0)
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn track(id: &str) -> TrackDescriptor {
    TrackDescriptor::new(id)
}

fn tg(id: String, genre: &str) -> TrackDescriptor {
    TrackDescriptor {
        genre: Some(genre.to_string()),
        ..TrackDescriptor::new(id)
    }
}

fn world(name: &str, source: LibraryWorldNameSource) -> LibraryWorld {
    LibraryWorld::new(name, vec![track(&format!("t-{name}"))]).with_source(source)
}

fn approx(a: f32, b: f32, tol: f32) -> bool {
    (a - b).abs() <= tol
}

// ----- MapTabTest -----

#[test]
fn small_regions_use_a_total_only_unplayed_headline_instead_of_inventing_a_darkest_region() {
    let small = listening(
        16,
        8,
        3,
        (0..4).map(|i| rl(i, 4, 2, 100, 0.1)).collect(),
        None,
        None,
        50,
    );
    let n = names(&["Quiet Orbit", "Amber Lane", "Glass Harbour", "Neon Field"]);
    assert!(available_lenses(&small, MIN_EVENTS_FOR_STATS).contains(&MapLens::NeverPlayed));
    assert!(unplayed_headline_region(&small, &n).is_none());
}

#[test]
fn missing_names_or_missing_region_stats_fall_back_to_the_total_only_unplayed_headline() {
    let missing_name = LibraryListening {
        darkest_region: Some(0),
        regions: vec![rl(0, 10, 5, 50, 0.0)],
        ..empty_listening()
    };
    let missing_stats = LibraryListening {
        darkest_region: Some(0),
        ..empty_listening()
    };
    let fully_played = LibraryListening {
        darkest_region: Some(0),
        regions: vec![rl(0, 10, 0, 50, 0.0)],
        ..empty_listening()
    };
    assert!(unplayed_headline_region(&missing_name, &names(&[""])).is_none());
    assert!(unplayed_headline_region(&missing_stats, &names(&["Quiet Orbit"])).is_none());
    assert!(unplayed_headline_region(&fully_played, &names(&["Quiet Orbit"])).is_none());
}

#[test]
fn a_supported_named_unplayed_comparison_looks_up_region_identity_instead_of_list_position() {
    let target = rl(2, 12, 9, 50, 0.0);
    let supported = LibraryListening {
        darkest_region: Some(2),
        regions: vec![target.clone()],
        ..empty_listening()
    };
    let n = names(&["Amber Lane", "Neon Field", "Quiet Orbit"]);
    assert_eq!(unplayed_headline_region(&supported, &n), Some(&target));
}

#[test]
fn pinch_keeps_the_point_beneath_the_gesture_centroid_in_place() {
    let current = MapViewport {
        zoom: 2.0,
        pan_x: -100.0,
        pan_y: -80.0,
    };
    let target = (0.3125, 0.316_666_66);
    let before = screen_point(target.0, target.1, 800.0, 600.0, 2.0, -100.0, -80.0);
    let after = transform_map_viewport(current, (400.0, 300.0), (0.0, 0.0), 1.5, 800.0, 600.0);
    let moved = screen_point(
        target.0,
        target.1,
        800.0,
        600.0,
        after.zoom,
        after.pan_x,
        after.pan_y,
    );
    assert!(approx(before.0, moved.0, 0.001) && approx(before.1, moved.1, 0.001));
    assert_eq!(after.zoom, 3.0);
}

#[test]
fn pinch_and_pan_use_the_clamped_zoom_factor_at_the_zoom_limit() {
    let current = MapViewport {
        zoom: 5.0,
        pan_x: -1000.0,
        pan_y: -800.0,
    };
    let r = transform_map_viewport(current, (400.0, 300.0), (20.0, -10.0), 2.0, 800.0, 600.0);
    assert_eq!(r.zoom, 6.0);
    assert!(approx(r.pan_x, -1260.0, 0.001));
    assert!(approx(r.pan_y, -1030.0, 0.001));
}

#[test]
fn zooming_back_to_overview_removes_all_pan_and_cannot_strand_the_map() {
    let r = transform_map_viewport(
        MapViewport {
            zoom: 2.0,
            pan_x: -600.0,
            pan_y: -400.0,
        },
        (700.0, 500.0),
        (-50.0, 40.0),
        0.1,
        800.0,
        600.0,
    );
    assert_eq!(
        r,
        MapViewport {
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0
        }
    );
}

fn place(anchors: &[LabelAnchor], zoom: f32, pan_x: f32, pan_y: f32) -> Vec<LabelPlacement> {
    label_placements(anchors, &Frame::plot(800.0, 600.0, zoom, pan_x, pan_y), 6.0)
}

#[test]
fn label_collisions_preserve_the_first_priority_region_instead_of_overprinting_names() {
    let selected = LabelAnchor::new(2, [0.5, 0.5], 180.0, 30.0);
    let other = LabelAnchor::new(0, [0.52, 0.5], 180.0, 30.0);
    let labels = place(&[selected, other], 1.0, 0.0, 0.0);
    assert_eq!(labels.iter().map(|l| l.region).collect::<Vec<_>>(), vec![2]);
    assert!(labels[0].bounds.contains(400.0, 300.0));
}

#[test]
fn zoom_reveals_nearby_labels_when_their_names_can_fit_separately() {
    let anchors = [
        LabelAnchor::new(0, [0.4, 0.5], 120.0, 30.0),
        LabelAnchor::new(1, [0.5, 0.5], 120.0, 30.0),
    ];
    let overview = place(&anchors, 1.0, 0.0, 0.0);
    let zoomed = place(&anchors, 2.0, -320.0, -300.0);
    assert_eq!(overview.len(), 1);
    assert_eq!(
        zoomed.iter().map(|l| l.region).collect::<Vec<_>>(),
        vec![0, 1]
    );
    assert!(!zoomed[0].bounds.overlaps(&zoomed[1].bounds));
}

#[test]
fn repainting_a_stationary_map_reuses_label_hit_bounds_and_collision_results() {
    let layout = LabelLayout::new(vec![
        LabelAnchor::new(0, [0.4, 0.5], 120.0, 30.0),
        LabelAnchor::new(1, [0.5, 0.5], 120.0, 30.0),
    ]);
    let f = Frame::plot(800.0, 600.0, 1.0, 0.0, 0.0);
    let first = layout.placements(&f, 6.0);
    for _ in 0..60 {
        assert!(Arc::ptr_eq(&first, &layout.placements(&f, 6.0)));
    }
    assert_eq!(first.iter().map(|l| l.region).collect::<Vec<_>>(), vec![0]);
    assert!(first[0].bounds.contains(320.0, 300.0));
    let z = Frame::plot(800.0, 600.0, 2.0, -320.0, -300.0);
    let zoomed = layout.placements(&z, 6.0);
    assert_eq!(
        zoomed.iter().map(|l| l.region).collect::<Vec<_>>(),
        vec![0, 1]
    );
    assert!(zoomed[1].bounds.contains(480.0, 300.0));
    assert!(Arc::ptr_eq(&zoomed, &layout.placements(&z, 6.0)));
}

#[test]
fn label_cache_invalidates_each_geometry_input_and_cannot_retain_an_old_tap_target() {
    let anchors = vec![LabelAnchor::new(0, [0.5, 0.5], 120.0, 30.0)];
    let base = [800.0, 600.0, 2.0, -320.0, -300.0, 6.0];
    let place = |l: &LabelLayout, v: [f32; 6]| {
        l.placements(&Frame::plot(v[0], v[1], v[2], v[3], v[4]), v[5])
    };
    for changed in 0..base.len() {
        let layout = LabelLayout::new(anchors.clone());
        let first = place(&layout, base);
        let mut altered = base;
        altered[changed] += 1.0;
        let second = place(&layout, altered);
        assert!(!Arc::ptr_eq(&first, &second), "geometry input {changed}");
        assert_eq!(
            *second,
            label_placements(
                &anchors,
                &Frame::plot(altered[0], altered[1], altered[2], altered[3], altered[4]),
                altered[5]
            )
        );
        assert_eq!(*first, *place(&layout, base));
    }
}

#[test]
fn changing_label_selection_or_measurements_creates_a_fresh_collision_layout() {
    let first = LabelAnchor::new(0, [0.5, 0.5], 120.0, 30.0);
    let second = LabelAnchor::new(1, [0.55, 0.5], 120.0, 30.0);
    let regions = |a: Vec<LabelAnchor>| {
        LabelLayout::new(a)
            .placements(&Frame::plot(800.0, 600.0, 1.0, 0.0, 0.0), 6.0)
            .iter()
            .map(|l| l.region)
            .collect::<Vec<_>>()
    };
    assert_eq!(regions(vec![first, second]), vec![0]);
    assert_eq!(regions(vec![second, first]), vec![1]);
    let narrow = |a: LabelAnchor| LabelAnchor { width: 20.0, ..a };
    assert_eq!(regions(vec![narrow(first), narrow(second)]), vec![0, 1]);
}

#[test]
fn label_visibility_follows_space_instead_of_a_fixed_five_region_ceiling() {
    let anchors: Vec<LabelAnchor> = (0..9)
        .map(|r| {
            LabelAnchor::new(
                r,
                [(r % 3 + 1) as f32 / 4.0, (r / 3 + 1) as f32 / 4.0],
                80.0,
                30.0,
            )
        })
        .collect();
    assert_eq!(place(&anchors, 1.0, 0.0, 0.0).len(), 9);
}

#[test]
fn an_offscreen_label_does_not_consume_visible_label_space() {
    let anchors = [
        LabelAnchor::new(0, [0.1, 0.5], 120.0, 30.0),
        LabelAnchor::new(1, [0.5, 0.5], 120.0, 30.0),
    ];
    let labels = place(&anchors, 2.0, -320.0, -300.0);
    assert_eq!(labels.iter().map(|l| l.region).collect::<Vec<_>>(), vec![1]);
}

#[test]
fn screen_position_places_a_dot_using_the_zoom_and_pan_transform() {
    assert_eq!(
        screen_point(0.25, 0.75, 800.0, 600.0, 2.0, 50.0, -20.0),
        (450.0, 880.0)
    );
}

#[test]
fn nearest_finds_a_dot_under_a_zoomed_and_panned_tap() {
    let target = dot_at("target", 0.5, 0.5, 0);
    let decoy = dot_at("decoy", 0.0, 0.0, 0);
    let tap = screen_point(0.5, 0.5, 800.0, 600.0, 2.0, 50.0, -20.0);
    let dots = vec![decoy, target];
    assert_eq!(
        nearest(&dots, tap, 800.0, 600.0, 2.0, 50.0, -20.0, 24.0),
        Some(1)
    );
    // The grid gives the same answer.
    assert_eq!(
        DotIndex::new(&dots).nearest(&dots, tap, 800.0, 600.0, 2.0, 50.0, -20.0, 24.0),
        Some(1)
    );
}

#[test]
fn nearest_returns_the_closer_of_two_dots() {
    let dots = vec![dot_at("far", 0.9, 0.9, 0), dot_at("near", 0.1, 0.1, 0)];
    assert_eq!(
        nearest(&dots, (100.0, 100.0), 1000.0, 1000.0, 1.0, 0.0, 0.0, 24.0),
        Some(1)
    );
}

#[test]
fn nearest_respects_the_hit_radius_boundary() {
    let dots = vec![dot_at("origin", 0.0, 0.0, 0)];
    assert_eq!(
        nearest(&dots, (20.0, 10.0), 1.0, 1.0, 1.0, 0.0, 0.0, 24.0),
        Some(0)
    );
    assert_eq!(
        nearest(&dots, (20.0, 15.0), 1.0, 1.0, 1.0, 0.0, 0.0, 24.0),
        None
    );
    let index = DotIndex::new(&dots);
    assert_eq!(
        index.nearest(&dots, (20.0, 10.0), 1.0, 1.0, 1.0, 0.0, 0.0, 24.0),
        Some(0)
    );
    assert_eq!(
        index.nearest(&dots, (20.0, 15.0), 1.0, 1.0, 1.0, 0.0, 0.0, 24.0),
        None
    );
}

#[test]
fn nearest_returns_null_when_every_dot_is_out_of_reach() {
    let dots = vec![dot_at("far", 0.9, 0.9, 0)];
    assert_eq!(
        nearest(&dots, (0.0, 0.0), 1000.0, 1000.0, 1.0, 0.0, 0.0, 24.0),
        None
    );
}

#[test]
fn nearest_returns_null_for_an_empty_dot_list() {
    assert_eq!(
        nearest(&[], (100.0, 100.0), 1000.0, 1000.0, 1.0, 0.0, 0.0, 24.0),
        None
    );
    assert_eq!(
        DotIndex::new(&[]).nearest(&[], (100.0, 100.0), 1000.0, 1000.0, 1.0, 0.0, 0.0, 24.0),
        None
    );
}

/// The phone's region actions are its accessibility actions; here they are the region list
/// and Tab's walk.
#[test]
fn region_accessibility_actions_expose_named_real_regions_and_update_selection() {
    let l = LibraryListening {
        track_count: 2,
        never_played: 2,
        regions: vec![
            rl(0, 1, 1, 0, 0.0),
            rl(2, 1, 1, 0, 0.0),
            rl(2, 1, 1, 0, 0.0),
            rl(3, 1, 1, 0, 0.0),
            rl(-1, 1, 1, 0, 0.0),
        ],
        ..empty_listening()
    };
    let n = names(&["Rock", "", "Ambient", ""]);
    assert_eq!(region_choices(&l, &n), vec![0, 2]);
}

#[test]
fn largest_region_centroids_ignores_a_straggler_that_would_drag_a_mean_off_the_region() {
    let dots = vec![
        dot_at("a1", 0.0, 0.0, 0),
        dot_at("a2", 0.0, 0.0, 0),
        dot_at("a3", 0.0, 0.0, 0),
        dot_at("a4", 1.0, 1.0, 0),
    ];
    assert_eq!(largest_region_centroids(&dots, 5), vec![(0, [0.0, 0.0])]);
}

#[test]
fn an_unclaimed_dot_selects_the_region_it_is_nearest_to_on_the_map() {
    let d = dot_at("loose", 0.1, 0.9, NO_REGION);
    let centroids = [(0, [0.0, 0.0]), (1, [0.2, 0.95]), (2, [1.0, 1.0])];
    assert_eq!(nearest_region_to(&d, &centroids), Some(1));
}

#[test]
fn an_unclaimed_dot_with_no_regions_to_point_at_selects_nothing() {
    assert_eq!(
        nearest_region_to(&dot_at("loose", 0.5, 0.5, NO_REGION), &[]),
        None
    );
}

#[test]
fn largest_region_centroids_orders_by_region_size_and_truncates_to_the_limit() {
    let dots = vec![
        dot_at("a1", 0.5, 0.5, 0),
        dot_at("a2", 0.5, 0.5, 0),
        dot_at("a3", 0.5, 0.5, 0),
        dot_at("b1", 0.5, 0.5, 1),
        dot_at("c1", 0.5, 0.5, 2),
        dot_at("c2", 0.5, 0.5, 2),
    ];
    let top: Vec<i32> = largest_region_centroids(&dots, 2)
        .iter()
        .map(|c| c.0)
        .collect();
    assert_eq!(top, vec![0, 2]);
}

#[test]
fn largest_region_centroids_centres_a_region_between_its_two_middle_members() {
    let dots = vec![dot_at("a1", 0.0, 0.25, 0), dot_at("a2", 1.0, 0.75, 0)];
    assert_eq!(largest_region_centroids(&dots, 5), vec![(0, [0.5, 0.5])]);
}

#[test]
fn largest_region_centroids_returns_every_region_when_the_limit_is_not_reached() {
    let dots = vec![
        dot_at("a", 0.5, 0.5, 0),
        dot_at("b", 0.5, 0.5, 1),
        dot_at("c", 0.5, 0.5, 2),
    ];
    assert_eq!(largest_region_centroids(&dots, 5).len(), 3);
}

#[test]
fn largest_region_centroids_returns_nothing_for_an_empty_page() {
    assert!(largest_region_centroids(&[], 5).is_empty());
}

#[test]
fn largest_region_centroids_ignores_dots_no_region_claimed() {
    let dots = vec![
        dot_at("u1", 0.5, 0.5, NO_REGION),
        dot_at("u2", 0.5, 0.5, NO_REGION),
        dot_at("u3", 0.5, 0.5, NO_REGION),
        dot_at("a1", 0.5, 0.5, 0),
    ];
    let labelled: Vec<i32> = largest_region_centroids(&dots, 5)
        .iter()
        .map(|c| c.0)
        .collect();
    assert_eq!(labelled, vec![0]);
}

#[test]
fn a_dot_is_claimed_only_when_a_region_took_it() {
    assert!(dot_at("a", 0.5, 0.5, 0).claimed());
    assert!(!dot_at("u", 0.5, 0.5, NO_REGION).claimed());
}

fn semantic_labels() -> HashMap<LibraryWorldSemanticTitle, String> {
    HashMap::from([(
        LibraryWorldSemanticTitle::MemeViralAudio,
        "Мемы и вирусные аудиозаписи".to_string(),
    )])
}

#[test]
fn region_display_names_numbers_every_generic_region() {
    let regions = [
        world("Discovery mix", LibraryWorldNameSource::Generic),
        world("Rock", LibraryWorldNameSource::Genre),
        world("Discovery mix", LibraryWorldNameSource::Generic),
        world("Discovery mix", LibraryWorldNameSource::Generic),
    ];
    assert_eq!(
        region_display_names(&regions, "Микс открытий", &semantic_labels()),
        names(&[
            "Микс открытий 1",
            "Rock",
            "Микс открытий 2",
            "Микс открытий 3"
        ])
    );
}

#[test]
fn repeated_genre_names_ignore_case_and_whitespace_and_keep_distinct_accessible_actions() {
    let n = region_display_names(
        &[
            world(" Rock ", LibraryWorldNameSource::Genre),
            world("rock", LibraryWorldNameSource::Genre),
        ],
        "Discovery mix",
        &HashMap::new(),
    );
    assert_eq!(n, names(&["Rock 1", "rock 2"]));
    let l = LibraryListening {
        regions: vec![rl(0, 1, 1, 0, 0.0), rl(1, 1, 1, 0, 0.0)],
        ..empty_listening()
    };
    assert_eq!(region_choices(&l, &n), vec![0, 1]);
}

#[test]
fn repeated_decade_names_are_numbered_without_changing_their_evidence_claim() {
    let n = region_display_names(
        &[
            world("2020s", LibraryWorldNameSource::Decade),
            world("2020s", LibraryWorldNameSource::Decade),
        ],
        "Discovery mix",
        &HashMap::new(),
    );
    assert_eq!(n, names(&["2020s 1", "2020s 2"]));
}

#[test]
fn generated_region_ordinals_do_not_collide_with_literal_numbered_names() {
    let n = region_display_names(
        &[
            world("Rock", LibraryWorldNameSource::Genre),
            world("Rock", LibraryWorldNameSource::Genre),
            world("Rock 1", LibraryWorldNameSource::Artist),
        ],
        "Discovery mix",
        &HashMap::new(),
    );
    assert_eq!(n, names(&["Rock 2", "Rock 3", "Rock 1"]));
}

#[test]
fn region_display_names_leaves_a_lone_generic_region_unnumbered() {
    let n = region_display_names(
        &[
            world("Rock", LibraryWorldNameSource::Genre),
            world("Discovery mix", LibraryWorldNameSource::Generic),
        ],
        "Микс открытий",
        &semantic_labels(),
    );
    assert_eq!(n, names(&["Rock", "Микс открытий"]));
}

#[test]
fn region_display_names_localizes_a_semantic_region() {
    let w = world("Meme & Viral Audio", LibraryWorldNameSource::Semantic)
        .with_semantic_title(LibraryWorldSemanticTitle::MemeViralAudio);
    assert_eq!(
        region_display_names(&[w], "Микс открытий", &semantic_labels()),
        names(&["Мемы и вирусные аудиозаписи"])
    );
}

#[test]
fn region_display_names_passes_through_names_it_cannot_improve_on() {
    let regions = [
        world("Ke$ha • Mix", LibraryWorldNameSource::Artist),
        world("Spoken Audio", LibraryWorldNameSource::Semantic)
            .with_semantic_title(LibraryWorldSemanticTitle::SpokenAudio),
    ];
    assert_eq!(
        region_display_names(&regions, "Микс открытий", &semantic_labels()),
        names(&["Ke$ha • Mix", "Spoken Audio"])
    );
}

fn top_left(centre: [f32; 2], w: f32, h: f32, f: Frame, margin: f32) -> (f32, f32) {
    label_top_left(centre, w, h, &f, margin)
}

#[test]
fn label_top_left_keeps_a_label_at_the_right_edge_fully_inside_the_canvas() {
    let tl = top_left(
        [1.0, 0.5],
        200.0,
        40.0,
        Frame::plot(800.0, 600.0, 1.0, 0.0, 0.0),
        0.0,
    );
    assert_eq!(tl, (600.0, 280.0));
    assert!(tl.0 + 200.0 <= 800.0);
}

#[test]
fn label_top_left_holds_a_clamped_label_clear_of_the_edge_by_the_margin() {
    let tl = top_left(
        [1.0, 0.5],
        200.0,
        40.0,
        Frame::plot(800.0, 600.0, 1.0, 0.0, 0.0),
        18.0,
    );
    assert_eq!(tl, (582.0, 280.0));
}

#[test]
fn label_top_left_clamps_a_label_past_the_left_and_top_edges_to_the_corner() {
    let tl = top_left(
        [0.0, 0.0],
        200.0,
        40.0,
        Frame::plot(800.0, 600.0, 1.0, 0.0, 0.0),
        0.0,
    );
    assert_eq!(tl, (0.0, 0.0));
}

#[test]
fn label_top_left_leaves_an_interior_label_centred_on_its_centroid() {
    let tl = top_left(
        [0.5, 0.5],
        200.0,
        40.0,
        Frame::plot(800.0, 600.0, 1.0, 0.0, 0.0),
        0.0,
    );
    assert_eq!(tl, (300.0, 280.0));
}

#[test]
fn label_top_left_follows_the_zoom_and_pan_transform() {
    let f = Frame::plot(800.0, 600.0, 2.0, -400.0, -200.0);
    let (cx, cy) = f.point(0.5, 0.5);
    assert_eq!(
        top_left([0.5, 0.5], 100.0, 20.0, f, 0.0),
        (cx - 50.0, cy - 10.0)
    );
}

#[test]
fn label_top_left_pins_a_label_wider_than_the_canvas_to_the_leading_edge() {
    let tl = top_left(
        [0.5, 0.5],
        200.0,
        40.0,
        Frame::plot(100.0, 600.0, 1.0, 0.0, 0.0),
        12.0,
    );
    assert_eq!(tl, (12.0, 280.0));
}

#[test]
fn visible_label_top_left_omits_offscreen_centroids_instead_of_piling_them_at_an_edge() {
    let f = Frame::plot(800.0, 600.0, 2.0, -800.0, -600.0);
    for c in [[0.1, 0.1], [0.2, 0.2]] {
        assert_eq!(label_top_left(c, 100.0, 20.0, &f, 0.0), (0.0, 0.0));
        assert_eq!(visible_label_top_left(c, 100.0, 20.0, &f, 0.0), None);
    }
}

#[test]
fn visible_label_top_left_still_clamps_a_visible_edge_centroid_into_the_viewport() {
    let f = Frame::plot(800.0, 600.0, 1.0, 0.0, 0.0);
    assert_eq!(
        visible_label_top_left([1.0, 0.5], 200.0, 40.0, &f, 0.0),
        Some((600.0, 280.0))
    );
}

#[test]
fn macro_label_tree_groups_nearby_regions_in_the_same_family_and_keeps_distant_pockets_separate() {
    let rock1 = LibraryWorld::new(
        "Rock • Hard Rock",
        (1..=20).map(|i| tg(format!("h{i}"), "Hard Rock")).collect(),
    );
    let rock2 = LibraryWorld::new(
        "Rock • Pop Rock",
        (1..=12).map(|i| tg(format!("p{i}"), "Pop Rock")).collect(),
    );
    let far = LibraryWorld::new(
        "Rock • Russian Rock",
        (1..=16)
            .map(|i| tg(format!("r{i}"), "Russian Rock"))
            .collect(),
    );
    let centroids = [(0, [0.20, 0.70]), (1, [0.32, 0.76]), (2, [0.35, 0.12])];
    let macros = build_macro_labels(&[rock1, rock2, far], &centroids);
    assert_eq!(macros.len(), 1);
    let m = &macros[0];
    assert_eq!(m.name, "Rock");
    assert_eq!(m.child_regions, vec![0, 1]);
    assert_eq!(m.primary_region, 0);
    assert!((1.65..=2.65).contains(&m.split_zoom));
}

#[test]
fn zoom_swaps_general_macro_labels_out_as_fine_child_labels_become_visible() {
    let anchors = [
        LabelAnchor {
            label_id: -1,
            max_zoom: 2.0,
            ..LabelAnchor::new(0, [0.30, 0.50], 80.0, 30.0)
        },
        LabelAnchor {
            label_id: 0,
            min_zoom: 2.0,
            ..LabelAnchor::new(0, [0.25, 0.50], 120.0, 30.0)
        },
        LabelAnchor {
            label_id: 1,
            min_zoom: 2.0,
            ..LabelAnchor::new(1, [0.35, 0.50], 120.0, 30.0)
        },
    ];
    let ids = |l: Vec<LabelPlacement>| l.iter().map(|p| p.label_id).collect::<Vec<_>>();
    assert_eq!(ids(place(&anchors, 1.0, 0.0, 0.0)), vec![-1]);
    assert_eq!(ids(place(&anchors, 2.5, -400.0, -450.0)), vec![0, 1]);
}

#[test]
fn standalone_small_and_generic_regions_wait_for_closer_zoom() {
    let generic = LibraryWorld::new(
        "Discovery mix",
        (0..30).map(|i| track(&format!("g{i}"))).collect(),
    )
    .with_source(LibraryWorldNameSource::Generic);
    let tiny = LibraryWorld::new("Blues", (0..10).map(|i| track(&format!("b{i}"))).collect());
    let island = LibraryWorld::new("Vsauce", (0..60).map(|i| track(&format!("v{i}"))).collect())
        .with_source(LibraryWorldNameSource::Playlist);
    assert!(standalone_min_zoom(Some(&generic)) > 1.5);
    assert!(standalone_min_zoom(Some(&tiny)) > 1.5);
    assert_eq!(standalone_min_zoom(Some(&island)), 1.0);
}

#[test]
fn distant_macro_groups_of_the_same_family_keep_distinct_overview_labels() {
    let top1 = LibraryWorld::new(
        "Pop • Russian Pop",
        (1..=30)
            .map(|i| tg(format!("rp{i}"), "Russian Pop"))
            .collect(),
    );
    let top2 = LibraryWorld::new(
        "Pop • Synth-pop",
        (1..=20)
            .map(|i| tg(format!("sp{i}"), "Synth-pop; Pop"))
            .collect(),
    );
    let low1 = LibraryWorld::new(
        "Pop / Disco",
        (1..=16)
            .map(|i| tg(format!("dp{i}"), "Pop"))
            .chain((17..=24).map(|i| tg(format!("dp{i}"), "Pop; Disco")))
            .collect(),
    )
    .with_source(LibraryWorldNameSource::GenreBlend);
    let low2 = LibraryWorld::new(
        "Pop • Dance-Pop",
        (1..=16)
            .map(|i| tg(format!("dp2{i}"), "Dance-Pop; Pop"))
            .collect(),
    );
    let centroids = [
        (0, [0.24, 0.20]),
        (1, [0.16, 0.18]),
        (2, [0.10, 0.76]),
        (3, [0.18, 0.72]),
    ];
    let macros = build_macro_labels(&[top1, top2, low1, low2], &centroids);
    assert_eq!(macros.len(), 2);
    let distinct: std::collections::HashSet<_> = macros.iter().map(|m| m.name.clone()).collect();
    assert_eq!(distinct.len(), 2);
    assert_eq!(macros[0].name, "Pop");
}

#[test]
fn selected_child_region_displays_its_own_fine_label_at_overview_zoom_instead_of_parent_macro_pill()
{
    let regions = vec![
        LibraryWorld::new(
            "Rock • Hard Rock",
            (1..=20).map(|i| tg(format!("h{i}"), "Hard Rock")).collect(),
        ),
        LibraryWorld::new(
            "Rock • Punk Rock",
            (1..=12).map(|i| tg(format!("p{i}"), "Punk Rock")).collect(),
        ),
        LibraryWorld::new(
            "Pop • Synth-pop",
            (1..=18)
                .map(|i| tg(format!("s{i}"), "Synth-pop; Pop"))
                .collect(),
        ),
        LibraryWorld::new(
            "Pop • Dance-Pop",
            (1..=14)
                .map(|i| tg(format!("d{i}"), "Dance-Pop; Pop"))
                .collect(),
        ),
    ];
    let centroids = [
        (0, [0.20, 0.25]),
        (1, [0.28, 0.27]),
        (2, [0.75, 0.72]),
        (3, [0.82, 0.74]),
    ];
    let macros = build_macro_labels(&regions, &centroids);
    let size = |_: i32| Some((90.0, 24.0));
    let anchors = build_label_anchors(
        &centroids,
        &size,
        &macros,
        &|_| Some((90.0, 24.0)),
        1,
        &regions,
        10.0,
        4.0,
    );
    let overview = place(&anchors, 1.0, 0.0, 0.0);
    assert!(
        overview.iter().any(|l| l.label_id == 1 && l.region == 1),
        "{overview:?}"
    );
    assert!(
        overview.iter().any(|l| l.label_id < 0 && l.region == 2),
        "{overview:?}"
    );
    assert!(
        !overview.iter().any(|l| l.label_id < 0 && l.region == 0),
        "{overview:?}"
    );
}

#[test]
fn macro_family_labels_preserve_punctuation_casing_for_non_alias_genres() {
    let r1 = LibraryWorld::new(
        "R&B • Neo Soul",
        (1..=16)
            .map(|i| tg(format!("r1_{i}"), "R&B; Neo Soul"))
            .collect(),
    );
    let r2 = LibraryWorld::new(
        "R&B • Contemporary",
        (1..=12).map(|i| tg(format!("r2_{i}"), "R&B")).collect(),
    );
    let macros = build_macro_labels(&[r1, r2], &[(0, [0.3, 0.3]), (1, [0.38, 0.34])]);
    assert_eq!(
        macros.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        vec!["R&B"]
    );
}

// ----- MapLensesTest -----

fn moved(x: f32, y: f32) -> MapDot {
    dot_at("t", x, y, 0)
}

#[test]
fn spatial_index_includes_every_overview_dot_in_original_paint_order() {
    let dots = vec![
        moved(0.9, 0.9),
        moved(0.1, 0.1),
        moved(0.5, 0.5),
        moved(1.0, 0.0),
    ];
    let index = DotIndex::new(&dots);
    assert_eq!(
        &*index.visible_indices(800.0, 600.0, 1.0, 0.0, 0.0, 10.0),
        &[0, 1, 2, 3]
    );
}

#[test]
fn spatial_index_preserves_arbitrary_paint_order_after_collecting_separate_cells() {
    let dots = vec![
        moved(0.54, 0.55),
        moved(0.45, 0.45),
        moved(0.9, 0.9),
        moved(0.46, 0.56),
        moved(0.53, 0.48),
    ];
    let visible = DotIndex::new(&dots).visible_indices(800.0, 600.0, 6.0, -2000.0, -1500.0, 10.0);
    assert_eq!(&*visible, &[0, 1, 3, 4]);
}

#[test]
fn spatial_index_includes_circle_fringes_crossing_viewport_and_cell_edges_at_every_zoom() {
    let dots: Vec<MapDot> = (0..4000)
        .map(|i| {
            moved(
                (i % 100) as f32 / 100.0 + 0.005,
                ((i / 100) as f32 + 0.5) / 40.0,
            )
        })
        .collect();
    let index = DotIndex::new(&dots);
    for zoom in [1.0f32, 1.7, 3.0, 6.0] {
        for fraction in [0.0f32, 0.37, 1.0] {
            for radius in [3.0f32, 24.0, 95.0] {
                let pan_x = 800.0 * (1.0 - zoom) * fraction;
                let pan_y = 600.0 * (1.0 - zoom) * fraction;
                let candidates: std::collections::HashSet<u32> = index
                    .visible_indices(800.0, 600.0, zoom, pan_x, pan_y, radius)
                    .iter()
                    .copied()
                    .collect();
                for (i, d) in dots.iter().enumerate() {
                    let x = d.x * 800.0 * zoom + pan_x;
                    let y = d.y * 600.0 * zoom + pan_y;
                    let visible = x + radius >= 0.0
                        && x - radius <= 800.0
                        && y + radius >= 0.0
                        && y - radius <= 600.0;
                    if visible {
                        assert!(
                            candidates.contains(&(i as u32)),
                            "omitted dot {i} at zoom {zoom} / radius {radius}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn spatial_index_reuses_candidate_arrays_while_pan_stays_within_the_same_cells() {
    let dots: Vec<MapDot> = (0..1000)
        .map(|i| {
            moved(
                ((i % 100) as f32 + 0.5) / 100.0,
                ((i / 100) as f32 + 0.5) / 10.0,
            )
        })
        .collect();
    let index = DotIndex::new(&dots);
    let first = index.visible_indices(800.0, 600.0, 6.0, -2000.0, -1500.0, 8.0);
    let nearby = index.visible_indices(800.0, 600.0, 6.0, -2001.0, -1501.0, 8.0);
    assert!(Arc::ptr_eq(&first, &nearby));
}

#[test]
fn zoomed_synthetic_maps_examine_under_one_tenth_of_dots_without_changing_draw_coverage() {
    for count in [1000usize, 4000] {
        let rows = count / 100;
        let dots: Vec<MapDot> = (0..count)
            .map(|i| {
                moved(
                    ((i % 100) as f32 + 0.5) / 100.0,
                    ((i / 100) as f32 + 0.5) / rows as f32,
                )
            })
            .collect();
        let candidates =
            DotIndex::new(&dots).visible_indices(800.0, 600.0, 6.0, -2000.0, -1500.0, 8.0);
        assert!(candidates.len() < count / 10);
        assert!(!candidates.is_empty());
    }
}

#[test]
fn empty_or_unmeasured_maps_have_no_spatial_candidates() {
    assert!(DotIndex::new(&[])
        .visible_indices(800.0, 600.0, 1.0, 0.0, 0.0, 8.0)
        .is_empty());
    assert!(DotIndex::new(&[dot("t")])
        .visible_indices(0.0, 0.0, 1.0, 0.0, 0.0, 8.0)
        .is_empty());
}

#[test]
fn worlds_lens_accents_only_the_selected_region() {
    assert_eq!(ink(MapLens::Worlds, &ldot(2, 0, 0.0), 2, 9), MapInk::Accent);
    assert_eq!(
        ink(MapLens::Worlds, &ldot(3, 0, 0.0), 2, 9),
        MapInk::Neutral
    );
}

#[test]
fn plays_lens_leaves_unplayed_tracks_neutral_and_ramps_the_rest() {
    assert_eq!(
        ink(MapLens::Plays, &ldot(0, 0, 0.0), 0, 40),
        MapInk::Neutral
    );
    let mut region_of = LinkedMap::new();
    let mut stats = LinkedMap::new();
    for i in 0..60 {
        region_of.insert(HistoryId::new(format!("t{i}")), 0);
        stats.insert(
            HistoryId::new(format!("t{i}")),
            TrackStats {
                listens: 0,
                ..TrackStats::new(2, 0, 2, 0, 0)
            },
        );
    }
    let all_skipped = summarize(&region_of, &stats);
    assert!(!available_lenses(&all_skipped, 50).contains(&MapLens::Plays));
    let skipped_through = MapDot {
        listens: 0,
        ..ldot(0, 10, 0.0)
    };
    assert_eq!(
        ink(MapLens::Plays, &skipped_through, 0, 40),
        MapInk::Neutral
    );
    assert_eq!(
        ink(MapLens::NeverPlayed, &skipped_through, 0, 40),
        MapInk::Neutral
    );
    let top = ink(MapLens::Plays, &ldot(0, 40, 0.0), 0, 40);
    let low = ink(MapLens::Plays, &ldot(0, 1, 0.0), 0, 40);
    assert_eq!(top, MapInk::Ramp(RAMP_STEPS - 1));
    assert!(matches!(low, MapInk::Ramp(s) if s < RAMP_STEPS - 1));
}

#[test]
fn never_played_lens_marks_unplayed_tracks_with_colour_and_size() {
    assert_eq!(
        ink(MapLens::NeverPlayed, &ldot(0, 0, 0.0), 0, 9),
        MapInk::Accent
    );
    assert_eq!(
        ink(MapLens::NeverPlayed, &ldot(0, 4, 0.0), 0, 9),
        MapInk::Neutral
    );
    assert!(
        radius(MapLens::NeverPlayed, &ldot(0, 0, 0.0), 0)
            > radius(MapLens::NeverPlayed, &ldot(0, 4, 0.0), 0)
    );
}

#[test]
fn no_lens_paints_a_track_no_region_claimed() {
    let unclaimed = ldot(NO_REGION, 0, 0.0);
    let played = ldot(NO_REGION, 40, 1.0);
    for l in MapLens::ALL {
        assert_eq!(ink(l, &unclaimed, 0, 40), MapInk::Neutral, "{l:?}");
        assert_eq!(ink(l, &played, 0, 40), MapInk::Neutral, "{l:?}");
        assert!(radius(l, &unclaimed, 0) < radius(MapLens::NeverPlayed, &ldot(0, 0, 0.0), 0));
    }
}

#[test]
fn worlds_lens_grows_the_selected_region_dot_and_shrinks_the_rest() {
    assert!(
        radius(MapLens::Worlds, &ldot(2, 0, 0.0), 2) > radius(MapLens::Worlds, &ldot(3, 0, 0.0), 2)
    );
}

#[test]
fn plays_and_skips_lenses_share_a_positive_base_radius() {
    let p = radius(MapLens::Plays, &ldot(0, 5, 0.0), 0);
    assert!(p > 0.0);
    assert_eq!(p, radius(MapLens::Skips, &ldot(0, 5, 0.0), 0));
}

#[test]
fn skips_lens_uses_the_warm_ramp_and_skips_unplayed_tracks() {
    assert_eq!(ink(MapLens::Skips, &ldot(0, 0, 0.0), 0, 9), MapInk::Neutral);
    assert_eq!(
        ink(MapLens::Skips, &ldot(0, 5, 1.0), 0, 9),
        MapInk::WarmRamp(RAMP_STEPS - 1)
    );
}

#[test]
fn comparative_lenses_wait_for_enough_history_while_unplayed_is_already_actionable() {
    let thin = listening(300, 298, 1, vec![rl(0, 300, 298, 4, 0.0)], Some(0), None, 3);
    assert_eq!(
        available_lenses(&thin, MIN_EVENTS_FOR_STATS),
        vec![MapLens::Worlds, MapLens::NeverPlayed]
    );
    let rich = LibraryListening {
        never_played: 150,
        regions: vec![rl(0, 300, 150, 900, 0.2)],
        darkest_region: Some(0),
        skippiest_region: Some(0),
        ..thin
    };
    assert_eq!(
        available_lenses(&rich, MIN_EVENTS_FOR_STATS),
        MapLens::ALL.to_vec()
    );
}

#[test]
fn available_lenses_omit_skips_when_no_region_clears_the_skippiest_threshold() {
    let l = listening(
        873,
        828,
        20,
        vec![rl(0, 873, 828, 60, 0.1)],
        Some(0),
        None,
        5,
    );
    assert_eq!(
        available_lenses(&l, MIN_EVENTS_FOR_STATS),
        vec![MapLens::Worlds, MapLens::Plays, MapLens::NeverPlayed]
    );
}

#[test]
fn small_regions_offer_the_unplayed_filter_even_without_a_darkest_region() {
    let l = listening(
        16,
        8,
        3,
        (0..4).map(|i| rl(i, 4, 2, 100, 0.1)).collect(),
        None,
        None,
        50,
    );
    assert_eq!(
        available_lenses(&l, MIN_EVENTS_FOR_STATS),
        vec![MapLens::Worlds, MapLens::Plays, MapLens::NeverPlayed]
    );
}

#[test]
fn a_first_recorded_play_makes_unplayed_tracks_actionable_in_small_regions() {
    let l = listening(4, 3, 1, vec![rl(0, 4, 3, 1, 0.0)], None, None, 1);
    assert_eq!(
        available_lenses(&l, MIN_EVENTS_FOR_STATS),
        vec![MapLens::Worlds, MapLens::NeverPlayed]
    );
}

#[test]
fn unplayed_lens_stays_hidden_when_no_listening_has_been_recorded() {
    let l = listening(4, 4, 0, vec![rl(0, 4, 4, 0, 0.0)], None, None, 0);
    assert_eq!(
        available_lenses(&l, MIN_EVENTS_FOR_STATS),
        vec![MapLens::Worlds]
    );
}

#[test]
fn unplayed_lens_stays_hidden_when_every_mapped_track_has_been_played() {
    let l = listening(4, 0, 2, vec![rl(0, 4, 0, 100, 0.0)], None, None, 25);
    assert_eq!(
        available_lenses(&l, MIN_EVENTS_FOR_STATS),
        vec![MapLens::Worlds, MapLens::Plays]
    );
}

#[test]
fn skips_lens_ramp_step_never_leaves_its_range_and_separates_the_middle_from_the_ends() {
    assert_eq!(
        ink(MapLens::Skips, &ldot(0, 1, 0.0), 0, 9),
        MapInk::WarmRamp(0)
    );
    assert!(matches!(
        ink(MapLens::Skips, &ldot(0, 1, 0.5), 0, 9),
        MapInk::WarmRamp(s) if (1..RAMP_STEPS - 1).contains(&s)
    ));
    assert_eq!(
        ink(MapLens::Skips, &ldot(0, 1, 1.0), 0, 9),
        MapInk::WarmRamp(RAMP_STEPS - 1)
    );
    let mut previous = 0;
    for i in 0..=20 {
        let MapInk::WarmRamp(s) = ink(MapLens::Skips, &ldot(0, 1, i as f32 / 20.0), 0, 9) else {
            panic!("not the warm ramp");
        };
        assert!(s < RAMP_STEPS && s >= previous);
        previous = s;
    }
}

#[test]
fn plays_lens_ramp_step_never_decreases_as_plays_increase() {
    let mut previous = 0;
    for plays in 1..=40 {
        let MapInk::Ramp(s) = ink(MapLens::Plays, &ldot(0, plays, 0.0), 0, 40) else {
            panic!("not the ramp");
        };
        assert!(s < RAMP_STEPS && s >= previous);
        previous = s;
    }
}

#[test]
fn plays_lens_clamps_a_play_count_above_max_plays_instead_of_throwing() {
    assert_eq!(
        ink(MapLens::Plays, &ldot(0, 100, 0.0), 0, 10),
        MapInk::Ramp(RAMP_STEPS - 1)
    );
}

#[test]
fn available_lenses_respects_the_exact_min_events_boundary() {
    let below = listening(10, 5, 1, vec![rl(0, 10, 5, 9, 0.0)], None, None, 9);
    let at = LibraryListening {
        regions: vec![rl(0, 10, 5, 10, 0.0)],
        darkest_region: Some(0),
        skippiest_region: Some(0),
        ..below.clone()
    };
    assert_eq!(
        available_lenses(&below, 10),
        vec![MapLens::Worlds, MapLens::NeverPlayed]
    );
    assert_eq!(available_lenses(&at, 10), MapLens::ALL.to_vec());
}

#[test]
fn legend_names_the_right_key_for_every_lens() {
    assert_eq!(legend(MapLens::Worlds), MapLegend::RegionSelection);
    assert_eq!(legend(MapLens::Plays), MapLegend::PlayRamp);
    assert_eq!(legend(MapLens::NeverPlayed), MapLegend::NeverPlayedKey);
    assert_eq!(legend(MapLens::Skips), MapLegend::SkipRamp);
}

#[test]
fn a_show_on_the_map_request_is_acted_on_once() {
    assert!(map_focus_pending(1, 0));
    assert!(!map_focus_pending(1, 1));
    assert!(map_focus_pending(2, 1));
    assert!(!map_focus_pending(0, 0));
}

// ----- MapInteractionTest -----

#[test]
fn landscape_phones_use_separate_controls_but_narrow_windows_still_scroll() {
    assert!(uses_side_panel(840.0, 230.0));
    assert!(uses_side_panel(760.0, 240.0));
    assert!(uses_side_panel(640.0, 180.0));
    assert!(uses_side_panel(1024.0, 600.0));
    assert!(!uses_side_panel(390.0, 650.0));
    assert!(!uses_side_panel(600.0, 220.0));
    assert!(!uses_side_panel(800.0, 950.0));
    assert!(720.0 - side_panel_width(720.0, 2.0) >= 320.0);
}

#[test]
fn portrait_plot_remains_usable_from_small_phones_to_large_tablets() {
    assert_eq!(portrait_plot_height(280.0), 260.0);
    assert!((340.0..=360.0).contains(&portrait_plot_height(390.0)));
    assert_eq!(portrait_plot_height(1000.0), 500.0);
}

#[test]
fn normalized_pan_preserves_map_position_when_rotated_at_any_zoom() {
    for zoom in [1.0f32, 2.0, 6.0] {
        let nx = (1.0 - zoom) * 0.3;
        let ny = (1.0 - zoom) * 0.6;
        for (w, h) in [(360.0f32, 350.0f32), (480.0, 220.0), (720.0, 500.0)] {
            let current = MapViewport {
                zoom,
                pan_x: nx * w,
                pan_y: ny * h,
            };
            let t = transform_map_viewport(current, (0.0, 0.0), (0.0, 0.0), 1.0, w, h);
            assert!(approx(t.pan_x / w, nx, 0.00001));
            assert!(approx(t.pan_y / h, ny, 0.00001));
        }
    }
}

// ----- MapIndexingHelpTest -----

fn status(state: State, done: usize, total: usize) -> Status {
    Status {
        state,
        done,
        total,
        eta_minutes: None,
        slower: None,
        failures: Vec::new(),
    }
}

#[test]
fn a_running_analysis_shows_how_far_it_has_got() {
    let running = status(State::Running, 1, 3);
    assert_eq!(
        indexing_help(&running),
        IndexingHelp::Progress {
            done: 1,
            total: 3,
            eta_minutes: None
        }
    );
    let timed = Status {
        eta_minutes: Some(12),
        ..running
    };
    assert_eq!(
        indexing_help(&timed),
        IndexingHelp::Progress {
            done: 1,
            total: 3,
            eta_minutes: Some(12)
        }
    );
    // Not counted yet (reconciling the library): no "0 of N" first.
    assert_eq!(
        indexing_help(&status(State::Syncing, 0, 3)),
        IndexingHelp::Waiting
    );
}

#[test]
fn a_pass_that_stopped_before_the_metadata_phase_offers_a_retry() {
    assert_eq!(
        indexing_help(&status(State::Stopped(StopReason::Models), 0, 3)),
        IndexingHelp::Stopped(crate::strings::analysis_stopped_models(), true)
    );
    // Another program is on the disk: only a restart helps, and the words say so.
    assert_eq!(
        indexing_help(&status(State::Stopped(StopReason::Updated), 0, 3)),
        IndexingHelp::Stopped(crate::strings::analysis_stopped_updated(), false)
    );
}

#[test]
fn a_failed_engine_offers_a_retry_whatever_the_pass_says() {
    assert!(matches!(
        indexing_help(&status(State::NoModels, 2, 3)),
        IndexingHelp::Stopped(_, false)
    ));
}

#[test]
fn starting_up_or_past_the_metadata_phase_is_ordinary_waiting() {
    assert_eq!(
        indexing_help(&status(State::WaitingForLibrary, 0, 0)),
        IndexingHelp::Waiting
    );
    assert_eq!(
        indexing_help(&status(State::Loading, 0, 3)),
        IndexingHelp::Waiting
    );
    assert_eq!(
        indexing_help(&status(State::Done, 3, 3)),
        IndexingHelp::Waiting
    );
    // Desktop: the listener's pause, with the count (the phone's `Paused`).
    assert_eq!(
        indexing_help(&status(State::Paused, 1, 3)),
        IndexingHelp::Paused { done: 1, total: 3 }
    );
}

// ----- MapPageCacheTest (the page parts) -----

fn layout(ids: &[&str]) -> MapLayout {
    MapLayout {
        ids: ids.iter().map(|s| s.to_string()).collect(),
        xy: ids.iter().map(|_| [0.2, 0.4]).collect(),
        source: lj_map::kt::library_vector_fusion::LibraryVectorSource::AudioAndMetadata,
    }
}

fn plays(n: i32) -> LinkedMap<HistoryId, TrackStats> {
    let mut m = LinkedMap::new();
    m.insert(HistoryId::new("a"), TrackStats::new(n, 0, 0, 0, 0));
    m
}

fn two_worlds() -> Arc<[LibraryWorld]> {
    Arc::from(vec![
        LibraryWorld::new("A", vec![track("a")]),
        LibraryWorld::new("B", vec![track("b")]),
    ])
}

#[test]
fn history_updates_and_clearing_change_facts_without_loading_or_computing_geometry() {
    let g = Arc::new(geometry(
        &layout(&["a", "b"]),
        &two_worlds(),
        "Discovery mix",
        &HashMap::new(),
    ));
    let first = model(g.clone(), &plays(7));
    let second = model(g.clone(), &plays(8));
    assert_eq!(second.dots[second.dot_of("a").unwrap()].plays, 8);
    let xy = |m: &MapModel| m.dots.iter().map(|d| (d.x, d.y)).collect::<Vec<_>>();
    assert_eq!(xy(&first), xy(&second));
    let cleared = model(g, &LinkedMap::new());
    assert_eq!(cleared.listening.never_played, 2);
    assert_eq!(cleared.listening.max_plays, 0);
}

#[test]
fn new_labels_and_region_membership_invalidate_only_the_presentation() {
    let l = layout(&["a", "b"]);
    let regrouped: Arc<[LibraryWorld]> = Arc::from(vec![
        LibraryWorld::new("Б", vec![track("b")]),
        LibraryWorld::new("А", vec![track("a")]),
    ]);
    let page = model(
        Arc::new(geometry(&l, &regrouped, "Discovery mix", &HashMap::new())),
        &plays(4),
    );
    assert_eq!(page.names(), &names(&["Б", "А"])[..]);
    assert_eq!(page.dots[page.dot_of("a").unwrap()].region, 1);
    assert_eq!(page.region(1).unwrap().plays, 4);
}

/// A region named by what it holds has the window's word for it on the page, not the engine's.
#[test]
fn the_page_names_a_semantic_region_in_the_windows_language() {
    let worlds: Arc<[LibraryWorld]> = Arc::from(vec![
        LibraryWorld::new("Meme & Viral Audio", vec![track("a")])
            .with_source(LibraryWorldNameSource::Semantic)
            .with_semantic_title(LibraryWorldSemanticTitle::MemeViralAudio),
        LibraryWorld::new("Discovery mix", vec![track("b")])
            .with_source(LibraryWorldNameSource::Generic),
    ]);
    let page = geometry(
        &layout(&["a", "b"]),
        &worlds,
        "Микс открытий",
        &semantic_labels(),
    );
    assert_eq!(
        page.names,
        names(&["Мемы и вирусные аудиозаписи", "Микс открытий"])
    );
}

#[test]
fn unclaimed_dots_and_regions_without_dots_retain_their_identities() {
    let worlds: Arc<[LibraryWorld]> = Arc::from(vec![
        LibraryWorld::new("A", vec![track("a")]),
        LibraryWorld::new("B", vec![track("not drawable")]),
    ]);
    let page = model(
        Arc::new(geometry(
            &layout(&["a", "b"]),
            &worlds,
            "Discovery mix",
            &HashMap::new(),
        )),
        &plays(1),
    );
    assert_eq!(page.dots[page.dot_of("b").unwrap()].region, NO_REGION);
    let regions: Vec<i32> = page.listening.regions.iter().map(|r| r.region).collect();
    assert_eq!(regions, vec![0, 1]);
}

#[test]
fn history_updates_reuse_static_map_geometry_and_region_changes_invalidate_the_page() {
    let l = layout(&["a", "b"]);
    let g = Arc::new(geometry(
        &l,
        &two_worlds(),
        "Discovery mix",
        &HashMap::new(),
    ));
    let first = model(g.clone(), &plays(3));
    let after_play = model(g.clone(), &plays(4));
    assert!(Arc::ptr_eq(&first.geometry, &after_play.geometry));
    let renamed: Arc<[LibraryWorld]> = Arc::from(vec![
        LibraryWorld::new("Indie Rock", vec![track("a")]),
        LibraryWorld::new("B", vec![track("b")]),
    ]);
    let rebuilt = model(
        Arc::new(geometry(&l, &renamed, "Discovery mix", &HashMap::new())),
        &plays(4),
    );
    assert!(!Arc::ptr_eq(&after_play.geometry, &rebuilt.geometry));
    assert_eq!(rebuilt.name(0), "Indie Rock");
}

#[test]
fn deleted_tracks_do_not_survive_in_cached_positions() {
    let page = model(
        Arc::new(geometry(
            &layout(&["a"]),
            &two_worlds(),
            "Discovery mix",
            &HashMap::new(),
        )),
        &plays(2),
    );
    assert_eq!(
        page.dots.iter().map(|d| &*d.id).collect::<Vec<_>>(),
        vec!["a"]
    );
}

// ----- the desktop's view -----

#[test]
fn a_wide_canvas_fits_the_map_without_stretching_it() {
    let p = Plot::new(1000.0, 500.0, 1.0);
    assert_eq!((p.pw, p.ph), (476.0, 476.0));
    let p = Plot::new(400.0, 800.0, 2.0);
    assert_eq!((p.pw, p.ph), (376.0, 188.0));
}

#[test]
fn zoom_keeps_the_map_point_under_the_pointer() {
    let p = Plot::new(900.0, 600.0, 1.3);
    let at = (610.0, 220.0);
    let before = p.to_map(Viewport::HOME, at.0, at.1);
    let v = p.zoom_at(Viewport::HOME, at, 2.5);
    let after = p.to_map(v, at.0, at.1);
    assert!(approx(before.0, after.0, 1e-4) && approx(before.1, after.1, 1e-4));
    assert_eq!(p.zoom_at(v, at, 100.0).zoom, MAX_ZOOM);
    assert_eq!(p.zoom_at(v, at, 0.01), Viewport::HOME);
}

#[test]
fn the_view_keeps_the_map_in_sight() {
    let p = Plot::new(900.0, 600.0, 1.0);
    // At the overview the map stays centred whatever the drag.
    assert_eq!(p.pan(Viewport::HOME, 300.0, -200.0), Viewport::HOME);
    // Zoomed in, a pan stops where the map's edge meets the canvas' room.
    let v = p.zoom_at(Viewport::HOME, (450.0, 300.0), 4.0);
    let far = p.pan(v, 1e6, 1e6);
    let (left, top) = p.to_screen(far, 0.0, 0.0);
    assert!(approx(left, MARGIN, 0.01) && approx(top, MARGIN, 0.01));
    // A map narrower than the canvas at this zoom stays centred on that axis.
    let v = p.zoom_at(Viewport::HOME, (450.0, 300.0), 1.5);
    assert_eq!(p.pan(v, 500.0, 0.0).cx, 0.5);
}

#[test]
fn a_resize_keeps_the_same_point_in_the_middle() {
    let p = Plot::new(900.0, 600.0, 1.0);
    let v = p.centred_on(Viewport::HOME, 0.3, 0.6, 3.0);
    let q = Plot::new(1200.0, 700.0, 1.0);
    let w = q.clamp(v);
    let mid = q.to_map(w, 600.0, 350.0);
    assert!(approx(mid.0, 0.3, 1e-4) && approx(mid.1, 0.6, 1e-4));
}

/// Before any listen only Worlds is available; the page shows it as a lone chip, as the phone's
/// MapTab does (no length guard on the chip row).
#[test]
fn an_empty_history_leaves_worlds_as_the_only_lens() {
    let none = listening(300, 300, 0, vec![rl(0, 300, 300, 0, 0.0)], None, None, 0);
    assert_eq!(
        available_lenses(&none, MIN_EVENTS_FOR_STATS),
        vec![MapLens::Worlds]
    );
}
