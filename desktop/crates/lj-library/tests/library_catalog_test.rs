// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/LibraryCatalogTest.kt

mod common;

use std::collections::{HashMap, HashSet};

use common::*;
use lj_library::catalog::album_keys;
use lj_library::{LibraryCatalog, Track, TrackDescriptor, TrackId};
use lj_tags::text_repair::TextRepair;

/// `track(id, title, artist, album)`; other fields by struct update.
fn base(
    id: &str,
    title: Option<&str>,
    artist: Option<&str>,
    album: Option<&str>,
) -> TrackDescriptor {
    TrackDescriptor {
        title: title.map(str::to_string),
        artist: artist.map(str::to_string),
        album: album.map(str::to_string),
        ..d(id)
    }
}

fn build(tracks: &[TrackDescriptor]) -> LibraryCatalog {
    let shared: Vec<Track> = tracks.iter().cloned().map(Shared::arc).collect();
    LibraryCatalog::build(&shared, None)
}

fn album_keys_of(catalog: &LibraryCatalog) -> Vec<String> {
    catalog.albums.iter().map(|a| a.key.clone()).collect()
}

fn album_members(catalog: &LibraryCatalog) -> Vec<Vec<TrackId>> {
    catalog
        .albums
        .iter()
        .map(|a| a.tracks.iter().map(|t| t.id.clone()).collect())
        .collect()
}

fn id_set(tracks: &[Track]) -> HashSet<String> {
    tracks.iter().map(|t| t.id.0.clone()).collect()
}

fn set(values: &[&str]) -> HashSet<String> {
    values.iter().map(|v| v.to_string()).collect()
}

#[test]
fn album_keys_name_the_album_each_track_is_listed_under() {
    let tracks: Vec<Track> = vec![
        TrackDescriptor {
            album_artist: s("A"),
            ..base("1", None, Some("A"), Some("One"))
        }
        .arc(),
        TrackDescriptor {
            album_artist: s("A"),
            ..base("2", None, Some("A feat. B"), Some("One"))
        }
        .arc(),
        base("3", None, Some("C"), Some("Other")).arc(),
        base("4", None, Some("C"), None).arc(),
    ];
    let keys = album_keys(&tracks);
    let listed = LibraryCatalog::build(&tracks, None).albums;
    assert_eq!(keys.get(&id("1")), keys.get(&id("2")));
    assert_ne!(keys.get(&id("3")), keys.get(&id("1")));
    assert_eq!(None, keys.get(&id("4")));
    for album in &listed {
        for member in &album.tracks {
            if member.album.is_some() {
                assert_eq!(Some(&album.key), keys.get(&member.id));
            }
        }
    }
}

#[test]
fn a_compilation_tagged_with_an_album_artist_is_one_album() {
    let catalog = build(&[
        TrackDescriptor {
            artwork_uri: s("art://1"),
            album_artist: s("Various Artists"),
            ..base("1", Some("a"), Some("Queen"), Some("Hits 1985"))
        },
        TrackDescriptor {
            artwork_uri: s("art://2"),
            album_artist: s("Various Artists"),
            ..base("2", Some("b"), Some("ABBA"), Some("Hits 1985"))
        },
        TrackDescriptor {
            album_artist: s("Various Artists"),
            ..base("3", Some("c"), Some("Sade"), Some("Hits 1985"))
        },
    ]);
    assert_eq!(1, catalog.albums.len());
    assert_eq!(s("Various Artists"), catalog.albums[0].artist);
    assert_eq!(3, catalog.albums[0].tracks.len());
}

#[test]
fn the_album_artist_is_the_albums_subtitle_over_a_featured_credit() {
    let catalog = build(&[
        TrackDescriptor {
            album_artist: s("Singer"),
            ..base("1", Some("a"), Some("Singer feat. Guest"), Some("Record"))
        },
        TrackDescriptor {
            album_artist: s("Singer"),
            ..base("2", Some("b"), Some("Singer"), Some("Record"))
        },
    ]);
    assert_eq!(1, catalog.albums.len());
    assert_eq!(s("Singer"), catalog.albums[0].artist);
}

