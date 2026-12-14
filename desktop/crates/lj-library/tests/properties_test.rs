// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Properties no Kotlin test states but every caller relies on: comparators are total orders,
// sorts are stable and idempotent, folding is idempotent, and both stores read back what they
// wrote. Inputs come from a small seeded generator, so a failure names a reproducible case.

use std::cmp::Ordering;
use std::sync::Arc;

use lj_library::import_scan_cache::{self, ImportScanEntry, ImportedFileTags};
use lj_library::playlist::PlaylistSerializer;
use lj_library::{
    album_sorting, alphabet_fold, catalog, kt, natural_order, song_sorting, AlbumSort,
    LibraryCatalog, Playlist, SongSort, SongSortDirection, Track, TrackDescriptor,
};

/// xorshift64*: deterministic and dependency-free.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }

    fn text(&mut self) -> String {
        const PIECES: &[&str] = &[
            "0", "1", "9", "10", "007", "a", "B", "é", "É", "ё", "Ё", "ß", "İ", "Σ", "ς", "😀",
            "\u{E000}", "\u{FFFF}", "٣", "２", "Ⅻ", " ", "  ", "-", ".", "(", "The ", "a ", "東",
            "가", "\u{301}", "µ",
        ];
        let len = self.below(6);
        (0..len).map(|_| self.pick(PIECES)).collect()
    }

    fn option_text(&mut self) -> Option<String> {
        (!self.chance(15)).then(|| self.text())
    }
}

fn sign(o: Ordering) -> i8 {
    o as i8
}

