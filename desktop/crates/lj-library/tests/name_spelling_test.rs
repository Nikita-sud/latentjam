// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: library/NameSpellingTest.kt

//! One name in composed and decomposed Unicode, or with stray spaces, is one artist, genre and
//! album.

use std::sync::Arc;

use lj_library::{LibraryCatalog, Track, TrackDescriptor};

const COMPOSED: &str = "Beyonc\u{e9}";
const DECOMPOSED: &str = "Beyonce\u{301}";

fn track(id: &str, artist: Option<&str>, album: Option<&str>, genre: Option<&str>) -> Track {
    let mut t = TrackDescriptor::new(id);
    t.title = Some(id.into());
    t.artist = artist.map(str::to_owned);
    t.album = album.map(str::to_owned);
    t.genre = genre.map(str::to_owned);
    Arc::new(t)
}

#[test]
fn both_unicode_forms_are_one_artist_genre_and_album() {
    let c = LibraryCatalog::build(
        &[
            track(
                "1",
                Some(COMPOSED),
                Some("D\u{e9}j\u{e0} Vu"),
                Some("\u{c9}lectro"),
            ),
            track(
                "2",
                Some(DECOMPOSED),
                Some("De\u{301}ja\u{300} Vu"),
                Some("E\u{301}lectro"),
            ),
        ],
        None,
    );
    assert_eq!((c.artists.len(), c.genres.len(), c.albums.len()), (1, 1, 1));
    assert_eq!(c.artists[0].tracks.len(), 2);
    assert_eq!(c.albums[0].tracks.len(), 2);
    assert_eq!(c.artists[0].name.as_deref(), Some(COMPOSED));
    assert_eq!(c.genres[0].name.as_deref(), Some("\u{c9}lectro"));
    assert_eq!(c.artists[0].album_count, 1);
}

#[test]
fn stray_spaces_do_not_make_a_second_artist() {
    let names = ["Daft Punk", "Daft Punk ", "Daft  Punk"];
    let songs = names.map(|n| track(n, Some(n), None, None));
    let c = LibraryCatalog::build(&songs, None);
    assert_eq!(c.artists.len(), 1);
    assert_eq!(c.artists[0].name.as_deref(), Some("Daft Punk"));
    assert_eq!(c.artists[0].tracks.len(), 3);
}

#[test]
fn a_track_that_names_one_genre_in_both_forms_is_listed_once() {
    let song = track("1", Some("A"), None, Some("\u{c9}lectro; E\u{301}lectro"));
    let c = LibraryCatalog::build(&[song], None);
    assert_eq!((c.genres.len(), c.genres[0].tracks.len()), (1, 1));
}

#[test]
fn an_album_saved_as_one_of_the_two_halves_opens_the_whole() {
    let art = "content://art/1";
    let cover = |t: Track, art: &str| {
        let mut t = Arc::unwrap_or_clone(t);
        t.artwork_uri = Some(art.into());
        Arc::new(t)
    };
    let songs = [
        cover(track("1", Some(COMPOSED), Some("Lemonade"), None), art),
        cover(
            track("2", Some(DECOMPOSED), Some("Lemonade"), None),
            "content://art/2",
        ),
    ];
    let c = LibraryCatalog::build(&songs, None);
    assert_eq!(c.albums.len(), 1);
    // As earlier builds wrote them.
    for key in [
        c.albums[0].key.as_str(),
        "album:v2:8:lemonade:artist:7:beyonc\u{e9}",
        "album:v2:8:lemonade:artist:8:beyonce\u{301}",
        "album:v2:8:lemonade:artwork:15:content://art/1",
    ] {
        assert_eq!(c.album_by_key(key), Some(0), "{key}");
    }
    for key in [
        "album:v2:8:lemonade:artwork:15:content://art/9",
        "album:v2:8:lemonade:artist:5:queen",
        "album:v2:99:lemonade",
        "",
    ] {
        assert_eq!(c.album_by_key(key), None, "{key}");
    }
}

/// Each artist's part of a compilation was an album of its own.
#[test]
fn a_compilation_saved_as_one_artists_part_opens_the_whole() {
    let mut songs = ["A", "B"].map(|a| {
        let mut t = Arc::unwrap_or_clone(track(a, Some(a), Some("Mix"), None));
        t.folder_path = Some("m/Mix".into());
        t
    });
    lj_library::catalog::mark_compilations(&mut songs);
    let c = LibraryCatalog::build(&songs.map(Arc::new), None);
    assert_eq!(c.albums.len(), 1);
    assert_eq!(c.album_by_key("album:v2:3:mix:artist:1:b"), Some(0));
    assert_eq!(c.album_by_key("album:v2:3:mix:artist:1:c"), None);
}