#[test]
fn without_album_artists_grouping_and_keys_are_unchanged() {
    let tracks = vec![
        TrackDescriptor {
            artwork_uri: s("art://1"),
            ..base("1", Some("b"), Some("Queen"), Some("Greatest Hits"))
        },
        TrackDescriptor {
            artwork_uri: s("art://2"),
            ..base("2", Some("c"), Some("ABBA"), Some("Greatest Hits"))
        },
        base("3", Some("d"), Some("X"), Some("Demo")),
    ];
    let plain = build(&tracks);
    let tagged: Vec<TrackDescriptor> = tracks
        .iter()
        .map(|t| TrackDescriptor {
            album_artist: t.artist.clone(),
            ..t.clone()
        })
        .collect();
    assert_eq!(album_keys_of(&plain), album_keys_of(&build(&tagged)));
    assert_eq!(3, plain.albums.len());
}

/// A song whose cover LatentJam saved on Android: its own cover, and its album's kept beside it.
fn with_own_cover(t: &TrackDescriptor, uri: Option<&str>) -> TrackDescriptor {
    TrackDescriptor {
        artwork_uri: uri.map(str::to_string),
        album_artwork_uri: t.artwork_uri.clone(),
        ..t.clone()
    }
}

#[test]
fn one_songs_own_cover_does_not_split_its_album_in_any_grouping() {
    let art = |id: &str, title: &str, artist: &str, album: &str, uri: &str| TrackDescriptor {
        artwork_uri: s(uri),
        ..base(id, Some(title), Some(artist), Some(album))
    };
    let shapes = vec![
        (
            "one artist",
            vec![
                art("1", "a", "Queen", "Hits", "art://1"),
                art("2", "b", "Queen", "Hits", "art://1"),
                art("3", "c", "Queen", "Hits", "art://1"),
            ],
        ),
        (
            "same title, several artists",
            vec![
                art("1", "a", "Queen", "Hits 1985", "art://9"),
                art("2", "b", "ABBA", "Hits 1985", "art://9"),
                art("3", "c", "Sade", "Hits 1985", "art://9"),
            ],
        ),
    ];
    for (shape, tracks) in shapes {
        let before = build(&tracks);
        assert_eq!(1, before.albums.len(), "{shape}");
        for cover in [Some("file:///data/files/track-covers/0a1b2c3d.jpg"), None] {
            let changed: Vec<TrackDescriptor> = tracks
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    if i == 1 {
                        with_own_cover(t, cover)
                    } else {
                        t.clone()
                    }
                })
                .collect();
            let after = build(&changed);
            assert_eq!(
                album_keys_of(&before),
                album_keys_of(&after),
                "{shape}, cover {cover:?}"
            );
            assert_eq!(
                album_members(&before),
                album_members(&after),
                "{shape}, cover {cover:?}"
            );
        }
    }
}

#[test]
fn songs_carrying_covers_of_their_own_group_exactly_as_their_albums_cover_did() {
    let shapes: Vec<Vec<(&str, Option<&str>)>> = vec![
        vec![
            ("Queen", Some("Hits")),
            ("Queen", Some("Hits")),
            ("ABBA", Some("Hits")),
        ],
        vec![
            ("Queen", Some("Hits 1985")),
            ("ABBA", Some("Hits 1985")),
            ("Sade", Some("Hits 1985")),
        ],
        vec![("Queen", None), ("ABBA", None), ("Sade", None)],
    ];
    for shape in shapes {
        let by_album_cover: Vec<TrackDescriptor> = shape
            .iter()
            .enumerate()
            .map(|(i, (artist, album))| TrackDescriptor {
                // Kotlin interpolates a null album as "null".
                artwork_uri: Some(format!("art://album-{}", album.unwrap_or("null"))),
                ..base(
                    &(i + 1).to_string(),
                    Some(&format!("t{i}")),
                    Some(artist),
                    *album,
                )
            })
            .collect();
        let by_own_cover: Vec<TrackDescriptor> = by_album_cover
            .iter()
            .map(|t| TrackDescriptor {
                artwork_uri: Some(format!("art://song-{}", t.id.0)),
                album_artwork_uri: t.artwork_uri.clone(),
                ..t.clone()
            })
            .collect();
        let before = build(&by_album_cover);
        let after = build(&by_own_cover);
        assert_eq!(album_keys_of(&before), album_keys_of(&after), "{shape:?}");
        assert_eq!(album_members(&before), album_members(&after), "{shape:?}");
    }
}

