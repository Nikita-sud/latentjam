// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/PlaylistSortingTest.kt

mod common;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use common::*;
use lj_library::playlist_sorting::sort;
use lj_library::{
    LibraryCatalog, PlaylistSort, SongSortDirection, Track, TrackDescriptor, TrackId,
};

const ASC: SongSortDirection = SongSortDirection::Ascending;
const DESC: SongSortDirection = SongSortDirection::Descending;

#[derive(Default, Clone, Copy)]
struct T<'a> {
    title: Option<&'a str>,
    artist: Option<&'a str>,
    album: Option<&'a str>,
    duration: Option<i64>,
    disc: Option<i32>,
    number: Option<i32>,
    album_artist: Option<&'a str>,
}

fn track(id: &str, t: T) -> Track {
    TrackDescriptor {
        title: t.title.map(str::to_string),
        artist: t.artist.map(str::to_string),
        album: t.album.map(str::to_string),
        duration_ms: t.duration,
        disc_number: t.disc,
        track_number: t.number,
        album_artist: t.album_artist.map(str::to_string),
        ..d(id)
    }
    .arc()
}

fn bare(id: &str) -> Track {
    track(id, T::default())
}

fn no_plays(_: &TrackId) -> i32 {
    0
}

/// Kotlin's defaults: the sort's own direction, not newest first, no plays.
fn sorted(stored: &[Track], by: PlaylistSort) -> Vec<String> {
    ids(&sort(stored, by, by.default_direction(), false, &no_plays))
}

fn sorted_in(stored: &[Track], by: PlaylistSort, direction: SongSortDirection) -> Vec<String> {
    ids(&sort(stored, by, direction, false, &no_plays))
}

#[test]
fn custom_order_is_the_stored_order_in_either_direction() {
    let stored = vec![
        track(
            "b",
            T {
                title: Some("Beta"),
                ..T::default()
            },
        ),
        track(
            "a",
            T {
                title: Some("Alpha"),
                ..T::default()
            },
        ),
        track(
            "c",
            T {
                title: Some("Gamma"),
                ..T::default()
            },
        ),
    ];
    for direction in [ASC, DESC] {
        let result = sort(&stored, PlaylistSort::Custom, direction, false, &no_plays);
        assert_eq!(stored.len(), result.len());
        assert!(stored.iter().zip(&result).all(|(a, b)| Arc::ptr_eq(a, b)));
    }
}

#[test]
fn recently_added_reads_a_playlists_append_order() {
    let stored = vec![bare("first"), bare("second"), bare("third")];
    assert_eq!(
        strings(&["third", "second", "first"]),
        sorted(&stored, PlaylistSort::Recent)
    );
    assert_eq!(
        strings(&["first", "second", "third"]),
        sorted_in(&stored, PlaylistSort::Recent, ASC)
    );
}

#[test]
fn recently_added_reads_favorites_newest_first_order() {
    let stored = vec![bare("newest"), bare("older"), bare("oldest")];
    assert_eq!(
        strings(&["newest", "older", "oldest"]),
        ids(&sort(&stored, PlaylistSort::Recent, DESC, true, &no_plays))
    );
    assert_eq!(
        strings(&["oldest", "older", "newest"]),
        ids(&sort(&stored, PlaylistSort::Recent, ASC, true, &no_plays))
    );
}

fn titled(id: &str, title: Option<&str>) -> Track {
    track(
        id,
        T {
            title,
            ..T::default()
        },
    )
}

#[test]
fn title_order_shelves_like_the_tracks_tab_and_keeps_blanks_last() {
    let stored = vec![
        titled("blank", None),
        titled("zebra", Some("zebra")),
        titled("battle", Some("The Battle of Los Angeles")),
        titled("africa", Some("...Africa")),
        titled("cyrillic", Some("Кафель")),
    ];
    assert_eq!(
        strings(&["africa", "battle", "zebra", "cyrillic", "blank"]),
        sorted(&stored, PlaylistSort::Title)
    );
    assert_eq!(
        strings(&["cyrillic", "zebra", "battle", "africa", "blank"]),
        sorted_in(&stored, PlaylistSort::Title, DESC)
    );
}

