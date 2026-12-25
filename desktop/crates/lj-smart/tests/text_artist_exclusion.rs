// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of ArtistExclusionTest.kt (core/smart commonTest, `smart`): "Don't recommend artist" by
//! artist keys and whole credit segments, through the engine's text state (no knowledge, as the
//! Kotlin test's engine has none).

use lj_smart::text::{AlbumGuess, EngineText};
use lj_smart::TrackDescriptor;

fn track(artist: Option<&str>, title: &str, artists: &[&str]) -> TrackDescriptor {
    let mut t = TrackDescriptor::new(format!("{}|{title}", artist.unwrap_or("null")));
    t.title = Some(title.to_string());
    t.artist = artist.map(str::to_string);
    t.artists = artists.iter().map(|s| s.to_string()).collect();
    t
}

fn credit(artist: &str) -> TrackDescriptor {
    track(Some(artist), "Song", &[])
}

#[test]
fn an_excluded_artist_hides_the_tracks_that_credit_it() {
    let text = EngineText::new(None, true);
    let hides = text.artist_exclusion(&["Queen"]);
    assert!(hides.hides(&credit("Queen")));
    assert!(hides.hides(&credit("queen ")));
    assert!(hides.hides(&credit("Queen & David Bowie")));
    assert!(hides.hides(&track(
        Some("David Bowie"),
        "Under Pressure (feat. Queen)",
        &[]
    )));
    assert!(hides.hides(&track(
        Some("Freddie Mercury"),
        "Song",
        &["Freddie Mercury", "Queen"]
    )));
    assert!(!hides.hides(&credit("Queensrÿche")));
    assert!(!hides.hides(&track(Some("ABBA"), "Queen", &[])));
}

#[test]
fn a_name_of_several_artists_needs_all_of_them() {
    let text = EngineText::new(None, true);
    let hides = text.artist_exclusion(&["Queen & David Bowie"]);
    assert!(hides.hides(&credit("Queen & David Bowie")));
    assert!(!hides.hides(&credit("Queen")));
}

#[test]
fn without_artist_lists_only_the_display_credit_matches() {
    let text = EngineText::new(None, false);
    let hides = text.artist_exclusion(&["Queen"]);
    assert!(hides.hides(&credit("Queen")));
    assert!(!hides.hides(&credit("Queen & David Bowie")));
}

/// One row of the list stands for every spelling the library files as that artist.
#[test]
fn an_excluded_artist_hides_every_spelling_the_library_files_under_it() {
    for artist_sets in [true, false] {
        let text = EngineText::new(None, artist_sets);
        let hides = text.artist_exclusion(&["Beyonc\u{e9}", "Mi Ami"]);
        for name in [
            "Beyonce\u{301}",
            "BEYONCE\u{301} ",
            "Mi\u{200C} Ami",
            "Mi  Ami",
            "M\u{200D}i Ami",
        ] {
            assert!(hides.hides(&credit(name)), "{artist_sets} {name:?}");
        }
        assert!(!hides.hides(&credit("Beyonce Band")));
    }
}

#[test]
fn no_names_hide_nothing() {
    let text = EngineText::new(None, true);
    let hides = text.artist_exclusion(&[" "]);
    assert!(!hides.hides(&credit("Queen")));
    assert!(!hides.hides(&track(None, "Song", &[])));
}

#[test]
fn untagged_files_of_one_name_in_two_folders_are_two_songs() {
    let text = EngineText::new(None, true);
    let guess = AlbumGuess::new(&[]);
    let untagged = |folder: &str| {
        let mut t = TrackDescriptor::new(format!("{folder}/01.mp3"));
        t.title = Some("01".to_string());
        t.file_name = Some("01.mp3".to_string());
        t.folder_path = Some(folder.to_string());
        t
    };
    let a = text.placeholder_dedup_key(&untagged("Documents/A"), Some(&[]), &guess);
    let b = text.placeholder_dedup_key(&untagged("Documents/B"), Some(&[]), &guess);
    assert!(a.is_some());
    assert_ne!(a, b);
    let album = |id: &str| {
        let mut t = TrackDescriptor::new(id);
        t.title = Some("Intro".to_string());
        t.album = Some("Live 1999".to_string());
        t
    };
    assert_eq!(
        text.placeholder_dedup_key(&album("x"), Some(&[]), &guess),
        text.placeholder_dedup_key(&album("y"), Some(&[]), &guess),
        "an album still names one identity"
    );
    let mut someone = TrackDescriptor::new("z");
    someone.title = Some("Song".to_string());
    someone.artist = Some("Someone".to_string());
    assert_eq!(
        text.placeholder_dedup_key(&someone, Some(&["k".to_string()]), &guess),
        None
    );
}

#[test]
fn the_display_match_ignores_case_unit_by_unit() {
    let text = EngineText::new(None, false);
    let hides = text.artist_exclusion(&["ΣΊΣΥΦΟΣ"]);
    assert!(hides.hides(&credit("σίσυφος")));
    assert!(hides.hides(&credit("  ΣΊΣΥΦΟΣ\t")));
    assert!(!hides.hides(&credit("σίσυφο")));
}

/// The artist guessed for the rows of an album that name none.
#[test]
fn an_album_is_its_most_credited_artists_and_a_tie_the_first_ones() {
    let on = |album: &str, artist: Option<&str>, n: usize| {
        let mut t = track(artist, &format!("{album} {n}"), &[]);
        t.album = Some(album.to_string());
        t
    };
    let tracks = [
        on("Tied", Some("Zed"), 1),
        on("Most", Some("Zed"), 1),
        on("Tied", Some("Abe"), 2),
        on("Most", Some("Abe"), 2),
        on("MOST", Some("Abe"), 3),
        on("Nobody's", None, 1),
    ];
    let text = EngineText::new(None, true);
    let key = |artist: &str| text.artist_set_of(&credit(artist)).remove(0);
    assert_ne!(key("Abe"), key("Zed"));
    let found = text.album_artists(&tracks);
    assert_eq!(found.get("most"), Some(&key("Abe")));
    assert_eq!(found.get("tied"), Some(&key("Zed")));
    assert_eq!(found.len(), 2);
}