#[test]
fn an_album_of_songs_with_own_covers_shows_its_first_tracks_cover() {
    let catalog = build(&[
        TrackDescriptor {
            artwork_uri: s("art://song-1"),
            track_number: Some(2),
            album_artwork_uri: s("art://album"),
            ..base("1", Some("a"), Some("Queen"), Some("Hits"))
        },
        TrackDescriptor {
            artwork_uri: s("art://song-2"),
            track_number: Some(1),
            album_artwork_uri: s("art://album"),
            ..base("2", Some("b"), Some("Queen"), Some("Hits"))
        },
    ]);
    assert_eq!(1, catalog.albums.len());
    assert_eq!(s("art://song-2"), catalog.albums[0].artwork_uri);
}

#[test]
fn an_album_whose_first_song_has_its_own_cover_shows_that_cover() {
    let first = TrackDescriptor {
        artwork_uri: s("art://1"),
        ..base("1", Some("a"), Some("Queen"), Some("Hits"))
    };
    let catalog = build(&[
        with_own_cover(&first, Some("file:///data/files/track-covers/0a1b2c3d.jpg")),
        TrackDescriptor {
            artwork_uri: s("art://1"),
            ..base("2", Some("b"), Some("Queen"), Some("Hits"))
        },
    ]);
    assert_eq!(1, catalog.albums.len());
    assert_eq!(
        s("file:///data/files/track-covers/0a1b2c3d.jpg"),
        catalog.albums[0].artwork_uri
    );
}

#[test]
fn groups_albums_by_artwork_uri_keeping_same_named_albums_apart() {
    let catalog = build(&[
        TrackDescriptor {
            artwork_uri: s("art://1"),
            ..base("1", Some("b"), Some("Queen"), Some("Greatest Hits"))
        },
        TrackDescriptor {
            artwork_uri: s("art://1"),
            ..base("2", Some("a"), Some("Queen"), Some("Greatest Hits"))
        },
        TrackDescriptor {
            artwork_uri: s("art://2"),
            ..base("3", Some("c"), Some("ABBA"), Some("Greatest Hits"))
        },
    ]);
    assert_eq!(2, catalog.albums.len());
    let queen = catalog
        .albums
        .iter()
        .find(|a| a.artist.as_deref() == Some("Queen"))
        .unwrap();
    assert_eq!(title_strs(&queen.tracks), strings(&["a", "b"]));
}

fn in_folder(
    id: &str,
    title: &str,
    artist: Option<&str>,
    album: &str,
    art: Option<&str>,
    folder: Option<&str>,
) -> TrackDescriptor {
    TrackDescriptor {
        artwork_uri: art.map(str::to_string),
        folder_path: folder.map(str::to_string),
        ..base(id, Some(title), artist, Some(album))
    }
}

