// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/LibraryCatalogAlbumOrderTest.kt

mod common;

use std::collections::HashSet;

use common::*;
use lj_library::catalog::{in_album_order, separate_releases};
use lj_library::{LibraryCatalog, Track, TrackDescriptor};

#[derive(Default, Clone, Copy)]
struct Extra<'a> {
    number: Option<i32>,
    disc: Option<i32>,
    folder: Option<&'a str>,
    year: Option<i32>,
}

fn track(id: &str, title: &str, album: Option<&str>, extra: Extra) -> Track {
    TrackDescriptor {
        title: s(title),
        artist: s("Artist"),
        album: album.map(str::to_string),
        track_number: extra.number,
        disc_number: extra.disc,
        folder_path: extra.folder.map(str::to_string),
        year: extra.year,
        ..d(id)
    }
    .arc()
}

fn n(number: i32) -> Extra<'static> {
    Extra {
        number: Some(number),
        ..Extra::default()
    }
}

fn none() -> Extra<'static> {
    Extra::default()
}

fn album_titles(catalog: &LibraryCatalog) -> Vec<Vec<String>> {
    catalog
        .albums
        .iter()
        .map(|a| title_strs(&a.tracks))
        .collect()
}

fn build(tracks: &[Track]) -> LibraryCatalog {
    LibraryCatalog::build(tracks, None)
}

#[test]
fn two_releases_with_one_title_and_artist_stay_two_albums() {
    let f = |number, folder| Extra {
        number: Some(number),
        folder: Some(folder),
        ..Extra::default()
    };
    let catalog = build(&[
        track(
            "1",
            "My Name Is Jonas",
            Some("Weezer"),
            f(1, "Music/Weezer/Blue"),
        ),
        track(
            "2",
            "Don't Let Go",
            Some("Weezer"),
            f(1, "Music/Weezer/Green"),
        ),
        track(
            "3",
            "No One Else",
            Some("Weezer"),
            f(2, "Music/Weezer/Blue"),
        ),
        track(
            "4",
            "Photograph",
            Some("Weezer"),
            f(2, "Music/Weezer/Green"),
        ),
    ]);
    let got: HashSet<Vec<String>> = album_titles(&catalog).into_iter().collect();
    let expected: HashSet<Vec<String>> = [
        strings(&["My Name Is Jonas", "No One Else"]),
        strings(&["Don't Let Go", "Photograph"]),
    ]
    .into();
    assert_eq!(expected, got);
    let keys: HashSet<&String> = catalog.albums.iter().map(|a| &a.key).collect();
    assert_eq!(2, keys.len());
}

#[test]
fn releases_sharing_a_folder_separate_by_year() {
    let f = |number, year| Extra {
        number: Some(number),
        folder: Some("Music"),
        year: Some(year),
        ..Extra::default()
    };
    let catalog = build(&[
        track("1", "My Name Is Jonas", Some("Weezer"), f(1, 1994)),
        track("2", "Don't Let Go", Some("Weezer"), f(1, 2001)),
        track("3", "No One Else", Some("Weezer"), f(2, 1994)),
        track("4", "Photograph", Some("Weezer"), f(2, 2001)),
    ]);
    let got: HashSet<Vec<String>> = album_titles(&catalog).into_iter().collect();
    let expected: HashSet<Vec<String>> = [
        strings(&["My Name Is Jonas", "No One Else"]),
        strings(&["Don't Let Go", "Photograph"]),
    ]
    .into();
    assert_eq!(expected, got);
}

#[test]
fn a_two_disc_set_stored_per_disc_stays_one_album() {
    let f = |number, disc, folder| Extra {
        number: Some(number),
        disc: Some(disc),
        folder: Some(folder),
        ..Extra::default()
    };
    let catalog = build(&[
        track("1", "Disc two opener", Some("Set"), f(1, 2, "Set/CD2")),
        track("2", "Disc one opener", Some("Set"), f(1, 1, "Set/CD1")),
        track("3", "Disc one closer", Some("Set"), f(2, 1, "Set/CD1")),
    ]);
    assert_eq!(
        vec![strings(&[
            "Disc one opener",
            "Disc one closer",
            "Disc two opener"
        ])],
        album_titles(&catalog)
    );
}

#[test]
fn an_artist_page_separates_the_releases_the_album_list_separates() {
    let f = |folder| Extra {
        number: Some(1),
        folder: Some(folder),
        ..Extra::default()
    };
    let weezer = vec![
        track("1", "My Name Is Jonas", Some("Weezer"), f("Blue")),
        track("2", "Don't Let Go", Some("Weezer"), f("Green")),
    ];
    assert_eq!(2, separate_releases(&weezer).len());
    let one_record = vec![
        track("1", "A", Some("Record"), n(1)),
        track("2", "B", Some("Record"), n(2)),
    ];
    assert_eq!(vec![one_record.clone()], separate_releases(&one_record));
}

