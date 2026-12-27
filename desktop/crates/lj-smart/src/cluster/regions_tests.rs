// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Ports of `RegionIdentityFlagTest.kt` and the `mapFallback*` tests of `MapTabTest.kt`
//! (`composeApp/src/commonTest/.../app`), plus checks of the refresh pipeline.

use super::*;

fn track(id: &str) -> TrackDescriptor {
    TrackDescriptor::new(id)
}

fn tid(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

// RegionIdentityFlagTest.

#[test]
fn identity_follows_the_refresh_switch() {
    assert!(region_identity_enabled(true, false));
    assert!(!region_identity_enabled(false, false));
}

#[test]
fn identity_can_be_switched_off_alone() {
    assert!(!region_identity_enabled(true, true));
}

#[test]
fn switching_identity_off_never_turns_it_on_without_the_refresh() {
    assert!(!region_identity_enabled(false, true));
}

#[test]
fn both_are_on_by_default_since_0_9_3() {
    const { assert!(MAP_REFRESH_DEFAULT) };
}

// MapTabTest: mapFallbackRegions / mapFallbackShouldApply.

#[test]
fn map_fallback_regions_covers_every_laid_out_track_in_one_region() {
    let library = vec![track("a"), track("b"), track("c")];
    let laid_out = tid(&["a", "b", "c"]);
    let regions = map_fallback_regions(&library, &laid_out);
    assert_eq!(1, regions.len());
    assert_eq!(
        laid_out,
        regions[0]
            .tracks
            .iter()
            .map(|t| t.id.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(LibraryWorldNameSource::Generic, regions[0].name_source);
}

#[test]
fn map_fallback_regions_drops_laid_out_ids_with_no_matching_track() {
    let regions = map_fallback_regions(&[track("a")], &tid(&["a", "ghost"]));
    assert_eq!(
        vec!["a"],
        regions[0]
            .tracks
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn map_fallback_regions_returns_nothing_when_there_is_no_overlap_at_all() {
    assert!(map_fallback_regions(&[track("a")], &tid(&["ghost"])).is_empty());
}

#[test]
fn map_fallback_regions_returns_nothing_for_an_empty_library() {
    assert!(map_fallback_regions(&[], &[]).is_empty());
}

#[test]
fn map_fallback_should_apply_is_false_before_discovery_has_reported_on_this_library() {
    assert!(!map_fallback_should_apply(&[], &[], &tid(&["a", "b"])));
}

#[test]
fn map_fallback_should_apply_is_false_immediately_after_a_rebuild_resets_world_library_ids() {
    assert!(!map_fallback_should_apply(&[], &[], &tid(&["a", "b", "c"])));
}

#[test]
fn map_fallback_should_apply_is_false_when_world_library_ids_names_a_different_library() {
    assert!(!map_fallback_should_apply(
        &[],
        &tid(&["a", "b"]),
        &tid(&["a", "b", "c"])
    ));
}

#[test]
fn map_fallback_should_apply_is_true_once_discovery_has_genuinely_found_nothing() {
    let loaded = tid(&["a", "b"]);
    assert!(map_fallback_should_apply(&[], &loaded, &loaded));
}

#[test]
fn map_fallback_should_apply_is_false_when_worlds_are_not_empty() {
    let loaded = tid(&["a"]);
    let worlds = map_fallback_regions(&[track("a")], &loaded);
    assert!(!map_fallback_should_apply(&worlds, &loaded, &loaded));
}

// The pipeline.

/// Two tight groups of `n` tracks on two axes of a 4-d space.
fn two_groups(n: usize) -> (Vec<TrackDescriptor>, Vec<f32>) {
    let mut library = Vec::new();
    let mut rows = Vec::new();
    for g in 0..2 {
        for i in 0..n {
            library.push(TrackDescriptor {
                genre: Some(if g == 0 { "Jazz" } else { "Rock" }.into()),
                ..TrackDescriptor::new(format!("g{g}-{i}"))
            });
            let mut v = [0.0f32; 4];
            v[g] = 1.0;
            v[2 + g] = 0.01 * i as f32;
            rows.extend(v);
        }
    }
    (library, rows)
}

fn space(library: &[TrackDescriptor], rows: &[f32]) -> LibraryVectorSpace {
    let ids: Vec<String> = library.iter().map(|t| t.id.clone()).collect();
    LibraryVectorSpace::new(ids, rows.to_vec(), 4, LibraryVectorSource::Audio, 7)
}

fn input<'a>(
    library: &'a [TrackDescriptor],
    rows: &[f32],
    semantics: &'a SemanticsById,
    previous: Option<RegionIdentitySnapshot>,
    rebuild: bool,
) -> RegionsInput<'a> {
    RegionsInput {
        library,
        space: space(library, rows),
        semantics,
        playlists: &[],
        playlist_names: None,
        albums: &[],
        include_novelty_mixes: false,
        metadata_ready: true,
        audio_ready: true,
        work_budget_bytes: i64::MAX,
        identity_enabled: true,
        previous_identity: previous,
        rebuild,
    }
}

fn rows_of(library: &[TrackDescriptor], m: &[f32]) -> LibraryVectorRows<'static> {
    let ids: Vec<String> = library.iter().map(|t| t.id.clone()).collect();
    let m = m.to_vec();
    LibraryVectorRows::new(
        ids,
        4,
        LibraryVectorSource::Audio,
        7,
        move |start, count, out: &mut [f32]| {
            out[..count * 4].copy_from_slice(&m[start * 4..(start + count) * 4]);
        },
        || true,
    )
}

#[test]
fn a_first_refresh_discovers_and_a_second_joins_with_the_same_worlds() {
    let (library, m) = two_groups(8);
    let semantics = SemanticsById::new();
    let first = refresh(
        input(&library, &m, &semantics, None, false),
        &mut || Some(rows_of(&library, &m)),
        &|| true,
    )
    .unwrap();
    assert_eq!(
        RegionsOutcome::Discovered(DiscoveryPath::AverageLinkage),
        first.outcome
    );
    assert_eq!(2, first.worlds.len());
    let kept = first.identity.expect("identity on");
    assert_eq!(0, kept.pending_count());
    // The stored bytes come back whole.
    let bytes = identity::encode(&kept);
    let back = decode_identity(&bytes, &library).expect("decodes");
    let second = refresh(
        input(&library, &m, &semantics, Some(back), false),
        &mut || Some(rows_of(&library, &m)),
        &|| true,
    )
    .unwrap();
    assert_eq!(RegionsOutcome::Joined, second.outcome);
    assert_eq!(first.worlds, second.worlds);
    assert!(!second.rebuild_wanted);
}

#[test]
fn a_new_track_joins_and_asks_for_the_rebuild_which_keeps_the_ids() {
    let (mut library, mut m) = two_groups(8);
    let semantics = SemanticsById::new();
    let first = refresh(
        input(&library, &m, &semantics, None, false),
        &mut || Some(rows_of(&library, &m)),
        &|| true,
    )
    .unwrap();
    let jazz_region = first
        .worlds
        .iter()
        .position(|w| w.tracks.iter().any(|t| t.id == "g0-0"))
        .unwrap();
    library.push(TrackDescriptor {
        genre: Some("Jazz".into()),
        ..TrackDescriptor::new("new")
    });
    m.extend([1.0, 0.0, 0.02, 0.0]);
    let joined = refresh(
        input(&library, &m, &semantics, first.identity.clone(), false),
        &mut || Some(rows_of(&library, &m)),
        &|| true,
    )
    .unwrap();
    assert_eq!(RegionsOutcome::Joined, joined.outcome);
    assert!(joined.rebuild_wanted);
    assert!(joined.worlds[jazz_region]
        .tracks
        .iter()
        .any(|t| t.id == "new"));
    let rebuilt = refresh(
        input(&library, &m, &semantics, joined.identity.clone(), true),
        &mut || Some(rows_of(&library, &m)),
        &|| true,
    )
    .unwrap();
    assert!(matches!(rebuilt.outcome, RegionsOutcome::Discovered(_)));
    assert!(!rebuilt.rebuild_wanted);
    let before: Vec<i32> = first
        .identity
        .unwrap()
        .regions
        .iter()
        .map(|r| r.id)
        .collect();
    let after: Vec<i32> = rebuilt
        .identity
        .unwrap()
        .regions
        .iter()
        .map(|r| r.id)
        .collect();
    assert_eq!(before, after);
}

#[test]
fn identity_off_returns_the_named_discovery_and_no_snapshot() {
    let (library, m) = two_groups(8);
    let semantics = SemanticsById::new();
    let playlist = PlaylistIdentity {
        id: "p1".into(),
        name: "Late jazz".into(),
        track_ids: library[..8].iter().map(|t| t.id.clone()).collect(),
    };
    let playlists = [playlist];
    let out = refresh(
        RegionsInput {
            identity_enabled: false,
            playlists: &playlists,
            ..input(&library, &m, &semantics, None, false)
        },
        &mut || panic!("identity off reads no rows"),
        &|| true,
    )
    .unwrap();
    assert!(out.identity.is_none());
    assert!(out
        .worlds
        .iter()
        .any(|w| w.name == "Late jazz" && w.name_source == LibraryWorldNameSource::Playlist));
}

/// The playlists could not be read, then they could: the first keeps the name, the second drops it
/// though nothing else changed (the list was empty both times).
#[test]
fn a_playlists_name_stays_until_the_playlists_are_known_to_lack_it() {
    let (library, m) = two_groups(8);
    let semantics = SemanticsById::new();
    let playlists = [PlaylistIdentity {
        id: "p1".into(),
        name: " Late jazz ".into(),
        track_ids: library[..8].iter().map(|t| t.id.clone()).collect(),
    }];
    let run = |playlists: &[PlaylistIdentity], known: bool, previous| {
        let names = playlist_names(playlists);
        refresh(
            RegionsInput {
                playlists,
                playlist_names: known.then_some(&names),
                ..input(&library, &m, &semantics, previous, false)
            },
            &mut || Some(rows_of(&library, &m)),
            &|| true,
        )
        .unwrap()
    };
    let named = |out: &RegionsOutput| {
        (out.worlds.iter())
            .any(|w| w.name == "Late jazz" && w.name_source == LibraryWorldNameSource::Playlist)
    };
    let first = run(&playlists, true, None);
    assert!(named(&first));
    // The same playlists again: joined, the name kept.
    let same = run(&playlists, true, first.identity.clone());
    assert_eq!(RegionsOutcome::Joined, same.outcome);
    assert_eq!(first.worlds, same.worlds);

    let unread = run(&[], false, first.identity);
    assert!(named(&unread));
    let gone = run(&[], true, unread.identity);
    assert!(matches!(gone.outcome, RegionsOutcome::Discovered(_)));
    assert!(!named(&gone));
    assert_eq!(2, gone.worlds.len());
    // Once is enough.
    let after = run(&[], true, gone.identity);
    assert_eq!(RegionsOutcome::Joined, after.outcome);
}

#[test]
fn a_cancelled_refresh_stops() {
    let (library, m) = two_groups(8);
    let semantics = SemanticsById::new();
    let out = refresh(
        input(&library, &m, &semantics, None, false),
        &mut || Some(rows_of(&library, &m)),
        &|| false,
    );
    assert_eq!(Some(Cancelled), out.err());
}

#[test]
fn the_context_hash_reads_the_kotlin_text() {
    // Empty playlists: FNV-1a 64 of "[]|false|true|true".
    let expected = format!("{:x}", fnv_utf16("[]|false|true|true") as u64);
    assert_eq!(expected, identity_context(&[], false, true, true));
    let p = PlaylistIdentity {
        id: "1".into(),
        name: "N".into(),
        track_ids: tid(&["a", "b"]),
    };
    assert_eq!(
        format!(
            "{:x}",
            fnv_utf16(
                "[PlaylistPresentationIdentity(id=1, name=N, trackIds=[a, b])]|true|true|false"
            ) as u64
        ),
        identity_context(&[p], true, true, false)
    );
    let mut text = String::new();
    write_world_identity(
        &mut text,
        &TrackDescriptor {
            genre: Some("Pop".into()),
            year: Some(1999),
            artists: tid(&["a", "b"]),
            ..TrackDescriptor::new("x")
        },
    )
    .unwrap();
    assert_eq!(
        "WorldTrackIdentity(id=TrackId(value=x), title=null, artist=null, album=null, genre=Pop, \
         year=1999, originalYear=null, albumArtist=null, artists=[a, b])",
        text
    );
}
