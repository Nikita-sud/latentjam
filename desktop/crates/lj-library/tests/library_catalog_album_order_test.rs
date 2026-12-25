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

/// Two tracks of each of `discs`, in a folder per disc below `parent`; the id is the track's path.
fn boxed(parent: &str, discs: std::ops::RangeInclusive<i32>) -> Vec<Track> {
    let track_of = |disc: i32, number: i32| {
        let folder = format!("{parent}/CD{disc}");
        let extra = Extra {
            number: Some(number),
            disc: Some(disc),
            folder: Some(&folder),
            ..Extra::default()
        };
        let id = format!("{parent}/{disc}/{number}");
        track(&id, &format!("Song {disc} {number}"), Some("Box"), extra)
    };
    discs
        .flat_map(|disc| [track_of(disc, 1), track_of(disc, 2)])
        .collect()
}

/// A copy of a song of the third disc of [`boxed`], in `folder`.
fn loose_copy(folder: Option<&str>) -> Track {
    let extra = Extra {
        number: Some(1),
        disc: Some(3),
        folder,
        ..Extra::default()
    };
    track("copy", "Song 3 1", Some("Box"), extra)
}

fn album_ids(tracks: &[Track]) -> HashSet<Vec<String>> {
    build(tracks)
        .albums
        .iter()
        .map(|a| ids(&a.tracks))
        .collect()
}

/// One track of each of `folders`, which all lie in "Music", as the disc given with it; its id is
/// the folder.
fn disc_folders(folders: &[(&str, i32)]) -> Vec<Track> {
    folders
        .iter()
        .map(|&(folder, disc)| {
            let path = format!("Music/{folder}");
            let extra = Extra {
                number: Some(1),
                disc: Some(disc),
                folder: Some(&path),
                ..Extra::default()
            };
            track(folder, &format!("Song {disc}"), Some("Box"), extra)
        })
        .collect()
}

fn albums_expected(albums: &[&[&str]]) -> HashSet<Vec<String>> {
    albums.iter().map(|a| strings(a)).collect()
}

#[test]
fn a_loose_copy_of_one_song_leaves_the_discs_of_its_set_together() {
    // The copy takes a place of the box twice, and every disc folder became an album of its own.
    let set = boxed("Music/Box", 1..=3);
    let expected = HashSet::from([ids(&set), strings(&["copy"])]);
    // A copy in no folder at all, too.
    for folder in [Some("Download"), None] {
        let mut tracks = set.clone();
        tracks.push(loose_copy(folder));
        assert_eq!(expected, album_ids(&tracks), "{folder:?}");
        tracks.reverse();
        assert_eq!(expected, album_ids(&tracks), "{folder:?}, reversed");
    }
}