#[test]
fn copies_that_nothing_tells_apart_stay_one_album() {
    let f = Extra {
        number: Some(1),
        folder: Some("Music"),
        year: Some(2001),
        ..Extra::default()
    };
    let catalog = build(&[
        track("1", "Song", Some("Record"), f),
        track("2", "Song", Some("Record"), f),
    ]);
    assert_eq!(1, catalog.albums.len());
}

#[test]
fn album_tracks_follow_their_track_numbers_not_their_titles() {
    let catalog = build(&[
        track("1", "Zapata", Some("Record"), n(1)),
        track("2", "Bulls on Parade", Some("Record"), n(3)),
        track("3", "Mic Check", Some("Record"), n(2)),
    ]);
    assert_eq!(
        vec![strings(&["Zapata", "Mic Check", "Bulls on Parade"])],
        album_titles(&catalog)
    );
}

#[test]
fn discs_play_in_order_and_an_untagged_disc_counts_as_the_first() {
    let nd = |number, disc| Extra {
        number: Some(number),
        disc: Some(disc),
        ..Extra::default()
    };
    let catalog = build(&[
        track("1", "Second disc opener", Some("Set"), nd(1, 2)),
        track("2", "First disc closer", Some("Set"), nd(9, 1)),
        track("3", "Half-tagged opener", Some("Set"), n(1)),
    ]);
    assert_eq!(
        vec![strings(&[
            "Half-tagged opener",
            "First disc closer",
            "Second disc opener"
        ])],
        album_titles(&catalog)
    );
}

#[test]
fn unnumbered_tracks_follow_the_numbered_ones_by_title() {
    let catalog = build(&[
        track("1", "Bonus B", Some("Record"), none()),
        track("2", "Bonus A", Some("Record"), none()),
        track("3", "Last", Some("Record"), n(2)),
        track("4", "First", Some("Record"), n(1)),
    ]);
    assert_eq!(
        vec![strings(&["First", "Last", "Bonus A", "Bonus B"])],
        album_titles(&catalog)
    );
}

#[test]
fn unnumbered_album_tracks_count_the_numbers_in_their_titles() {
    let tracks: Vec<Track> = [10, 2, 1, 11]
        .iter()
        .map(|i| {
            track(
                &i.to_string(),
                &format!("Chapter {i}"),
                Some("Book"),
                none(),
            )
        })
        .collect();
    let expected = strings(&["Chapter 1", "Chapter 2", "Chapter 10", "Chapter 11"]);
    assert_eq!(vec![expected.clone()], album_titles(&build(&tracks)));
    assert_eq!(expected, title_strs(&in_album_order(&tracks)));
}

#[test]
fn unnumbered_album_tracks_use_the_same_title_order_as_the_alphabet_rail() {
    let tracks = vec![
        track("1", "The Beginning", Some("Record"), none()),
        track("2", "End", Some("Record"), none()),
        track("3", "A Middle", Some("Record"), none()),
        track("4", "(Opening)", Some("Record"), none()),
    ];
    let expected = strings(&["The Beginning", "End", "A Middle", "(Opening)"]);
    assert_eq!(vec![expected.clone()], album_titles(&build(&tracks)));
    assert_eq!(expected, title_strs(&in_album_order(&tracks)));
}

#[test]
fn albums_shelve_leading_articles_under_the_next_word() {
    let catalog = build(&[
        track("1", "One", Some("The Battle of Los Angeles"), none()),
        track("2", "Two", Some("The Battle of Los Angeles"), none()),
        track("3", "Three", Some("Evil Empire"), none()),
        track("4", "Four", Some("Evil Empire"), none()),
        track("5", "Five", Some("Abbey Road"), none()),
        track("6", "Six", Some("Abbey Road"), none()),
    ]);
    let titles: Vec<Option<String>> = catalog.albums.iter().map(|a| a.title.clone()).collect();
    assert_eq!(
        vec![
            s("Abbey Road"),
            s("The Battle of Los Angeles"),
            s("Evil Empire")
        ],
        titles
    );
}

#[test]
fn real_albums_come_before_single_track_albums() {
    let catalog = build(&[
        track("1", "One", Some("Aardvark Single"), none()),
        track("2", "Two", Some("Zebra Album"), none()),
        track("3", "Three", Some("Zebra Album"), none()),
        track("4", "Four", Some("Beta Album"), none()),
        track("5", "Five", Some("Beta Album"), none()),
        track("6", "Six", Some("Middle Single"), none()),
    ]);
    let titles: Vec<Option<String>> = catalog.albums.iter().map(|a| a.title.clone()).collect();
    assert_eq!(
        vec![
            s("Beta Album"),
            s("Zebra Album"),
            s("Aardvark Single"),
            s("Middle Single")
        ],
        titles
    );
}
