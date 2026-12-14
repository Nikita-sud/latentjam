// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/SortOrderContractTest.kt — the exact ordering over an
// adversarial corpus, pinned by three properties: a permutation, non-decreasing keys, and ties
// in input order.

mod common;

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use common::*;
use lj_library::kt;
use lj_library::song_sorting::{sections, sort, sort_key};
use lj_library::{LibraryCatalog, SongSort, Track, TrackDescriptor, TrackId};
use lj_tags::genre_tags;

fn corpus() -> Vec<Track> {
    let titles: [Option<&str>; 15] = [
        Some("Africa"),
        Some("africa"),
        Some("AFRICA"),
        Some("(I Just) Died in Your Arms"),
        Some("  leading space"),
        Some("Кафель"),
        Some("кафель"),
        Some("楽章"),
        Some("90"),
        Some("9mm"),
        Some("!!!"),
        Some(""),
        None,
        Some("Zebra"),
        Some("zebra"),
    ];
    let artists: [Option<&str>; 8] = [
        Some("ABBA"),
        Some("abba"),
        Some("Queen"),
        Some("queen"),
        None,
        Some("Пикник"),
        Some("  "),
        Some("Toto"),
    ];
    let mut out = Vec::new();
    let mut n = 0i64;
    for title in titles {
        for artist in artists {
            let id = format!("t{n}");
            n += 1;
            out.push(
                TrackDescriptor {
                    title: title.map(str::to_string),
                    artist: artist.map(str::to_string),
                    album: (n % 3 != 0).then(|| format!("Album {}", n % 7)),
                    genre: (n % 5 != 0).then(|| format!("Genre {}", n % 4)),
                    folder_path: Some(format!("/music/dir{}", n % 3)),
                    artwork_uri: (n % 4 != 0).then(|| format!("art://{n}")),
                    added_at_ms: Some(n % 6),
                    ..d(&id)
                }
                .arc(),
            );
        }
    }
    out
}

fn assert_ordered_and_stable<T: Eq + Hash + std::fmt::Debug>(
    label: &str,
    original: &[T],
    sorted: &[T],
    key: impl Fn(&T) -> String,
) {
    assert_eq!(
        original.len(),
        sorted.len(),
        "{label}: sorting changed the element count"
    );
    let a: HashSet<&T> = original.iter().collect();
    let b: HashSet<&T> = sorted.iter().collect();
    assert_eq!(a, b, "{label}: sorting is not a permutation of the input");
    let mut position: HashMap<&T, usize> = HashMap::new();
    for (i, item) in original.iter().enumerate() {
        position.insert(item, i); // Kotlin's associate: the last index wins.
    }
    for i in 0..sorted.len().saturating_sub(1) {
        let (x, y) = (&sorted[i], &sorted[i + 1]);
        let (kx, ky) = (key(x), key(y));
        assert!(
            kt::le_utf16(&kx, &ky),
            "{label}: keys out of order at {i} — '{kx}' then '{ky}'"
        );
        if kx == ky {
            assert!(
                position[x] < position[y],
                "{label}: tie at {i} reordered — stability lost between '{kx}' entries"
            );
        }
    }
}

#[test]
fn title_sort_is_ordered_and_stable() {
    let corpus = corpus();
    let sorted = sort(
        &corpus,
        SongSort::Title,
        SongSort::Title.default_direction(),
    );
    assert_ordered_and_stable("TITLE", &corpus, &sorted, |t| sort_key(t.title.as_deref()));
}

#[test]
fn artist_sort_is_ordered_and_stable() {
    let corpus = corpus();
    let sorted = sort(
        &corpus,
        SongSort::Artist,
        SongSort::Artist.default_direction(),
    );
    assert_ordered_and_stable("ARTIST", &corpus, &sorted, |t| {
        format!(
            "{}\0{}",
            sort_key(t.artist.as_deref()),
            sort_key(t.title.as_deref())
        )
    });
}

#[test]
fn recent_sort_is_ordered_and_stable() {
    let corpus = corpus();
    let sorted = sort(
        &corpus,
        SongSort::Recent,
        SongSort::Recent.default_direction(),
    );
    assert_eq!(corpus.len(), sorted.len());
    let position: HashMap<&Track, usize> = corpus.iter().enumerate().map(|(i, t)| (t, i)).collect();
    for i in 0..sorted.len() - 1 {
        let a = sorted[i].added_at_ms.unwrap_or(0);
        let b = sorted[i + 1].added_at_ms.unwrap_or(0);
        assert!(a >= b, "RECENT: not descending at {i} — {a} then {b}");
        if a == b {
            let ta = sort_key(sorted[i].title.as_deref());
            let tb = sort_key(sorted[i + 1].title.as_deref());
            assert!(kt::le_utf16(&ta, &tb), "RECENT: titles out of order at {i}");
            if ta == tb {
                assert!(position[&sorted[i]] < position[&sorted[i + 1]]);
            }
        }
    }
}