#[test]
fn a_set_in_folders_named_by_windows_stays_together() {
    let song = |id: &str, disc: i32, folder: &str| {
        let extra = Extra {
            number: Some(1),
            disc: Some(disc),
            folder: Some(folder),
            ..Extra::default()
        };
        track(id, id, Some("Box"), extra)
    };
    let tracks = [
        song("1", 1, r"C:\Music\Box CD1"),
        song("2", 2, r"C:\Music\Box CD2"),
        song("copy", 2, r"C:\Music\Favourites"),
    ];
    assert_eq!(
        albums_expected(&[&["1", "2"], &["copy"]]),
        album_ids(&tracks)
    );
    // Two drives do not lie side by side in one folder.
    let drives = [
        song("1", 1, r"C:\"),
        song("2", 2, r"D:\"),
        song("copy", 2, r"C:\Music\Favourites"),
    ];
    assert_eq!(
        albums_expected(&[&["1"], &["2"], &["copy"]]),
        album_ids(&drives)
    );
}

#[test]
fn a_key_saved_for_one_disc_folder_opens_the_whole_set() {
    let set = boxed("Music/Box", 1..=3);
    let mut tracks = set.clone();
    tracks.push(loose_copy(Some("Download")));
    let catalog = build(&tracks);
    let saved = |folder: &str| {
        let release = format!("folder:{}:{folder}", folder.len());
        format!(
            "album:v2:3:box:artist:6:artist:release:{}:{release}",
            release.len()
        )
    };
    let whole = catalog.albums.iter().position(|a| a.tracks.len() == 6);
    assert!(whole.is_some());
    let key = catalog.albums[whole.unwrap()].key.clone();
    assert_eq!(whole, catalog.album_by_key(&key));
    assert_eq!(whole, catalog.album_by_key(&saved("Music/Box/CD2")));
    // The key of a release that stays split by its folder is the one it had.
    let copy = catalog.albums.iter().position(|a| a.tracks.len() == 1);
    assert_eq!(saved("Download"), catalog.albums[copy.unwrap()].key);
    assert_eq!(None, catalog.album_by_key(&saved("Music/Other")));
    // The copy is deleted: the set is the only album of its title, and the keys still open it.
    let alone = build(&set);
    assert_eq!(1, alone.albums.len());
    assert_ne!(key, alone.albums[0].key);
    assert_eq!(Some(0), alone.album_by_key(&key));
    assert_eq!(Some(0), alone.album_by_key(&saved("Music/Box/CD2")));
}

#[test]
fn a_set_kept_in_two_formats_is_two_albums_not_one_per_disc() {
    let lossless = boxed("Music/FLAC/Box", 1..=3);
    let lossy = boxed("Music/MP3/Box", 1..=3);
    let expected = HashSet::from([ids(&lossless), ids(&lossy)]);
    assert_eq!(expected, album_ids(&[lossless, lossy.clone()].concat()));
    // Discs that lie at the top of the storage, and a set one of whose discs is missing.
    let top = [boxed("", 1..=1), boxed("", 3..=3)].concat();
    let expected = HashSet::from([ids(&top), ids(&lossy)]);
    assert_eq!(expected, album_ids(&[top, lossy].concat()));
}

#[test]
fn editions_side_by_side_are_two_whole_albums() {
    let editions = disc_folders(&[
        ("Box CD1", 1),
        ("Box CD2", 2),
        ("Box Deluxe CD1", 1),
        ("Box Deluxe CD2", 2),
    ]);
    assert_eq!(
        albums_expected(&[
            &["Box CD1", "Box CD2"],
            &["Box Deluxe CD1", "Box Deluxe CD2"]
        ]),
        album_ids(&editions)
    );
    let volumes = disc_folders(&[
        ("Box 1 CD1", 1),
        ("Box 1 CD2", 2),
        ("Box 2 CD1", 1),
        ("Box 2 CD2", 2),
    ]);
    assert_eq!(
        albums_expected(&[&["Box 1 CD1", "Box 1 CD2"], &["Box 2 CD1", "Box 2 CD2"]]),
        album_ids(&volumes)
    );
}

#[test]
fn editions_of_one_disc_each_stay_apart() {
    let editions = disc_folders(&[("Weezer", 1), ("Weezer 1", 1), ("Weezer 2001", 1)]);
    assert_eq!(
        albums_expected(&[&["Weezer"], &["Weezer 1"], &["Weezer 2001"]]),
        album_ids(&editions)
    );
}

#[test]
fn disc_folders_that_lie_among_other_music_are_one_album() {
    let plain = disc_folders(&[
        ("Box CD1", 1),
        ("Box CD2", 2),
        ("Box CD3", 3),
        ("Favourites", 3),
    ]);
    assert_eq!(
        albums_expected(&[&["Box CD1", "Box CD2", "Box CD3"], &["Favourites"]]),
        album_ids(&plain)
    );
    let counted = disc_folders(&[
        ("Box (Disc 1 of 2)", 1),
        ("Box (Disc 2 of 2)", 2),
        ("Favourites", 2),
    ]);
    assert_eq!(
        albums_expected(&[&["Box (Disc 1 of 2)", "Box (Disc 2 of 2)"], &["Favourites"]]),
        album_ids(&counted)
    );
    // Discs with names of their own go by what stands before the disc.
    let named = disc_folders(&[
        ("CD1 - The Beginning", 1),
        ("CD2 - The End", 2),
        ("Favourites", 2),
    ]);
    assert_eq!(
        albums_expected(&[&["CD1 - The Beginning", "CD2 - The End"], &["Favourites"]]),
        album_ids(&named)
    );
}

#[test]
fn a_folder_whose_tracks_name_no_disc_is_not_taken_for_a_disc() {
    let song = |id: &str, disc: Option<i32>, folder: &str| {
        let extra = Extra {
            number: Some(1),
            disc,
            folder: Some(folder),
            ..Extra::default()
        };
        track(id, "Song", Some("Box"), extra)
    };
    let tracks = [
        song("deluxe 1", Some(1), "Music/Deluxe CD1"),
        song("deluxe 2", Some(2), "Music/Deluxe CD2"),
        song("plain", None, "Music/Box"),
    ];
    assert_eq!(
        albums_expected(&[&["deluxe 1", "deluxe 2"], &["plain"]]),
        album_ids(&tracks)
    );
    // Nobody numbered the discs: the tags alone cannot tell them from two releases.
    let unnumbered = [
        song("disc 1", None, "Music/Box/CD1"),
        song("disc 2", None, "Music/Box/CD2"),
    ];
    assert_eq!(
        albums_expected(&[&["disc 1"], &["disc 2"]]),
        album_ids(&unnumbered)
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