#[test]
fn a_coverless_album_is_not_joined_to_another_artists_album_of_the_same_title() {
    let catalog = build(&[
        in_folder(
            "1",
            "a",
            Some("Queen"),
            "Greatest Hits",
            Some("art://q"),
            Some("Music/Queen"),
        ),
        in_folder(
            "2",
            "b",
            Some("Queen"),
            "Greatest Hits",
            Some("art://q"),
            Some("Music/Queen"),
        ),
        in_folder(
            "3",
            "c",
            Some("ABBA"),
            "Greatest Hits",
            None,
            Some("Music/ABBA"),
        ),
        in_folder(
            "4",
            "d",
            Some("ABBA"),
            "Greatest Hits",
            None,
            Some("Music/ABBA"),
        ),
    ]);
    assert_eq!(2, catalog.albums.len());
    let artists: HashSet<String> = catalog
        .albums
        .iter()
        .filter_map(|a| a.artist.clone())
        .collect();
    assert_eq!(set(&["Queen", "ABBA"]), artists);
    let abba = catalog
        .albums
        .iter()
        .find(|a| a.artist.as_deref() == Some("ABBA"))
        .unwrap();
    assert_eq!(title_strs(&abba.tracks), strings(&["c", "d"]));
}

#[test]
fn a_compilation_keeps_its_one_coverless_track() {
    let catalog = build(&[
        in_folder(
            "1",
            "a",
            Some("One"),
            "Summer Mix",
            Some("art://mix"),
            Some("Music/Summer Mix"),
        ),
        in_folder(
            "2",
            "b",
            Some("Two"),
            "Summer Mix",
            Some("art://mix"),
            Some("Music/Summer Mix"),
        ),
        in_folder(
            "3",
            "c",
            Some("Three"),
            "Summer Mix",
            None,
            Some("Music/Summer Mix"),
        ),
    ]);
    assert_eq!(1, catalog.albums.len());
    assert_eq!(3, catalog.albums[0].tracks.len());
    let two_discs = build(&[
        in_folder(
            "1",
            "a",
            Some("One"),
            "Summer Mix",
            Some("art://mix"),
            Some("Music/Summer Mix/CD1"),
        ),
        in_folder(
            "2",
            "b",
            Some("Two"),
            "Summer Mix",
            Some("art://mix"),
            Some("Music/Summer Mix/CD1"),
        ),
        in_folder(
            "3",
            "c",
            Some("Three"),
            "Summer Mix",
            None,
            Some("Music/Summer Mix/CD2"),
        ),
        in_folder(
            "4",
            "d",
            Some("Four"),
            "Summer Mix",
            None,
            Some("Music/Summer Mix/CD2"),
        ),
    ]);
    assert_eq!(1, two_discs.albums.len());
}

#[test]
fn a_guests_coverless_track_in_the_albums_folder_stays_in_the_album() {
    let catalog = build(&[
        in_folder(
            "1",
            "a",
            Some("Queen"),
            "Jazz",
            Some("art://j"),
            Some("Music/Jazz"),
        ),
        in_folder(
            "2",
            "b",
            Some("Queen"),
            "Jazz",
            Some("art://j"),
            Some("Music/Jazz"),
        ),
        in_folder(
            "3",
            "c",
            Some("Queen & David Bowie"),
            "Jazz",
            None,
            Some("Music/Jazz"),
        ),
        in_folder("4", "d", None, "Jazz", None, Some("Music/Elsewhere")),
    ]);
    assert_eq!(1, catalog.albums.len());
}

#[test]
fn a_compilation_whose_one_covered_track_is_by_one_artist_stays_whole() {
    let catalog = build(&[
        in_folder(
            "1",
            "a",
            Some("One"),
            "Summer Mix",
            Some("art://mix"),
            Some("Music/Summer Mix"),
        ),
        in_folder(
            "2",
            "b",
            Some("Two"),
            "Summer Mix",
            None,
            Some("Music/Summer Mix"),
        ),
        in_folder(
            "3",
            "c",
            Some("Three"),
            "Summer Mix",
            None,
            Some("Music/Summer Mix"),
        ),
    ]);
    assert_eq!(1, catalog.albums.len());
}

