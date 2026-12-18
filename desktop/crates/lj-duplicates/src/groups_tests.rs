// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/src/commonTest/.../app/TrackDuplicatesTest.kt (the copies' tests), with the
// same expectations.

use std::collections::{HashMap, HashSet};

use lj_library::TrackDescriptor;

use super::*;

fn no_plays(_: &str) -> i32 {
    0
}

fn plain_group(ids: &[&str]) -> DuplicateGroup {
    let tracks: Vec<TrackDescriptor> = ids.iter().map(|id| TrackDescriptor::new(*id)).collect();
    describe_duplicate_group(&tracks, &no_plays, &HashSet::new(), &HashMap::new())
}

#[test]
fn opaque_ids_have_collision_free_group_keys_and_a_consistent_recommendation() {
    assert_ne!(
        plain_group(&["a\nb", "c"]).key(),
        plain_group(&["a", "b\nc"]).key()
    );
    // The old mixed numeric/text comparator formed a cycle: 2 < 10 < 1x < 2.
    let ids = ["2", "10", "1x"];
    for a in ids {
        for b in ids.iter().filter(|b| **b != a) {
            let c = ids.iter().find(|c| **c != a && *c != b).unwrap();
            assert_eq!(plain_group(&[a, b, c]).recommended.track.id.0, "2");
        }
    }
    assert_eq!(plain_group(&["2", "02"]).recommended.track.id.0, "02");
    assert_eq!(plain_group(&["02", "2"]).recommended.track.id.0, "02");
}

#[test]
fn copy_facts_come_from_file_name_size_and_duration() {
    let flac = TrackDescriptor {
        duration_ms: Some(240_000),
        size_bytes: Some(30_000_000),
        file_name: Some("05. Dirty Harry.flac".into()),
        ..TrackDescriptor::new("1")
    };
    assert_eq!(copy_format(&flac).as_deref(), Some("FLAC"));
    assert_eq!(estimated_bitrate_kbps(&flac), Some(1_000));
    assert_eq!(
        copy_format(&TrackDescriptor {
            audio_uri: Some("file:///Documents/a/b.opus".into()),
            ..TrackDescriptor::new("2")
        })
        .as_deref(),
        Some("OPUS")
    );
    assert_eq!(
        copy_format(&TrackDescriptor {
            audio_uri: Some("content://media/3".into()),
            ..TrackDescriptor::new("3")
        }),
        None
    );
    assert_eq!(
        copy_format(&TrackDescriptor {
            file_name: Some("no-extension".into()),
            ..TrackDescriptor::new("4")
        }),
        None
    );
    assert_eq!(
        estimated_bitrate_kbps(&TrackDescriptor {
            size_bytes: Some(10),
            ..TrackDescriptor::new("5")
        }),
        None
    );
    // The phone's one-argument form follows the machine's language; here the separator is always
    // given, so the expectation is built the same way.
    let separator = decimal_separator_for("en");
    assert_eq!(
        megabytes_label(34_200_000, separator),
        format!("34{separator}2")
    );
    assert_eq!(megabytes_label(120_400_000, separator), "120");
    assert_eq!(megabytes_label(0, separator), format!("0{separator}0"));
    assert_eq!(megabytes_label(99_960_000, separator), "100");
    assert_eq!(
        megabytes_label(99_940_000, separator),
        format!("99{separator}9")
    );
}

#[test]
fn size_labels_write_the_decimal_separator_of_their_language() {
    assert_eq!(
        megabytes_label(34_200_000, decimal_separator_for("ru")),
        "34,2"
    );
    assert_eq!(megabytes_label(0, decimal_separator_for("ru")), "0,0");
    assert_eq!(
        megabytes_label(34_200_000, decimal_separator_for("en")),
        "34.2"
    );
    assert_eq!(decimal_separator_for("DE"), ',');
    assert_eq!(decimal_separator_for("ar"), '\u{066B}');
    // The phone's fileFormatLabel half of this test belongs to the track details sheet, not to
    // the finder.
}

#[allow(clippy::too_many_arguments)]
fn copy(
    id: &str,
    format: Option<&str>,
    size_bytes: Option<i64>,
    duration_ms: Option<i64>,
    plays: i32,
    favorite: bool,
    playlists: usize,
    added_at_ms: Option<i64>,
) -> DuplicateCopy {
    let track = TrackDescriptor {
        duration_ms,
        size_bytes,
        file_name: format.map(|f| format!("{id}.{f}")),
        added_at_ms,
        ..TrackDescriptor::new(id)
    };
    let favorites: HashSet<String> = if favorite {
        HashSet::from([id.to_owned()])
    } else {
        HashSet::new()
    };
    let counts = HashMap::from([(id.to_owned(), playlists)]);
    describe_duplicate_group(&[track], &|_| plays, &favorites, &counts)
        .copies
        .remove(0)
}

fn simple(id: &str, format: Option<&str>, size: Option<i64>) -> DuplicateCopy {
    copy(id, format, size, Some(200_000), 0, false, 0, None)
}

fn kept(copies: &[DuplicateCopy]) -> String {
    recommended_copy(copies).track.id.0
}