#[test]
fn equal_titles_keep_the_stored_order_in_both_directions() {
    let stored = vec![
        titled("1", Some("Home")),
        titled("2", Some("home")),
        titled("3", Some("HOME")),
    ];
    assert_eq!(
        strings(&["1", "2", "3"]),
        sorted(&stored, PlaylistSort::Title)
    );
    assert_eq!(
        strings(&["1", "2", "3"]),
        sorted_in(&stored, PlaylistSort::Title, DESC)
    );
}

#[test]
fn artist_order_falls_back_to_title_within_an_artist() {
    let ta = |id, title, artist| {
        track(
            id,
            T {
                title: Some(title),
                artist,
                ..T::default()
            },
        )
    };
    let stored = vec![
        ta("toto-b", "Rosanna", Some("Toto")),
        ta("abba", "Waterloo", Some("ABBA")),
        ta("toto-a", "Africa", Some("Toto")),
        ta("none", "Untagged", None),
    ];
    assert_eq!(
        strings(&["abba", "toto-a", "toto-b", "none"]),
        sorted(&stored, PlaylistSort::Artist)
    );
    assert_eq!(
        strings(&["toto-b", "toto-a", "abba", "none"]),
        sorted_in(&stored, PlaylistSort::Artist, DESC)
    );
}

#[test]
fn album_order_plays_each_album_in_its_own_track_order() {
    let ad = |id, album, disc, number| {
        track(
            id,
            T {
                album,
                disc,
                number,
                ..T::default()
            },
        )
    };
    let stored = vec![
        ad("b2", Some("Blue"), None, Some(2)),
        ad("a-disc2", Some("Abbey Road"), Some(2), Some(1)),
        ad("b1", Some("Blue"), None, Some(1)),
        ad("a1", Some("Abbey Road"), Some(1), Some(1)),
        ad("loose", None, None, None),
        ad("b-unnumbered", Some("Blue"), None, None),
    ];
    assert_eq!(
        strings(&["a1", "a-disc2", "b1", "b2", "b-unnumbered", "loose"]),
        sorted(&stored, PlaylistSort::Album)
    );
    assert_eq!(
        strings(&["b1", "b2", "b-unnumbered", "a1", "a-disc2", "loose"]),
        sorted_in(&stored, PlaylistSort::Album, DESC)
    );
}

fn on_album(id: &str, album: &str, artist: Option<&str>, number: Option<i32>) -> Track {
    track(
        id,
        T {
            album: Some(album),
            artist,
            number,
            ..T::default()
        },
    )
}

#[test]
fn same_named_albums_by_different_artists_stay_apart() {
    let stored = vec![
        on_album("queen-2", "Greatest Hits", Some("Queen"), Some(2)),
        on_album("abba-2", "Greatest Hits", Some("ABBA"), Some(2)),
        on_album("queen-1", "Greatest Hits", Some("Queen"), Some(1)),
        track(
            "abba-1",
            T {
                album: Some("Greatest Hits"),
                album_artist: Some("ABBA"),
                artist: Some("ABBA feat. Someone"),
                number: Some(1),
                ..T::default()
            },
        ),
    ];
    assert_eq!(
        strings(&["abba-1", "abba-2", "queen-1", "queen-2"]),
        sorted(&stored, PlaylistSort::Album)
    );
}

#[test]
fn an_untagged_compilation_sharing_its_cover_stays_one_album() {
    let hit = |id: &str, artist: &str, number: i32| {
        TrackDescriptor {
            album: s("Hits of the Year"),
            artist: s(artist),
            track_number: Some(number),
            album_artwork_uri: s("cover://hits"),
            ..d(id)
        }
        .arc()
    };
    let stored = vec![hit("3", "Zed", 3), hit("1", "Mona", 1), hit("2", "Abe", 2)];
    assert_eq!(
        strings(&["1", "2", "3"]),
        sorted(&stored, PlaylistSort::Album)
    );
}