#[test]
fn tracks_that_name_no_album_are_no_album_but_stay_everywhere_else() {
    let tracks = vec![
        TrackDescriptor {
            genre: s("Rock"),
            folder_path: s("Music"),
            artwork_uri: s("cover-1"),
            ..base("1", Some("One"), Some("X"), None)
        },
        TrackDescriptor {
            genre: s("Rock"),
            folder_path: s("Music"),
            artwork_uri: s("cover-2"),
            ..base("2", Some("Two"), Some("X"), None)
        },
        TrackDescriptor {
            folder_path: s("Music"),
            ..base("3", Some("Three"), Some("Y"), None)
        },
        TrackDescriptor {
            folder_path: s("Music"),
            ..base("4", Some("Four"), Some("X"), Some("Real"))
        },
    ];
    let catalog = build(&tracks);
    assert_eq!(
        vec![s("Real")],
        catalog
            .albums
            .iter()
            .map(|a| a.title.clone())
            .collect::<Vec<_>>()
    );
    let expected: HashMap<TrackId, String> = [(id("4"), catalog.albums[0].key.clone())].into();
    assert_eq!(expected, album_keys(&catalog.songs));
    assert_eq!(set(&["1", "2", "3", "4"]), id_set(&catalog.songs));
    let x = catalog
        .artists
        .iter()
        .find(|a| a.name.as_deref() == Some("X"))
        .unwrap();
    assert_eq!(set(&["1", "2", "4"]), id_set(&x.tracks));
    assert_eq!(1, x.album_count);
    let y = catalog
        .artists
        .iter()
        .find(|a| a.name.as_deref() == Some("Y"))
        .unwrap();
    assert_eq!(0, y.album_count);
    let rock = catalog
        .genres
        .iter()
        .find(|g| g.name.as_deref() == Some("Rock"))
        .unwrap();
    assert_eq!(set(&["1", "2"]), id_set(&rock.tracks));
    assert_eq!(1, catalog.folders.len());
    assert_eq!(
        set(&["1", "2", "3", "4"]),
        id_set(&catalog.folders[0].tracks)
    );
}

#[test]
fn artworkless_tracks_fall_back_to_album_artist_key() {
    let catalog = build(&[
        base("1", None, Some("X"), Some("Demo")),
        base("2", None, Some("X"), Some("Demo")),
        base("3", None, Some("Y"), Some("Demo")),
    ]);
    assert_eq!(2, catalog.albums.len());
}

#[test]
fn mojibake_repaired_artist_names_do_not_split_an_album_in_two() {
    let catalog = build(&[
        base(
            "1",
            Some("A"),
            Some(&TextRepair::repair("Grüße")),
            Some("Live"),
        ),
        base(
            "2",
            Some("B"),
            Some(&TextRepair::repair("GrÃ¼ÃŸe")),
            Some("Live"),
        ),
    ]);
    assert_eq!(1, catalog.albums.len());
    assert_eq!(title_strs(&catalog.albums[0].tracks), strings(&["A", "B"]));
}

#[test]
fn per_track_artwork_cache_uris_do_not_duplicate_one_artists_album() {
    let catalog = build(&[
        TrackDescriptor {
            artwork_uri: s("file://art-1"),
            ..base("1", Some("A"), Some("GSPD"), Some("Leningrad Electroclub"))
        },
        TrackDescriptor {
            artwork_uri: s("file://art-2"),
            ..base("2", Some("B"), Some("GSPD"), Some("Leningrad Electroclub"))
        },
    ]);
    assert_eq!(1, catalog.albums.len());
    assert_eq!(title_strs(&catalog.albums[0].tracks), strings(&["A", "B"]));
}

#[test]
fn invisible_formatting_and_whitespace_do_not_duplicate_an_album() {
    let catalog = build(&[
        base("1", None, Some("Artist"), Some("My  Album")),
        base("2", None, Some("Artist"), Some(" My\u{200B} Album ")),
    ]);
    assert_eq!(1, catalog.albums.len());
}