#[test]
fn sections_flatten_back_to_sorted_order() {
    let corpus = corpus();
    for by in SongSort::ALL {
        let sorted: Vec<TrackId> = sort(&corpus, by, by.default_direction())
            .iter()
            .map(|t| t.id.clone())
            .collect();
        let flattened: Vec<TrackId> = sections(&corpus, by, by.default_direction())
            .iter()
            .flat_map(|s| s.tracks.iter().map(|t| t.id.clone()))
            .collect();
        assert_eq!(
            sorted, flattened,
            "{by:?}: bucketing changed the sorted row order"
        );
    }
}

#[test]
fn catalog_groups_are_ordered_and_stable() {
    let corpus = corpus();
    let catalog = LibraryCatalog::build(&corpus, None);
    // Groups are compared by position only: index them.
    let indices = |n: usize| (0..n).collect::<Vec<usize>>();
    let albums = indices(catalog.albums.len());
    assert_ordered_and_stable("albums", &albums, &albums, |&i| {
        let a = &catalog.albums[i];
        format!(
            "{} {}",
            if a.tracks.len() < 2 { 1 } else { 0 },
            sort_key(a.title.as_deref())
        )
    });
    let artists = indices(catalog.artists.len());
    assert_ordered_and_stable("artists", &artists, &artists, |&i| {
        sort_key(catalog.artists[i].name.as_deref())
    });
    let genres = indices(catalog.genres.len());
    assert_ordered_and_stable("genres", &genres, &genres, |&i| {
        sort_key(catalog.genres[i].name.as_deref())
    });
    let folders = indices(catalog.folders.len());
    assert_ordered_and_stable("folders", &folders, &folders, |&i| {
        let f = &catalog.folders[i];
        format!("{}\0{}", sort_key(Some(&f.name)), sort_key(Some(&f.path)))
    });

    assert_eq!(
        corpus.iter().filter(|t| t.album.is_some()).count(),
        catalog.albums.iter().map(|a| a.tracks.len()).sum::<usize>()
    );
    for album in &catalog.albums {
        assert_ordered_and_stable(
            &format!("album '{}' tracks", album.key),
            &album.tracks,
            &album.tracks,
            |t| sort_key(t.title.as_deref()),
        );
    }
    for artist in &catalog.artists {
        assert_ordered_and_stable(
            &format!("artist '{:?}' tracks", artist.name),
            &artist.tracks,
            &artist.tracks,
            |t| {
                t.title
                    .as_deref()
                    .map(kt::lowercase)
                    .unwrap_or_else(|| "\u{FFFF}".to_string())
            },
        );
    }
}

#[test]
fn catalog_grouping_is_unchanged_by_key_precomputation() {
    let corpus = corpus();
    let catalog = LibraryCatalog::build(&corpus, None);
    let mut expected_genres: HashMap<Option<String>, HashSet<TrackId>> = HashMap::new();
    for track in &corpus {
        let split = genre_tags::split(track.genre.as_deref());
        if split.is_empty() {
            expected_genres
                .entry(None)
                .or_default()
                .insert(track.id.clone());
        } else {
            for g in split {
                expected_genres
                    .entry(Some(kt::lowercase(&g)))
                    .or_default()
                    .insert(track.id.clone());
            }
        }
    }
    let actual_genres: HashMap<Option<String>, HashSet<TrackId>> = catalog
        .genres
        .iter()
        .map(|g| {
            (
                g.name.as_deref().map(kt::lowercase),
                g.tracks.iter().map(|t| t.id.clone()).collect(),
            )
        })
        .collect();
    assert_eq!(expected_genres, actual_genres);

    let mut expected_artists: HashMap<Option<String>, HashSet<TrackId>> = HashMap::new();
    for track in &corpus {
        expected_artists
            .entry(track.artist.as_deref().map(kt::lowercase))
            .or_default()
            .insert(track.id.clone());
    }
    let actual_artists: HashMap<Option<String>, HashSet<TrackId>> = catalog
        .artists
        .iter()
        .map(|g| {
            (
                g.name.as_deref().map(kt::lowercase),
                g.tracks.iter().map(|t| t.id.clone()).collect(),
            )
        })
        .collect();
    assert_eq!(expected_artists, actual_artists);
    let abba = catalog
        .artists
        .iter()
        .filter(|a| a.name.as_deref().map(kt::lowercase).as_deref() == Some("abba"))
        .count();
    assert_eq!(1, abba);
}
