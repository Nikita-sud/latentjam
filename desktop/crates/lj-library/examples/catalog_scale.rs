// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Time and memory of the library pages' work on a synthetic library:
//   cargo run --release -p lj-library --example catalog_scale -- 10000
//   cargo run --release -p lj-library --example catalog_scale -- 100000
// Run one size per process: the peak resident size (Linux VmHWM; "n/a" elsewhere) is the
// process's high-water mark, so it only means something for the first size measured.

use std::sync::Arc;
use std::time::Instant;

use lj_library::{
    album_sorting, catalog, song_sorting, AlbumSort, FolderTree, LibraryCatalog, SongSort,
    SongSortDirection, Track, TrackDescriptor,
};

/// Splitmix64: deterministic, dependency-free.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const SYLLABLES: &[&str] = &[
    "ka", "lo", "mi", "ra", "the ", "Ü", "é", "ко", "но", "東", "京", "a", "b", "10", "9", " ", "ß",
];

fn name(rng: &mut Rng, parts: u64) -> String {
    let n = 1 + rng.below(parts);
    (0..n)
        .map(|_| SYLLABLES[rng.below(SYLLABLES.len() as u64) as usize])
        .collect()
}

/// Shaped like a real library: about ten tracks an album, a few albums an artist, one folder an
/// album under an artist folder, some genres, a third with tagged credits.
fn synthetic(count: usize) -> Vec<Track> {
    let mut rng = Rng(42);
    let artists: Vec<String> = (0..(count / 30).max(1))
        .map(|_| name(&mut rng, 3))
        .collect();
    let genres = [
        "Rock",
        "Pop; Rock",
        "Jazz",
        "Électro",
        "Hip-Hop",
        "Folk",
        "Классика",
    ];
    let mut tracks = Vec::with_capacity(count);
    let mut album_index = 0usize;
    while tracks.len() < count {
        let artist = artists[rng.below(artists.len() as u64) as usize].clone();
        let album = name(&mut rng, 4);
        let year = 1960 + rng.below(65) as i32;
        let genre = genres[rng.below(genres.len() as u64) as usize];
        for number in 1..=(4 + rng.below(12) as i32) {
            if tracks.len() == count {
                break;
            }
            let i = tracks.len();
            let mut t = TrackDescriptor::new(format!("content:{i}"));
            t.title = Some(name(&mut rng, 5));
            t.artist = Some(artist.clone());
            t.album = Some(album.clone());
            t.genre = Some(genre.to_string());
            t.duration_ms = Some(120_000 + rng.below(300_000) as i64);
            t.added_at_ms = Some(1_600_000_000_000 + rng.below(100_000_000_000) as i64);
            t.modified_at_ms = t.added_at_ms;
            t.folder_path = Some(format!("Music/{artist}/{album} {album_index}"));
            t.file_name = Some(format!("{number:02} track.flac"));
            t.year = Some(year);
            t.track_number = Some(number);
            t.size_bytes = Some(30_000_000);
            if rng.below(3) == 0 {
                t.artists = vec![
                    artist.clone(),
                    artists[rng.below(artists.len() as u64) as usize].clone(),
                ];
            }
            tracks.push(Arc::new(t));
        }
        album_index += 1;
    }
    tracks
}

fn peak_rss() -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .map(|l| l[6..].trim().to_string())
        })
        .unwrap_or_else(|| "n/a".to_string())
}

fn timed<T>(label: &str, work: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = work();
    println!(
        "{label:<40} {:>9.1} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    out
}

fn main() {
    let count: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(10_000);
    println!("tracks: {count}");
    let tracks = timed("generate", || synthetic(count));
    println!("{:<40} {:>12}", "peak RSS after generating", peak_rss());
    let catalog = timed("LibraryCatalog::build", || {
        LibraryCatalog::build(&tracks, None)
    });
    println!(
        "  albums {}, artists {}, genres {}, folders {}",
        catalog.albums.len(),
        catalog.artists.len(),
        catalog.genres.len(),
        catalog.folders.len()
    );
    for by in SongSort::ALL {
        timed(&format!("song_sorting::sort {by:?}"), || {
            song_sorting::sort(&tracks, by, by.default_direction())
        });
    }
    timed("song_sorting::sections Title", || {
        song_sorting::sections(&tracks, SongSort::Title, SongSortDirection::Ascending)
    });
    for by in AlbumSort::ALL {
        timed(&format!("album_sorting::sort {by:?}"), || {
            album_sorting::sort(&catalog.albums, by, by.default_direction())
        });
    }
    let tree = timed("FolderTree::build", || FolderTree::build(&tracks));
    timed("FolderNode::all_tracks (root)", || {
        tree.root.all_tracks(SongSortDirection::Ascending)
    });
    timed("catalog::album_keys", || catalog::album_keys(&tracks));
    println!("{:<40} {:>12}", "peak RSS at the end", peak_rss());
    drop((catalog, tree));
}