#[test]
fn album_metadata_containing_the_old_delimiter_cannot_collide() {
    let catalog = build(&[
        base("left", None, Some("c"), Some("a::b")),
        base("right", None, Some("b::c"), Some("a")),
    ]);
    assert_eq!(2, catalog.albums.len());
    let groups: Vec<HashSet<String>> = catalog.albums.iter().map(|a| id_set(&a.tracks)).collect();
    assert!(groups.contains(&set(&["left"])));
    assert!(groups.contains(&set(&["right"])));
}

#[test]
fn artists_carry_track_and_album_counts() {
    let catalog = build(&[
        TrackDescriptor {
            artwork_uri: s("art://1"),
            ..base("1", None, Some("Queen"), Some("A"))
        },
        TrackDescriptor {
            artwork_uri: s("art://2"),
            ..base("2", None, Some("Queen"), Some("B"))
        },
        TrackDescriptor {
            artwork_uri: s("art://3"),
            ..base("3", None, Some("abba"), Some("C"))
        },
    ]);
    let names: Vec<Option<String>> = catalog.artists.iter().map(|a| a.name.clone()).collect();
    assert_eq!(vec![s("abba"), s("Queen")], names, "case-insensitive sort");
    assert_eq!(
        2,
        catalog
            .artists
            .iter()
            .find(|a| a.name.as_deref() == Some("Queen"))
            .unwrap()
            .album_count
    );
}

#[test]
fn genres_bucket_nulls_last() {
    let catalog = build(&[
        TrackDescriptor {
            genre: s("Rock"),
            ..d("1")
        },
        TrackDescriptor {
            genre: s("Ambient"),
            ..d("2")
        },
        d("3"),
    ]);
    let names: Vec<Option<String>> = catalog.genres.iter().map(|g| g.name.clone()).collect();
    assert_eq!(vec![s("Ambient"), s("Rock"), None], names);
    assert_eq!(1, catalog.genres.last().unwrap().tracks.len());
}

#[test]
fn folders_use_the_full_path_as_identity_and_the_last_segment_as_label() {
    let catalog = build(&[
        TrackDescriptor {
            folder_path: s("Music/Telegram"),
            ..base("1", Some("B"), None, None)
        },
        TrackDescriptor {
            folder_path: s("Downloads/Telegram"),
            ..base("2", Some("A"), None, None)
        },
        base("3", Some("C"), None, None),
    ]);
    let names: Vec<&str> = catalog.folders.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(vec!["Music", "Telegram", "Telegram"], names);
    let paths: Vec<&str> = catalog.folders.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(vec!["Music", "Downloads/Telegram", "Music/Telegram"], paths);
    let downloads = catalog
        .folders
        .iter()
        .find(|f| f.path == "Downloads/Telegram")
        .unwrap();
    assert_eq!(title_strs(&downloads.tracks), strings(&["A"]));
}

fn artist_names(catalog: &LibraryCatalog) -> Vec<Option<String>> {
    catalog.artists.iter().map(|a| a.name.clone()).collect()
}

#[test]
fn a_collaboration_belongs_to_every_credited_artist() {
    let catalog = build(&[
        TrackDescriptor {
            artists: strings(&["Gorillaz", "Bootie Brown"]),
            ..base(
                "1",
                Some("Dirty Harry"),
                Some("Gorillaz feat. Bootie Brown"),
                None,
            )
        },
        TrackDescriptor {
            artists: strings(&["Gorillaz"]),
            ..base("2", Some("Feel Good Inc"), Some("Gorillaz"), None)
        },
    ]);
    let names = artist_names(&catalog);
    assert!(names.contains(&s("Gorillaz")), "{names:?}");
    assert!(names.contains(&s("Bootie Brown")), "{names:?}");
    let gorillaz = catalog
        .artists
        .iter()
        .find(|a| a.name.as_deref() == Some("Gorillaz"))
        .unwrap();
    assert_eq!(2, gorillaz.tracks.len());
}