#[test]
fn one_artists_two_releases_of_one_title_stay_apart() {
    let weezer = |id: &str, folder: &str, number: i32| {
        TrackDescriptor {
            album: s("Weezer"),
            artist: s("Weezer"),
            track_number: Some(number),
            folder_path: s(folder),
            ..d(id)
        }
        .arc()
    };
    let stored = vec![
        weezer("blue-2", "Music/Blue", 2),
        weezer("green-1", "Music/Green", 1),
        weezer("blue-1", "Music/Blue", 1),
        weezer("green-2", "Music/Green", 2),
    ];
    assert_eq!(
        strings(&["blue-1", "blue-2", "green-1", "green-2"]),
        sorted(&stored, PlaylistSort::Album)
    );
}

#[test]
fn album_order_still_ignores_a_leading_article() {
    let stored = vec![
        on_album("collapse", "Collapse", Some("Aphex Twin"), Some(1)),
        on_album(
            "battle",
            "The Battle of Los Angeles",
            Some("Rage Against the Machine"),
            Some(1),
        ),
        on_album("animals", "Animals", Some("Pink Floyd"), Some(1)),
    ];
    assert_eq!(
        strings(&["animals", "battle", "collapse"]),
        sorted_in(&stored, PlaylistSort::Album, ASC)
    );
    assert_eq!(
        strings(&["collapse", "battle", "animals"]),
        sorted_in(&stored, PlaylistSort::Album, DESC)
    );
}

#[test]
fn albums_whose_titles_shelve_alike_stay_the_two_albums_the_albums_tab_shows() {
    let stored = vec![
        on_album("the-wall-1", "The Wall", Some("Pink Floyd"), Some(1)),
        on_album("wall-2", "Wall", Some("Pink Floyd"), Some(2)),
        on_album("the-wall-3", "The Wall", Some("Pink Floyd"), Some(3)),
    ];
    assert_eq!(2, LibraryCatalog::build(&stored, None).albums.len());
    for direction in [ASC, DESC] {
        assert_eq!(
            strings(&["the-wall-1", "the-wall-3", "wall-2"]),
            sorted_in(&stored, PlaylistSort::Album, direction),
            "{direction:?}"
        );
    }
}

#[test]
fn album_order_groups_tracks_exactly_as_the_albums_tab_does() {
    let with_album_artist = |id: &str, album: &str, album_artist: &str, number: i32| {
        track(
            id,
            T {
                album: Some(album),
                album_artist: Some(album_artist),
                number: Some(number),
                ..T::default()
            },
        )
    };
    let stored = vec![
        on_album("wall-1", "The Wall", Some("Pink Floyd"), Some(1)),
        with_album_artist("animals-1", "Animals", "The Beatles", 1),
        on_album("wall-b", "Wall", Some("Pink Floyd"), Some(1)),
        with_album_artist("animals-2", "Animals", "Beatles", 2),
        on_album("wall-2", "the  wall", Some("pink floyd"), Some(2)),
        on_album("loose", "  ", None, None),
    ];
    let tab_albums: Vec<HashSet<String>> = LibraryCatalog::build(&stored, None)
        .albums
        .iter()
        .map(|a| ids(&a.tracks).into_iter().collect())
        .collect();
    let played = sort(&stored, PlaylistSort::Album, ASC, false, &no_plays);
    let mut runs: Vec<HashSet<String>> = Vec::new();
    for t in played.iter().filter(|t| t.id.0 != "loose") {
        let album: Vec<&HashSet<String>> =
            tab_albums.iter().filter(|a| a.contains(&t.id.0)).collect();
        assert_eq!(1, album.len());
        let joins = runs.last().is_some_and(|run| {
            run.iter()
                .next()
                .is_some_and(|first| album[0].contains(first))
        });
        if joins {
            runs.last_mut().unwrap().insert(t.id.0.clone());
        } else {
            runs.push([t.id.0.clone()].into());
        }
    }
    let expected: Vec<HashSet<String>> = tab_albums
        .iter()
        .filter(|a| !a.contains("loose"))
        .cloned()
        .collect();
    assert_eq!(expected.len(), runs.len());
    for run in &runs {
        assert!(expected.contains(run), "{run:?}");
    }
    assert_eq!("loose", played.last().unwrap().id.0);
}

