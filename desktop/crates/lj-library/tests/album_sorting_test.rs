// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/AlbumSortingTest.kt

mod common;

use std::cell::Cell;

use common::*;
use lj_library::album_sorting::{sections, sort};
use lj_library::catalog::{album_year, release_year};
use lj_library::{AlbumGroup, AlbumSort, SongSortDirection, Track, TrackDescriptor};

const ASC: SongSortDirection = SongSortDirection::Ascending;
const DESC: SongSortDirection = SongSortDirection::Descending;

thread_local! {
    static NEXT_TRACK_ID: Cell<usize> = const { Cell::new(0) };
}

fn track(year: Option<i32>, original_year: Option<i32>, added: Option<i64>) -> Track {
    let n = NEXT_TRACK_ID.with(|c| {
        let n = c.get();
        c.set(n + 1);
        n
    });
    TrackDescriptor {
        year,
        original_year,
        added_at_ms: added,
        ..d(&format!("t{n}"))
    }
    .arc()
}

fn plain() -> Track {
    track(None, None, None)
}

fn year(y: i32) -> Track {
    track(Some(y), None, None)
}

fn added(ms: i64) -> Track {
    track(None, None, Some(ms))
}

fn album(key: &str, title: Option<&str>, artist: Option<&str>, tracks: Vec<Track>) -> AlbumGroup {
    AlbumGroup {
        key: key.to_string(),
        title: title.map(str::to_string),
        artist: artist.map(str::to_string),
        artwork_uri: None,
        tracks,
    }
}

/// Kotlin's defaults: title = key, artist = "Artist", one plain track.
fn named(key: &str) -> AlbumGroup {
    album(key, Some(key), Some("Artist"), vec![plain()])
}

fn titled(key: &str, title: Option<&str>) -> AlbumGroup {
    album(key, title, Some("Artist"), vec![plain()])
}

fn with_tracks(key: &str, tracks: Vec<Track>) -> AlbumGroup {
    album(key, Some(key), Some("Artist"), tracks)
}

fn keys(albums: &[AlbumGroup]) -> Vec<String> {
    albums.iter().map(|a| a.key.clone()).collect()
}

fn default_sort(albums: &[AlbumGroup], by: AlbumSort) -> Vec<String> {
    keys(&sort(albums, by, by.default_direction()))
}

#[test]
fn release_year_is_null_when_no_track_has_a_year() {
    assert_eq!(None, release_year(&[]));
    assert_eq!(None, release_year(&[plain(), plain()]));
}

#[test]
fn release_year_is_the_year_most_tracks_agree_on() {
    assert_eq!(
        Some(1997),
        release_year(&[year(1997), year(1997), year(2009)])
    );
}

#[test]
fn release_year_tie_goes_to_the_earliest_year() {
    assert_eq!(
        Some(1999),
        release_year(&[year(2004), year(1999), year(2004), year(1999)])
    );
}

#[test]
fn an_album_of_many_years_shows_none() {
    // A best-of: the sort files it under one year, which it does not show.
    let best_of = [year(1971), year(1973), year(1975)];
    assert_eq!(Some(1971), release_year(&best_of));
    assert_eq!(None, album_year(&best_of));
    // Half of those that state one agree; a track without a year has no say.
    let half = [year(1997), year(1997), year(2009), year(2011), plain()];
    assert_eq!(Some(1997), album_year(&half));
    assert_eq!(None, album_year(&[plain()]));
}

#[test]
fn release_year_prefers_the_original_year_of_a_remaster() {
    let tracks = [
        track(Some(2011), Some(1973), None),
        track(Some(2011), Some(1973), None),
        year(2011),
    ];
    assert_eq!(Some(1973), release_year(&tracks));
}

#[test]
fn release_year_ignores_tracks_without_a_year() {
    assert_eq!(Some(1985), release_year(&[plain(), plain(), year(1985)]));
}

#[test]
fn default_directions_are_a_to_z_and_newest_first() {
    assert_eq!(ASC, AlbumSort::Title.default_direction());
    assert_eq!(ASC, AlbumSort::Artist.default_direction());
    assert_eq!(DESC, AlbumSort::Year.default_direction());
    assert_eq!(DESC, AlbumSort::Recent.default_direction());
}

#[test]
fn title_sort_shelves_articles_and_keeps_missing_titles_last() {
    let albums = vec![
        titled("zen", Some("Zen")),
        titled("none", None),
        titled("wall", Some("The Wall")),
        titled("abbey", Some("Abbey Road")),
        titled("perfect", Some("A Perfect Circle")),
    ];
    assert_eq!(
        default_sort(&albums, AlbumSort::Title),
        strings(&["abbey", "perfect", "wall", "zen", "none"])
    );
    assert_eq!(
        keys(&sort(&albums, AlbumSort::Title, DESC)),
        strings(&["zen", "wall", "perfect", "abbey", "none"])
    );
}

#[test]
fn title_ascending_is_the_albums_tabs_historic_order() {
    let albums = vec![
        album(
            "greatest-2",
            Some("Greatest Hits"),
            Some("Queen"),
            vec![plain()],
        ),
        album(
            "greatest-1",
            Some("Greatest Hits"),
            Some("ABBA"),
            vec![plain()],
        ),
        album(
            "greatest-0",
            Some("Greatest Hits"),
            Some("Queen"),
            vec![plain()],
        ),
        titled("alpha", Some("Alpha")),
    ];
    assert_eq!(
        default_sort(&albums, AlbumSort::Title),
        strings(&["alpha", "greatest-1", "greatest-0", "greatest-2"])
    );
}