#[test]
fn a_semicolon_joined_display_string_is_a_list_by_convention() {
    let catalog = build(&[base(
        "1",
        Some("Dreaming"),
        Some("William Davies; Edward Nutbrown"),
        None,
    )]);
    let names = artist_names(&catalog);
    assert!(
        names.contains(&s("William Davies")) && names.contains(&s("Edward Nutbrown")),
        "{names:?}"
    );
}

#[test]
fn a_collaboration_credit_is_listed_under_every_artist_it_names() {
    let tracks = vec![
        base(
            "1",
            Some("The Pink Phantom"),
            Some("Gorillaz, Elton John"),
            None,
        )
        .arc(),
        base("2", Some("Feel Good Inc"), Some("Gorillaz"), None).arc(),
    ];
    let known = |_: &str| false;
    let catalog = LibraryCatalog::build(&tracks, Some(&known));
    assert_eq!(vec![s("Elton John"), s("Gorillaz")], artist_names(&catalog));
    let gorillaz = catalog
        .artists
        .iter()
        .find(|a| a.name.as_deref() == Some("Gorillaz"))
        .unwrap();
    assert_eq!(2, gorillaz.tracks.len());
}

#[test]
fn a_band_the_artist_list_knows_keeps_its_comma() {
    let tracks = vec![base("1", Some("Song"), Some("Crosby, Stills & Nash"), None).arc()];
    let known = |name: &str| name == "Crosby, Stills & Nash";
    let catalog = LibraryCatalog::build(&tracks, Some(&known));
    assert_eq!(vec![s("Crosby, Stills & Nash")], artist_names(&catalog));
}

#[test]
fn a_lone_display_string_stays_whole_without_tag_facts() {
    let catalog = build(&[base("1", Some("Song"), Some("Crosby, Stills & Nash"), None)]);
    assert_eq!(vec![s("Crosby, Stills & Nash")], artist_names(&catalog));
}

#[test]
fn coverless_albums_in_root_folders_or_on_another_volume_stay_separate_from_a_covered_namesake() {
    let root = build(&[
        in_folder(
            "1",
            "a",
            Some("Queen"),
            "Greatest Hits",
            Some("art://q"),
            None,
        ),
        in_folder("2", "b", Some("ABBA"), "Greatest Hits", None, None),
    ]);
    assert_eq!(2, root.albums.len());
    let cross_volume = build(&[
        TrackDescriptor {
            storage_volume: s("external_primary"),
            ..in_folder(
                "1",
                "a",
                Some("Queen"),
                "Greatest Hits",
                Some("art://q"),
                Some("Music/Hits"),
            )
        },
        TrackDescriptor {
            storage_volume: s("abcd-1234"),
            ..in_folder(
                "2",
                "b",
                Some("ABBA"),
                "Greatest Hits",
                None,
                Some("Music/Hits"),
            )
        },
    ]);
    assert_eq!(2, cross_volume.albums.len());
}

// Kotlin: AlbumTitleSpacesTest.kt (0.9.9)
#[test]
fn a_title_with_a_no_break_space_is_the_same_album_as_with_a_plain_space() {
    let of = |id: &str, album: &str| base(id, Some(id), Some("The Beatles"), Some(album));
    let one = build(&[
        of("1", "Abbey Road"),
        of("2", "Abbey\u{A0}Road"),
        of("3", "Abbey\u{202F}Road"),
        of("4", "Abbey\u{2007}Road"),
        of("5", "Abbey \u{A0} Road"),
    ]);
    assert_eq!(album_members(&one).len(), 1);
    assert_eq!(album_members(&one)[0].len(), 5);
    let apart = build(&[
        of("1", "Abbey Road"),
        of("2", "Abbey\u{A0}Roads"),
        of("3", "AbbeyRoad"),
    ]);
    assert_eq!(apart.albums.len(), 3);
}