#[test]
fn duration_runs_shortest_first_and_unknown_lengths_stay_last() {
    let dur = |id, duration| {
        track(
            id,
            T {
                duration,
                ..T::default()
            },
        )
    };
    let stored = vec![
        dur("long", Some(400_000)),
        dur("unknown", None),
        dur("zero", Some(0)),
        dur("short", Some(90_000)),
        dur("mid-a", Some(200_000)),
        dur("mid-b", Some(200_000)),
    ];
    assert_eq!(
        strings(&["short", "mid-a", "mid-b", "long", "unknown", "zero"]),
        sorted(&stored, PlaylistSort::Duration)
    );
    assert_eq!(
        strings(&["long", "mid-a", "mid-b", "short", "unknown", "zero"]),
        sorted_in(&stored, PlaylistSort::Duration, DESC)
    );
}

#[test]
fn plays_run_most_first_and_ties_keep_the_stored_order() {
    let stored = vec![
        bare("rare"),
        bare("never"),
        bare("loved"),
        bare("mid-a"),
        bare("mid-b"),
    ];
    let counts: HashMap<&str, i32> =
        [("rare", 1), ("loved", 40), ("mid-a", 7), ("mid-b", 7)].into();
    let plays = |id: &TrackId| counts.get(id.0.as_str()).copied().unwrap_or(0);
    assert_eq!(
        strings(&["loved", "mid-a", "mid-b", "rare", "never"]),
        ids(&sort(&stored, PlaylistSort::Plays, DESC, false, &plays))
    );
    assert_eq!(
        strings(&["never", "rare", "mid-a", "mid-b", "loved"]),
        ids(&sort(&stored, PlaylistSort::Plays, ASC, false, &plays))
    );
    assert_eq!(ids(&stored), sorted(&stored, PlaylistSort::Plays));
    assert_eq!(DESC, PlaylistSort::Plays.default_direction());
}

#[test]
fn every_order_is_a_permutation_of_the_stored_tracks() {
    let titles = [Some("Alpha"), Some("beta"), None, Some("Gamma")];
    let artists = [Some("X"), None, Some("y")];
    let albums = [Some("One"), Some("Two"), None];
    let stored: Vec<Track> = (0..40i64)
        .map(|n| {
            let i = n as usize;
            track(
                &format!("t{n}"),
                T {
                    title: titles[i % 4],
                    artist: artists[i % 3],
                    album: albums[i % 3],
                    duration: (n % 5 != 0).then_some((n % 7) * 1_000),
                    number: (n % 6 != 0).then_some((n % 9) as i32),
                    ..T::default()
                },
            )
        })
        .collect();
    let all: HashSet<String> = ids(&stored).into_iter().collect();
    for by in PlaylistSort::ALL {
        for direction in [ASC, DESC] {
            for newest_first in [false, true] {
                let result = sort(&stored, by, direction, newest_first, &no_plays);
                assert_eq!(
                    all,
                    ids(&result).into_iter().collect(),
                    "{by:?} {direction:?}"
                );
                assert_eq!(stored.len(), result.len(), "{by:?} {direction:?}");
            }
        }
    }
}

#[test]
fn only_custom_order_has_no_direction() {
    assert!(!PlaylistSort::Custom.has_direction());
    for by in PlaylistSort::ALL {
        if by != PlaylistSort::Custom {
            assert!(by.has_direction(), "{by:?}");
        }
    }
    assert_eq!(DESC, PlaylistSort::Recent.default_direction());
    assert_eq!(ASC, PlaylistSort::Title.default_direction());
    assert_eq!(ASC, PlaylistSort::Duration.default_direction());
}