/// A comparator is a total order: reflexive, antisymmetric, and transitive. Transitivity is
/// checked on every triple of a small sample (n³ but n stays small).
fn assert_total_order<T: std::fmt::Debug>(
    name: &str,
    items: &[T],
    cmp: impl Fn(&T, &T) -> Ordering,
) {
    for a in items {
        assert_eq!(
            Ordering::Equal,
            cmp(a, a),
            "{name}: {a:?} not equal to itself"
        );
        for b in items {
            assert_eq!(
                sign(cmp(a, b)),
                -sign(cmp(b, a)),
                "{name}: {a:?} / {b:?} not antisymmetric"
            );
        }
    }
    for a in items {
        for b in items {
            if cmp(a, b) == Ordering::Greater {
                continue;
            }
            for c in items {
                if cmp(b, c) != Ordering::Greater {
                    assert_ne!(
                        Ordering::Greater,
                        cmp(a, c),
                        "{name}: {a:?} <= {b:?} <= {c:?} but {a:?} > {c:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn utf16_compare_is_utf16_unit_order() {
    let mut rng = Rng(1);
    for _ in 0..20_000 {
        let (a, b) = (rng.text(), rng.text());
        let expected = a.encode_utf16().cmp(b.encode_utf16());
        assert_eq!(expected, kt::compare_utf16(&a, &b), "{a:?} vs {b:?}");
    }
}

#[test]
fn natural_order_is_a_total_order() {
    let mut rng = Rng(2);
    for _ in 0..20 {
        let items: Vec<String> = (0..40).map(|_| rng.text()).collect();
        assert_total_order("compare_natural", &items, |a, b| {
            natural_order::compare_natural(a, b)
        });
    }
}

fn random_track(rng: &mut Rng, index: usize) -> Track {
    const NAMES: &[&str] = &[
        "A", "a", "The B", "b", "Élan", "elan", "10", "9", "😀", "", "Кино",
    ];
    const FOLDERS: &[&str] = &[
        "Music",
        "Music/A",
        "Music/a",
        "Music/A/B",
        "",
        "x/10",
        "x/9",
    ];
    let mut t = TrackDescriptor::new(format!("t{index}"));
    t.title = (!rng.chance(10)).then(|| rng.pick(NAMES).to_string());
    t.artist = (!rng.chance(10)).then(|| rng.pick(NAMES).to_string());
    t.album = (!rng.chance(20)).then(|| rng.pick(NAMES).to_string());
    t.folder_path = (!rng.chance(10)).then(|| rng.pick(FOLDERS).to_string());
    t.file_name = (!rng.chance(20)).then(|| format!("{} {}.flac", rng.below(12), rng.pick(NAMES)));
    t.track_number = (!rng.chance(30)).then(|| rng.below(12) as i32);
    t.disc_number = (!rng.chance(60)).then(|| rng.below(3) as i32);
    t.year = (!rng.chance(30)).then(|| 1990 + rng.below(4) as i32);
    t.added_at_ms = (!rng.chance(15)).then(|| rng.below(5) as i64);
    t.modified_at_ms = (!rng.chance(15)).then(|| rng.below(5) as i64);
    t.storage_volume = rng.chance(30).then(|| "sd".to_string());
    Arc::new(t)
}

fn library(rng: &mut Rng, size: usize) -> Vec<Track> {
    (0..size).map(|i| random_track(rng, i)).collect()
}

#[test]
fn folder_track_order_is_a_total_order() {
    let mut rng = Rng(3);
    for _ in 0..10 {
        let tracks = library(&mut rng, 30);
        assert_total_order("folder_track_order", &tracks, |a, b| {
            catalog::folder_track_order(a, b)
        });
    }
}

fn ids(tracks: &[Track]) -> Vec<String> {
    tracks.iter().map(|t| t.id.0.clone()).collect()
}

#[test]
fn song_sorts_are_idempotent_and_stable() {
    let mut rng = Rng(4);
    for _ in 0..30 {
        let tracks = library(&mut rng, 40);
        for by in SongSort::ALL {
            for direction in [SongSortDirection::Ascending, SongSortDirection::Descending] {
                let once = song_sorting::sort(&tracks, by, direction);
                let twice = song_sorting::sort(&once, by, direction);
                assert_eq!(
                    ids(&once),
                    ids(&twice),
                    "{by:?} {direction:?} not idempotent"
                );
                let sections: Vec<String> = song_sorting::sections(&tracks, by, direction)
                    .iter()
                    .flat_map(|s| ids(&s.tracks))
                    .collect();
                assert_eq!(
                    ids(&once),
                    sections,
                    "{by:?} {direction:?}: sections reorder the list"
                );
            }
        }
    }
    // Tracks that tie on every key keep the order they came in, whichever the direction.
    let twins: Vec<Track> = (0..6)
        .map(|i| {
            let mut t = TrackDescriptor::new(format!("twin{i}"));
            t.title = Some("Same".to_string());
            t.artist = Some("Same".to_string());
            Arc::new(t)
        })
        .collect();
    for by in [SongSort::Title, SongSort::Artist] {
        for direction in [SongSortDirection::Ascending, SongSortDirection::Descending] {
            assert_eq!(
                ids(&twins),
                ids(&song_sorting::sort(&twins, by, direction)),
                "{by:?} {direction:?}"
            );
        }
    }
}

/// The orders worked out together ([`song_sorting::SongOrders`]) are the ones `sections` gives,
/// bucket for bucket and track for track, for every sort and direction: on the small name set
/// (many ties, missing names, articles, marked letters) and on the generator's free text.
#[test]
fn precomputed_song_orders_equal_sections() {
    let mut rng = Rng(11);
    let mut lists: Vec<Vec<Track>> = vec![Vec::new()];
    for size in [1, 2, 7, 40, 300] {
        for _ in 0..4 {
            lists.push(library(&mut rng, size));
        }
    }
    for size in [5, 60, 500] {
        let free: Vec<Track> = (0..size)
            .map(|i| {
                let mut t = TrackDescriptor::new(format!("f{i}"));
                t.title = rng.option_text();
                t.artist = rng.option_text();
                t.added_at_ms = (!rng.chance(20)).then(|| rng.below(7) as i64);
                t.modified_at_ms = (!rng.chance(20)).then(|| rng.below(7) as i64 - 3);
                Arc::new(t)
            })
            .collect();
        lists.push(free);
    }
    for tracks in &lists {
        let orders = song_sorting::SongOrders::new(tracks);
        for by in SongSort::ALL {
            for direction in SongSortDirection::ALL {
                let want: Vec<(String, Vec<String>)> =
                    song_sorting::sections(tracks, by, direction)
                        .into_iter()
                        .map(|s| (s.bucket, ids(&s.tracks)))
                        .collect();
                let got: Vec<(String, Vec<String>)> = orders
                    .sections(by, direction)
                    .iter()
                    .map(|(b, list)| {
                        (
                            b.clone(),
                            list.iter()
                                .map(|&i| tracks[i as usize].id.0.clone())
                                .collect(),
                        )
                    })
                    .collect();
                assert_eq!(want, got, "{by:?} {direction:?}, {} tracks", tracks.len());
            }
        }
    }
}

#[test]
fn album_sorts_are_idempotent_and_order_independent() {
    let mut rng = Rng(5);
    for _ in 0..30 {
        let tracks = library(&mut rng, 40);
        let albums = LibraryCatalog::build(&tracks, None).albums;
        let mut reversed = albums.clone();
        reversed.reverse();
        for by in AlbumSort::ALL {
            for direction in [SongSortDirection::Ascending, SongSortDirection::Descending] {
                let keys = |list: &[lj_library::AlbumGroup]| -> Vec<String> {
                    album_sorting::sort(list, by, direction)
                        .iter()
                        .map(|a| a.key.clone())
                        .collect()
                };
                let once = album_sorting::sort(&albums, by, direction);
                assert_eq!(
                    keys(&albums),
                    keys(&once),
                    "{by:?} {direction:?} not idempotent"
                );
                // The order is total (it ends on the unique key), so input order cannot matter.
                assert_eq!(
                    keys(&albums),
                    keys(&reversed),
                    "{by:?} {direction:?} depends on input order"
                );
            }
        }
    }
}

#[test]
fn catalog_files_every_track_once_in_songs_and_folders() {
    let mut rng = Rng(6);
    for _ in 0..30 {
        let tracks = library(&mut rng, 50);
        let c = LibraryCatalog::build(&tracks, None);
        let mut songs = ids(&c.songs);
        let mut in_folders: Vec<String> = c.folders.iter().flat_map(|f| ids(&f.tracks)).collect();
        let mut all = ids(&tracks);
        songs.sort();
        in_folders.sort();
        all.sort();
        assert_eq!(all, songs);
        assert_eq!(all, in_folders);
        let in_albums: usize = c.albums.iter().map(|a| a.tracks.len()).sum();
        assert_eq!(
            tracks
                .iter()
                .filter(|t| catalog::has_album_title(t))
                .count(),
            in_albums
        );
    }
}

#[test]
fn alphabet_fold_is_idempotent() {
    let mut rng = Rng(7);
    for _ in 0..20_000 {
        let text = rng.text();
        let once = alphabet_fold::fold(&text).unwrap_or_else(|| text.clone());
        let twice = alphabet_fold::fold(&once).unwrap_or_else(|| once.clone());
        assert_eq!(once, twice, "{text:?}");
    }
}

#[test]
fn playlist_lines_read_back_what_was_written() {
    let mut rng = Rng(8);
    for _ in 0..5_000 {
        let id_list = |rng: &mut Rng| -> Vec<String> {
            (0..rng.below(5))
                .map(|_| {
                    format!(
                        "{}{}",
                        rng.pick(&["a", "Кино", "b,\u{1f}", "😀"]),
                        rng.below(3)
                    )
                })
                .collect()
        };
        let p = Playlist {
            id: format!("p{}{}", rng.below(9), rng.text()),
            name: rng.text(),
            track_ids: id_list(&mut rng),
            created_at_ms: rng.next() as i64 >> 1,
            include_in_smart: rng.chance(50),
            custom_artwork_ref: rng.chance(50).then(|| format!("c{}.jpg", rng.below(9))),
            added_track_ids: Vec::new(),
        };
        let p = Playlist {
            added_track_ids: p.track_ids.clone(),
            ..p
        };
        let line = PlaylistSerializer::serialize(&p);
        assert!(!line.contains('\n'), "{line:?}");
        assert_eq!(
            Some(p.clone()),
            PlaylistSerializer::parse(&line),
            "{line:?}"
        );
    }
}

#[test]
fn scan_cache_reads_back_what_was_written_and_rejects_any_flipped_byte() {
    let mut rng = Rng(9);
    for round in 0..300 {
        let entries: Vec<ImportScanEntry> = (0..rng.below(4))
            .map(|_| ImportScanEntry {
                relative_path: format!("{}.mp3", rng.text()),
                size_bytes: rng.next() as i64,
                modified_at_ms: rng.next() as i64,
                added_at_ms: rng.chance(50).then(|| rng.next() as i64),
                tags: ImportedFileTags {
                    title: rng.option_text(),
                    artist: rng.option_text(),
                    album: rng.option_text(),
                    genre: rng.option_text(),
                    duration_ms: rng.chance(50).then(|| rng.next() as i64),
                    year: rng.chance(50).then(|| rng.next() as i32),
                    track_number: rng.chance(50).then(|| rng.below(99) as i32),
                    disc_number: rng.chance(50).then(|| rng.below(9) as i32),
                    album_artist: rng.option_text(),
                    cover_file: rng.option_text(),
                },
            })
            .collect();
        let build = format!("b{round}");
        let bytes = import_scan_cache::encode(&build, &entries);
        assert_eq!(
            Some(entries.clone()),
            import_scan_cache::decode(&build, &bytes)
        );
        assert_eq!(None, import_scan_cache::decode("other", &bytes));
        let mut broken = bytes.clone();
        let at = rng.below(broken.len());
        broken[at] ^= 1 << rng.below(8);
        assert_eq!(
            None,
            import_scan_cache::decode(&build, &broken),
            "flip at {at} accepted"
        );
        assert_eq!(
            None,
            import_scan_cache::decode(&build, &bytes[..rng.below(bytes.len())])
        );
    }
}