#[test]
fn artist_sort_orders_by_artist_then_title_and_keeps_missing_artists_last() {
    let albums = vec![
        album("queen-b", Some("Innuendo"), Some("Queen"), vec![plain()]),
        album("unknown", Some("Demo"), None, vec![plain()]),
        album(
            "beatles",
            Some("Revolver"),
            Some("The Beatles"),
            vec![plain()],
        ),
        album(
            "queen-a",
            Some("A Night at the Opera"),
            Some("Queen"),
            vec![plain()],
        ),
        album("abba", Some("Arrival"), Some("ABBA"), vec![plain()]),
    ];
    assert_eq!(
        default_sort(&albums, AlbumSort::Artist),
        strings(&["abba", "beatles", "queen-b", "queen-a", "unknown"])
    );
    assert_eq!(
        keys(&sort(&albums, AlbumSort::Artist, DESC)),
        strings(&["queen-b", "queen-a", "beatles", "abba", "unknown"])
    );
}

#[test]
fn year_sort_is_newest_first_by_default_with_undated_albums_last_either_way() {
    let albums = vec![
        with_tracks("y1994", vec![year(1994)]),
        with_tracks("undated", vec![plain()]),
        with_tracks("y2020", vec![year(2020)]),
        with_tracks("y1971", vec![year(1971)]),
    ];
    assert_eq!(
        default_sort(&albums, AlbumSort::Year),
        strings(&["y2020", "y1994", "y1971", "undated"])
    );
    assert_eq!(
        keys(&sort(&albums, AlbumSort::Year, ASC)),
        strings(&["y1971", "y1994", "y2020", "undated"])
    );
}

#[test]
fn year_sort_files_a_remaster_under_its_original_year() {
    let albums = vec![
        with_tracks("remaster", vec![track(Some(2011), Some(1973), None)]),
        with_tracks("y1990", vec![year(1990)]),
    ];
    assert_eq!(
        keys(&sort(&albums, AlbumSort::Year, ASC)),
        strings(&["remaster", "y1990"])
    );
}

#[test]
fn year_sort_resolves_disagreeing_track_years_by_the_mode() {
    let albums = vec![
        with_tracks("mostly2001", vec![year(2001), year(1980), year(2001)]),
        with_tracks("tied", vec![year(2005), year(1995)]),
        with_tracks("y2000", vec![year(2000)]),
    ];
    assert_eq!(
        keys(&sort(&albums, AlbumSort::Year, ASC)),
        strings(&["tied", "y2000", "mostly2001"])
    );
}

#[test]
fn same_year_albums_tie_by_title_then_artist_then_key_in_both_directions() {
    let albums = vec![
        album("k2", Some("Bravo"), Some("Zed"), vec![year(1999)]),
        album("k1", Some("Bravo"), Some("Zed"), vec![year(1999)]),
        album("k3", Some("Bravo"), Some("Ann"), vec![year(1999)]),
        album("k4", Some("The Alpha"), Some("Zed"), vec![year(1999)]),
    ];
    let expected = strings(&["k4", "k3", "k1", "k2"]);
    assert_eq!(expected, default_sort(&albums, AlbumSort::Year));
    assert_eq!(expected, keys(&sort(&albums, AlbumSort::Year, ASC)));
    let reversed: Vec<AlbumGroup> = albums.iter().rev().cloned().collect();
    assert_eq!(expected, default_sort(&reversed, AlbumSort::Year));
}

#[test]
fn recent_sort_uses_each_albums_newest_track_and_keeps_undated_last() {
    let albums = vec![
        with_tracks("old", vec![added(100), added(200)]),
        with_tracks("undated", vec![plain()]),
        with_tracks("topped-up", vec![added(50), added(900)]),
        with_tracks("mid", vec![added(500)]),
    ];
    assert_eq!(
        default_sort(&albums, AlbumSort::Recent),
        strings(&["topped-up", "mid", "old", "undated"])
    );
    assert_eq!(
        keys(&sort(&albums, AlbumSort::Recent, ASC)),
        strings(&["old", "mid", "topped-up", "undated"])
    );
}

#[test]
fn title_and_artist_sorts_bucket_by_initial_in_sort_order() {
    let albums = vec![
        album("b", Some("Bravo"), Some("Zed"), vec![plain()]),
        album("a", Some("The Alpha"), Some("Yann"), vec![plain()]),
        album("c", Some("Charlie"), Some("Abe"), vec![plain()]),
    ];
    let buckets = |s: Vec<lj_library::AlbumSection>| -> Vec<String> {
        s.into_iter().map(|x| x.bucket).collect()
    };
    assert_eq!(
        buckets(sections(&albums, AlbumSort::Title, ASC)),
        strings(&["A", "B", "C"])
    );
    assert_eq!(
        buckets(sections(&albums, AlbumSort::Title, DESC)),
        strings(&["C", "B", "A"])
    );
    let by_artist = sections(&albums, AlbumSort::Artist, ASC);
    let flat: Vec<AlbumGroup> = by_artist.iter().flat_map(|s| s.albums.clone()).collect();
    assert_eq!(buckets(by_artist), strings(&["A", "Y", "Z"]));
    assert_eq!(keys(&flat), strings(&["c", "a", "b"]));
}

#[test]
fn year_and_recent_sorts_have_one_unlabeled_section() {
    let albums = vec![
        with_tracks("a", vec![track(Some(1990), None, Some(1))]),
        with_tracks("b", vec![track(Some(2000), None, Some(2))]),
    ];
    for by in [AlbumSort::Year, AlbumSort::Recent] {
        let s = sections(&albums, by, by.default_direction());
        assert_eq!(1, s.len());
        assert_eq!("", s[0].bucket);
        assert_eq!(keys(&s[0].albums), strings(&["b", "a"]));
    }
    assert!(sections(&[], AlbumSort::Year, DESC).is_empty());
    let _ = named("unused");
}