#[test]
fn recommendation_prefers_lossless_then_bitrate_then_what_the_listener_loves() {
    let flac_small = simple("flac", Some("flac"), Some(20_000_000));
    let mp3_big = copy(
        "mp3",
        Some("mp3"),
        Some(8_000_000),
        Some(200_000),
        50,
        true,
        0,
        None,
    );
    let mp3_small = simple("mp3-128", Some("mp3"), Some(3_200_000));
    assert_eq!(
        kept(&[mp3_big.clone(), mp3_small.clone(), flac_small.clone()]),
        "flac"
    );
    assert_eq!(kept(&[mp3_small.clone(), mp3_big.clone()]), "mp3");

    let loved = copy(
        "loved",
        Some("mp3"),
        Some(8_000_000),
        Some(200_000),
        0,
        true,
        0,
        Some(2_000),
    );
    let older = copy(
        "older",
        Some("mp3"),
        Some(8_000_000),
        Some(200_000),
        0,
        false,
        0,
        Some(1_000),
    );
    assert_eq!(kept(&[older.clone(), loved]), "loved");
    let newer = copy(
        "newer",
        Some("mp3"),
        Some(8_000_000),
        Some(200_000),
        0,
        false,
        0,
        Some(3_000),
    );
    assert_eq!(kept(&[newer, older]), "older");

    let opus = copy(
        "opus",
        Some("opus"),
        Some(3_410_910),
        Some(202_000),
        0,
        false,
        0,
        None,
    );
    let mp3_from_opus = copy(
        "mp3-transcode",
        Some("mp3"),
        Some(3_711_857),
        Some(202_000),
        0,
        false,
        0,
        None,
    );
    assert_eq!(kept(&[mp3_from_opus, opus]), "opus");
    let mp3_high = simple("mp3-320", Some("mp3"), Some(8_000_000));
    let opus_low = simple("opus-96", Some("opus"), Some(2_400_000));
    assert_eq!(kept(&[opus_low, mp3_high]), "mp3-320");

    let first = simple("987", Some("mp3"), Some(8_000_000));
    let later = simple("1234", Some("mp3"), Some(8_000_000));
    assert_eq!(kept(&[later, first]), "987");

    let blank_a = copy("a", None, None, None, 0, false, 0, None);
    let blank_b = copy("b", None, None, None, 0, false, 0, None);
    assert_eq!(kept(&[blank_b, blank_a]), "a");

    let group = DuplicateGroup::new(
        vec![flac_small.clone(), mp3_big.clone(), mp3_small],
        flac_small,
    );
    assert_eq!(group.reclaimable_bytes(), 11_200_000);
    assert_eq!(
        group.reclaimable_bytes_keeping(&mp3_big.track.id.0),
        23_200_000
    );
}

fn file(id: &str, bytes: i64) -> TrackDescriptor {
    TrackDescriptor {
        duration_ms: Some(200_000),
        size_bytes: Some(bytes),
        file_name: Some(format!("{id}.mp3")),
        ..TrackDescriptor::new(id)
    }
}

fn of(files: &[TrackDescriptor]) -> DuplicateGroup {
    describe_duplicate_group(files, &no_plays, &HashSet::new(), &HashMap::new())
}

#[test]
fn a_rescan_keeps_the_copies_the_listener_chose_to_keep() {
    let first = of(&[
        file("a", 9_000_000),
        file("b", 8_000_000),
        file("x", 7_000_000),
    ]);
    let second = of(&[file("c", 9_000_000), file("d", 8_000_000)]);
    assert_eq!(first.recommended.track.id.0, "a");
    let picked = picks_after_choosing(&HashSet::new(), &first, "b");

    let after = picks_after_scan(&picked, &[first.clone(), second.clone()]);
    assert_eq!(chosen_survivor(&first, &after).track.id.0, "b");
    assert_eq!(chosen_survivor(&second, &after).track.id.0, "c");
    let smaller = of(&[file("a", 9_000_000), file("b", 8_000_000)]);
    assert_eq!(
        chosen_survivor(
            &smaller,
            &picks_after_scan(&picked, &[smaller.clone(), second.clone()])
        )
        .track
        .id
        .0,
        "b"
    );
    assert_eq!(
        picks_after_choosing(&picked, &first, "a"),
        HashSet::from(["a".to_owned()])
    );
    assert!(picks_after_scan(&picked, std::slice::from_ref(&second)).is_empty());
    assert_eq!(
        chosen_survivor(
            &of(&[file("a", 9_000_000), file("x", 7_000_000)]),
            &picks_after_scan(&picked, &[second])
        )
        .track
        .id
        .0,
        "a"
    );
}

#[test]
fn copy_counts_the_listens_the_track_page_shows_not_every_start() {
    // Issue #40: a file started 109 times, 17 of them skipped past, says 92 on its own page.
    let named = |id: &str| TrackDescriptor {
        added_at_ms: Some(1_000),
        ..file(id, 8_000_000)
    };
    let stats: HashMap<&str, lj_history::types::TrackStats> = HashMap::from([
        ("original", started(109, 17)),
        ("skipped-often", started(9, 7)),
        ("heard", started(5, 1)),
    ]);
    let group = describe_duplicate_group(
        &[named("original"), named("skipped-often"), named("heard")],
        &|id| stats.get(id).map_or(0, |s| s.listens),
        &HashSet::new(),
        &HashMap::new(),
    );
    assert_eq!(
        group.copies.iter().map(|c| c.plays).collect::<Vec<_>>(),
        vec![92, 2, 4]
    );
    let equals: Vec<DuplicateCopy> = group
        .copies
        .into_iter()
        .filter(|c| c.track.id.0 != "original")
        .collect();
    assert_eq!(kept(&equals), "heard");
}

fn started(times: i32, skipped: i32) -> lj_history::types::TrackStats {
    lj_history::types::TrackStats {
        plays: times,
        completions: times - skipped,
        skips: skipped,
        total_played_ms: 0,
        last_played_at_ms: 0,
        listens: times - skipped,
        last_listened_at_ms: 0,
    }
}
