// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Differential test against the app's own Kotlin code. oracle/KotlinOracle.java ran the Kotlin
// library jar on seeded random inputs and wrote inputs and answers to
// tests/fixtures/kotlin_oracle.txt (format described there); this runs the Rust port on the same
// inputs and compares every answer. Each test covers one family of records.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;

use lj_library::playlist::{reconcile_playlist_added_order, PlaylistSerializer};
use lj_library::song_sorting::{bucket, follows_in_title_order, shelved_name, sort_key};
use lj_library::{
    album_sorting, alphabet_fold, auto_playlists, catalog, folder_tree, import_scan_cache, kt,
    natural_order, playlist_sorting, song_sorting, AlbumSort, AutoPlaylistKind, FolderNode,
    FolderSort, FolderTree, LibraryCatalog, Playlist, PlaylistSort, SongSort, SongSortDirection,
    Track, TrackDescriptor, TrackId,
};

const FIXTURE: &str = include_str!("fixtures/kotlin_oracle.txt");

/// The answers in the fixture are of the app's version 0.9.9, which made an album of each disc's
/// folder where another copy of the title lay elsewhere. The discs are one album since
/// (library_catalog_album_order_test.rs), so what is said of albums is not compared for the
/// libraries that have such folders.
const LIBRARIES_WITH_SETS: [&str; 3] = ["7", "24", "64"];
/// The same where all songs of the library are taken for one title's.
const TITLES_WITH_SETS: [&str; 6] = ["9", "11", "15", "21", "25", "46"];

// ------------------------------------------------------------------- decoding

fn s(field: &str) -> Option<String> {
    if field == "~" {
        return None;
    }
    let body = field
        .strip_prefix('=')
        .unwrap_or_else(|| panic!("not a string field: {field}"));
    let bytes = body.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(&body[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Some(String::from_utf8(out).unwrap())
}

fn e(value: Option<&str>) -> String {
    let Some(value) = value else {
        return "~".to_string();
    };
    let mut out = String::from("=");
    for &b in value.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b':' | b'-') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn list(field: &str) -> Vec<String> {
    if field == "-" || field.is_empty() {
        return Vec::new();
    }
    field.split(',').map(|f| s(f).unwrap()).collect()
}

fn enc_list<S: AsRef<str>>(items: &[S]) -> String {
    if items.is_empty() {
        return "-".to_string();
    }
    items
        .iter()
        .map(|i| e(Some(i.as_ref())))
        .collect::<Vec<_>>()
        .join(",")
}

fn ids(tracks: &[Track]) -> String {
    let names: Vec<&str> = tracks.iter().map(|t| t.id.0.as_str()).collect();
    enc_list(&names)
}

fn int<T: std::str::FromStr>(field: &str) -> Option<T>
where
    T::Err: std::fmt::Debug,
{
    (field != "~").then(|| field.parse().unwrap())
}

fn opt_num<T: ToString>(value: Option<T>) -> String {
    value.map_or("~".to_string(), |v| v.to_string())
}

fn song_sort(name: &str) -> SongSort {
    match name {
        "TITLE" => SongSort::Title,
        "ARTIST" => SongSort::Artist,
        "RECENT" => SongSort::Recent,
        "MODIFIED" => SongSort::Modified,
        _ => panic!("{name}"),
    }
}

fn direction(name: &str) -> SongSortDirection {
    match name {
        "ASCENDING" => SongSortDirection::Ascending,
        "DESCENDING" => SongSortDirection::Descending,
        _ => panic!("{name}"),
    }
}

fn album_sort(name: &str) -> AlbumSort {
    match name {
        "TITLE" => AlbumSort::Title,
        "ARTIST" => AlbumSort::Artist,
        "YEAR" => AlbumSort::Year,
        "RECENT" => AlbumSort::Recent,
        _ => panic!("{name}"),
    }
}

fn playlist_sort(name: &str) -> PlaylistSort {
    match name {
        "CUSTOM" => PlaylistSort::Custom,
        "RECENT" => PlaylistSort::Recent,
        "TITLE" => PlaylistSort::Title,
        "ARTIST" => PlaylistSort::Artist,
        "ALBUM" => PlaylistSort::Album,
        "DURATION" => PlaylistSort::Duration,
        "PLAYS" => PlaylistSort::Plays,
        _ => panic!("{name}"),
    }
}

fn folder_sort(name: &str) -> FolderSort {
    match name {
        "NAME" => FolderSort::Name,
        "RECENT" => FolderSort::Recent,
        "MODIFIED" => FolderSort::Modified,
        _ => panic!("{name}"),
    }
}

fn kind_name(kind: AutoPlaylistKind) -> &'static str {
    match kind {
        AutoPlaylistKind::Favorites => "FAVORITES",
        AutoPlaylistKind::RecentlyAdded => "RECENTLY_ADDED",
        AutoPlaylistKind::MostPlayed => "MOST_PLAYED",
        AutoPlaylistKind::RecentlyPlayed => "RECENTLY_PLAYED",
    }
}

fn track(fields: &[&str]) -> Track {
    assert_eq!(22, fields.len(), "track line");
    let mut t = TrackDescriptor::new(s(fields[1]).unwrap());
    t.title = s(fields[2]);
    t.artist = s(fields[3]);
    t.album = s(fields[4]);
    t.genre = s(fields[5]);
    t.duration_ms = int(fields[6]);
    t.artwork_uri = s(fields[7]);
    t.added_at_ms = int(fields[8]);
    t.folder_path = s(fields[9]);
    t.year = int(fields[10]);
    t.artists = list(fields[11]);
    t.original_year = int(fields[12]);
    t.size_bytes = int(fields[13]);
    t.file_name = s(fields[14]);
    t.track_number = int(fields[15]);
    t.disc_number = int(fields[16]);
    t.album_artist = s(fields[17]);
    t.album_artwork_uri = s(fields[18]);
    t.storage_volume = s(fields[19]);
    t.modified_at_ms = int(fields[20]);
    t.scanner_album = s(fields[21]);
    Arc::new(t)
}

/// Compares `expected` with `actual`, keeping the first few differences per kind.
#[derive(Default)]
struct Check {
    compared: HashMap<String, usize>,
    failures: Vec<String>,
}

impl Check {
    fn eq(&mut self, kind: &str, context: &str, expected: &str, actual: &str) {
        *self.compared.entry(kind.to_string()).or_default() += 1;
        if expected != actual && self.failures.len() < 40 {
            self.failures.push(format!(
                "{kind} {context}\n  kotlin: {expected}\n  rust:   {actual}"
            ));
        }
    }

    fn finish(self, kinds: &[&str]) {
        for kind in kinds {
            assert!(
                self.compared.get(*kind).copied().unwrap_or(0) > 0,
                "no {kind} records compared"
            );
        }
        assert!(
            self.failures.is_empty(),
            "{} differences from Kotlin:\n{}",
            self.failures.len(),
            self.failures.join("\n")
        );
    }
}

fn records<'a>(prefixes: &'a [&'a str]) -> impl Iterator<Item = Vec<&'static str>> + 'a {
    FIXTURE
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split(' ').collect::<Vec<_>>())
        .filter(move |f| prefixes.contains(&f[0]))
}

// ------------------------------------------------------------------- scalar functions

#[test]
fn natural_order_and_utf16_compare_agree_with_kotlin() {
    let mut check = Check::default();
    for f in records(&["nat"]) {
        let (a, b) = (s(f[1]).unwrap(), s(f[2]).unwrap());
        let sign = |o: Ordering| (o as i8).to_string();
        let context = format!("{a:?} vs {b:?}");
        check.eq(
            "compareNatural",
            &context,
            f[3],
            &sign(natural_order::compare_natural(&a, &b)),
        );
        check.eq(
            "compareTo",
            &context,
            f[4],
            &sign(kt::compare_utf16(&a, &b)),
        );
    }
    check.finish(&["compareNatural", "compareTo"]);
}

#[test]
fn sort_keys_buckets_and_fold_agree_with_kotlin() {
    let mut check = Check::default();
    for f in records(&["key"]) {
        let value = s(f[1]);
        let v = value.as_deref();
        let context = format!("{v:?}");
        check.eq("sortKey", &context, f[2], &e(Some(&sort_key(v))));
        check.eq("bucket", &context, f[3], &e(Some(&bucket(v))));
        check.eq("shelvedName", &context, f[4], &e(Some(shelved_name(v))));
        let folded = v.map(|t| alphabet_fold::fold(t).unwrap_or_else(|| t.to_string()));
        check.eq("fold", &context, f[5], &e(folded.as_deref()));
    }
    for f in records(&["follows"]) {
        let (a, b) = (s(f[1]).unwrap(), s(f[2]).unwrap());
        check.eq(
            "followsInTitleOrder",
            &format!("{a:?} then {b:?}"),
            f[3],
            &follows_in_title_order(&a, &b).to_string(),
        );
    }
    check.finish(&[
        "sortKey",
        "bucket",
        "shelvedName",
        "fold",
        "followsInTitleOrder",
    ]);
}

#[test]
fn folder_places_and_added_order_agree_with_kotlin() {
    let mut check = Check::default();
    for f in records(&["locate"]) {
        let (volume, folder) = (s(f[1]), s(f[2]));
        let place = folder_tree::locate(volume.as_deref(), folder.as_deref());
        let context = format!("{volume:?} {folder:?}");
        check.eq(
            "locate",
            &context,
            &format!("{} {}", f[3], f[4]),
            &format!("{} {}", e(place.volume.as_deref()), e(Some(&place.path))),
        );
        let key = folder_tree::key_of(volume.as_deref(), folder.as_deref().unwrap_or(""));
        check.eq("keyOf", &context, f[5], &e(Some(&key)));
    }
    for f in records(&["reconcile"]) {
        let got = reconcile_playlist_added_order(&list(f[1]), &list(f[2]));
        check.eq(
            "reconcile",
            &format!("{} {}", f[1], f[2]),
            f[3],
            &enc_list(&got),
        );
    }
    check.finish(&["locate", "keyOf", "reconcile"]);
}

// ------------------------------------------------------------------- persistence

fn playlist_fields(p: &Playlist) -> String {
    format!(
        "{} {} {} {} {} {} {}",
        e(Some(&p.id)),
        e(Some(&p.name)),
        enc_list(&p.track_ids),
        p.created_at_ms,
        p.include_in_smart,
        e(p.custom_artwork_ref.as_deref()),
        enc_list(&p.added_track_ids)
    )
}

#[test]
fn playlist_lines_are_byte_identical_and_parse_alike() {
    let mut check = Check::default();
    for f in records(&["plser"]) {
        let p = Playlist {
            id: s(f[1]).unwrap(),
            name: s(f[2]).unwrap(),
            track_ids: list(f[3]),
            created_at_ms: f[4].parse().unwrap(),
            include_in_smart: f[5] == "true",
            custom_artwork_ref: s(f[6]),
            added_track_ids: list(f[7]),
        };
        check.eq(
            "serialize",
            &format!("{p:?}"),
            f[8],
            &e(Some(&PlaylistSerializer::serialize(&p))),
        );
    }
    for f in records(&["plparse"]) {
        let line = s(f[1]).unwrap();
        let expected = f[2..].join(" ");
        let actual =
            PlaylistSerializer::parse(&line).map_or("~".to_string(), |p| playlist_fields(&p));
        check.eq("parse", &format!("{line:?}"), &expected, &actual);
    }
    check.finish(&["serialize", "parse"]);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn import_scan_cache_bytes_are_identical_and_decode_alike() {
    use import_scan_cache::{ImportScanEntry, ImportedFileTags};
    let mut check = Check::default();
    let mut last: Option<(String, Vec<u8>)> = None;
    for f in records(&["scan", "scanbad", "scanother"]) {
        let build = s(f[1]).unwrap();
        match f[0] {
            "scan" => {
                let entries: Vec<ImportScanEntry> = f[3..]
                    .iter()
                    .filter(|x| **x != "-")
                    .map(|entry| {
                        let p: Vec<&str> = entry.split('|').collect();
                        ImportScanEntry {
                            relative_path: s(p[0]).unwrap(),
                            size_bytes: p[1].parse().unwrap(),
                            modified_at_ms: p[2].parse().unwrap(),
                            added_at_ms: int(p[3]),
                            tags: ImportedFileTags {
                                title: s(p[4]),
                                artist: s(p[5]),
                                album: s(p[6]),
                                genre: s(p[7]),
                                duration_ms: int(p[8]),
                                year: int(p[9]),
                                track_number: int(p[10]),
                                disc_number: int(p[11]),
                                album_artist: s(p[12]),
                                cover_file: s(p[13]),
                            },
                        }
                    })
                    .collect();
                let bytes = import_scan_cache::encode(&build, &entries);
                check.eq("encode", &build, f[2], &hex(&bytes));
                let decoded = import_scan_cache::decode(&build, &unhex(f[2]));
                check.eq(
                    "decode",
                    &build,
                    "true",
                    &(decoded.as_ref() == Some(&entries)).to_string(),
                );
                last = Some((build, unhex(f[2])));
            }
            "scanbad" => {
                let got = import_scan_cache::decode(&build, &unhex(f[2]))
                    .map_or("~".to_string(), |d| d.len().to_string());
                check.eq("decodeDamaged", &build, f[3], &got);
            }
            _ => {
                let (_, bytes) = last.as_ref().unwrap();
                let got = import_scan_cache::decode(&build, bytes).map_or("~", |_| "ok");
                check.eq("decodeOtherBuild", &build, f[2], got);
            }
        }
    }
    check.finish(&["encode", "decode", "decodeDamaged", "decodeOtherBuild"]);
}

// ------------------------------------------------------------------- libraries

struct Library {
    index: String,
    tracks: Vec<Track>,
    lines: Vec<Vec<&'static str>>,
}

fn libraries() -> Vec<Library> {
    let mut out: Vec<Library> = Vec::new();
    let mut in_library = false;
    for line in FIXTURE.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split(' ').collect();
        match f[0] {
            "L" => {
                in_library = true;
                out.push(Library {
                    index: f[1].to_string(),
                    tracks: Vec::new(),
                    lines: Vec::new(),
                });
            }
            "T" => out.last_mut().unwrap().tracks.push(track(&f)),
            "plser" | "plparse" | "scan" | "scanbad" | "scanother" => in_library = false,
            _ if in_library => out.last_mut().unwrap().lines.push(f),
            _ => {}
        }
    }
    assert!(out.len() >= 60, "libraries in the fixture: {}", out.len());
    out
}

fn dump_catalog(tag: &str, c: &LibraryCatalog) -> Vec<String> {
    let mut lines = vec![format!("{tag} songs {}", ids(&c.songs))];
    for a in &c.albums {
        lines.push(format!(
            "{tag} album {} {} {} {} {}",
            e(Some(&a.key)),
            e(a.title.as_deref()),
            e(a.artist.as_deref()),
            e(a.artwork_uri.as_deref()),
            ids(&a.tracks)
        ));
    }
    for a in &c.artists {
        lines.push(format!(
            "{tag} artist {} {} {}",
            e(a.name.as_deref()),
            a.album_count,
            ids(&a.tracks)
        ));
    }
    for g in &c.genres {
        lines.push(format!(
            "{tag} genre {} {}",
            e(g.name.as_deref()),
            ids(&g.tracks)
        ));
    }
    for f in &c.folders {
        lines.push(format!(
            "{tag} folder {} {} {}",
            e(Some(&f.path)),
            e(Some(&f.name)),
            ids(&f.tracks)
        ));
    }
    lines.push(format!("{tag} end"));
    lines
}

fn expected_lines(lib: &Library, first: &str, second: Option<&str>) -> Vec<String> {
    lib.lines
        .iter()
        .filter(|f| f[0] == first && second.is_none_or(|s| f.get(1) == Some(&s)))
        .map(|f| f.join(" "))
        .collect()
}

#[test]
fn catalogs_group_and_order_as_kotlin() {
    let mut check = Check::default();
    for lib in libraries() {
        if LIBRARIES_WITH_SETS.contains(&lib.index.as_str()) {
            continue;
        }
        let known: Vec<String> = lib
            .lines
            .iter()
            .find(|f| f[0] == "known")
            .map(|f| list(f[1]))
            .unwrap();
        let is_known = |name: &str| known.iter().any(|k| k == name);
        let plain = LibraryCatalog::build(&lib.tracks, None);
        let with_known = LibraryCatalog::build(&lib.tracks, Some(&is_known));
        for (tag, catalog) in [("cat", &plain), ("catk", &with_known)] {
            let expected = expected_lines(&lib, tag, None);
            let actual = dump_catalog(tag, catalog);
            check.eq(
                "catalog",
                &format!("library {}", lib.index),
                &expected.join("\n"),
                &actual.join("\n"),
            );
        }
    }
    check.finish(&["catalog"]);
}

/// `LinkedHashMap.put`: a repeated key keeps its first place and takes the new value.
fn put<V>(entries: &mut Vec<(TrackId, V)>, id: TrackId, value: V) {
    match entries.iter_mut().find(|(k, _)| *k == id) {
        Some(entry) => entry.1 = value,
        None => entries.push((id, value)),
    }
}

#[test]
fn song_album_and_playlist_sorts_agree_with_kotlin() {
    let mut check = Check::default();
    for lib in libraries() {
        let ctx = format!("library {}", lib.index);
        let known: Vec<String> = lib
            .lines
            .iter()
            .find(|f| f[0] == "known")
            .map(|f| list(f[1]))
            .unwrap();
        let is_known = |name: &str| known.iter().any(|k| k == name);
        let albums = LibraryCatalog::build(&lib.tracks, Some(&is_known)).albums;
        let index_of = |key: &str| {
            albums
                .iter()
                .position(|a| a.key == key)
                .unwrap()
                .to_string()
        };
        let mut plays: HashMap<TrackId, i32> = HashMap::new();
        let mut play_entries = Vec::new();
        let mut last_played = Vec::new();
        let mut favorites = Vec::new();
        let sets = LIBRARIES_WITH_SETS.contains(&lib.index.as_str());
        for f in &lib.lines {
            match f[0] {
                "albums" | "albumsec" if sets => {}
                "plsort" if sets && f[1] == "ALBUM" => {}
                "songs" => {
                    let got = song_sorting::sort(&lib.tracks, song_sort(f[1]), direction(f[2]));
                    check.eq(
                        "songs",
                        &format!("{ctx} {} {}", f[1], f[2]),
                        f[3],
                        &ids(&got),
                    );
                }
                "songsec" => {
                    let got: Vec<String> =
                        song_sorting::sections(&lib.tracks, song_sort(f[1]), direction(f[2]))
                            .iter()
                            .map(|s| format!("{}|{}", e(Some(&s.bucket)), ids(&s.tracks)))
                            .collect();
                    check.eq(
                        "songSections",
                        &format!("{ctx} {} {}", f[1], f[2]),
                        &f[3..].join(" "),
                        &got.join(" "),
                    );
                }
                "albums" => {
                    let got: Vec<String> =
                        album_sorting::sort(&albums, album_sort(f[1]), direction(f[2]))
                            .iter()
                            .map(|a| index_of(&a.key))
                            .collect();
                    check.eq(
                        "albums",
                        &format!("{ctx} {} {}", f[1], f[2]),
                        f[3],
                        &got.join(","),
                    );
                }
                "albumsec" => {
                    let got: Vec<String> =
                        album_sorting::sections(&albums, album_sort(f[1]), direction(f[2]))
                            .iter()
                            .map(|s| {
                                let keys: Vec<String> =
                                    s.albums.iter().map(|a| index_of(&a.key)).collect();
                                format!("{}|{}", e(Some(&s.bucket)), keys.join(","))
                            })
                            .collect();
                    check.eq(
                        "albumSections",
                        &format!("{ctx} {} {}", f[1], f[2]),
                        &f[3..].join(" "),
                        &got.join(" "),
                    );
                }
                "plays" => {
                    for entry in &f[1..] {
                        let (id, count) = entry.rsplit_once(':').unwrap();
                        let id = TrackId::new(s(id).unwrap());
                        let count: i32 = count.parse().unwrap();
                        plays.insert(id.clone(), count);
                        put(&mut play_entries, id, count);
                    }
                }
                "lastplayed" => {
                    for entry in &f[1..] {
                        let (id, at) = entry.rsplit_once(':').unwrap();
                        put(
                            &mut last_played,
                            TrackId::new(s(id).unwrap()),
                            at.parse::<i64>().unwrap(),
                        );
                    }
                }
                "favorites" => {
                    favorites = f[1..].iter().map(|x| TrackId::new(s(x).unwrap())).collect();
                }
                "plsort" => {
                    let plays_of = |id: &TrackId| plays.get(id).copied().unwrap_or(0);
                    let got = playlist_sorting::sort(
                        &lib.tracks,
                        playlist_sort(f[1]),
                        direction(f[2]),
                        f[3] == "true",
                        &plays_of,
                    );
                    check.eq(
                        "playlistSort",
                        &format!("{ctx} {} {} {}", f[1], f[2], f[3]),
                        f[4],
                        &ids(&got),
                    );
                }
                "auto" => {
                    let got: Vec<String> =
                        auto_playlists::build(&lib.tracks, &play_entries, &last_played, &favorites)
                            .iter()
                            .map(|a| format!("{}|{}", kind_name(a.kind), ids(&a.tracks)))
                            .collect();
                    check.eq("autoPlaylists", &ctx, &f[1..].join(" "), &got.join(" "));
                }
                _ => {}
            }
        }
    }
    check.finish(&[
        "songs",
        "songSections",
        "albums",
        "albumSections",
        "playlistSort",
        "autoPlaylists",
    ]);
}

#[test]
fn album_and_folder_helpers_agree_with_kotlin() {
    let mut check = Check::default();
    for lib in libraries() {
        let ctx = format!("library {}", lib.index);
        for f in &lib.lines {
            match f[0] {
                "albumkeys" if LIBRARIES_WITH_SETS.contains(&lib.index.as_str()) => {}
                "releases" if TITLES_WITH_SETS.contains(&lib.index.as_str()) => {}
                "albumorder" => check.eq(
                    "inAlbumOrder",
                    &ctx,
                    f[1],
                    &ids(&catalog::in_album_order(&lib.tracks)),
                ),
                "folderorder" => check.eq(
                    "inFolderOrder",
                    &ctx,
                    f[1],
                    &ids(&catalog::in_folder_order(&lib.tracks)),
                ),
                "year" => check.eq(
                    "releaseYear",
                    &ctx,
                    f[1],
                    &opt_num(catalog::release_year(&lib.tracks)),
                ),
                "albumkeys" => {
                    let keys = catalog::album_keys(&lib.tracks);
                    let mut sorted: Vec<(&TrackId, &String)> = keys.iter().collect();
                    // Kotlin sorted the ids with a TreeMap: UTF-16 order.
                    sorted.sort_by(|a, b| kt::compare_utf16(&a.0 .0, &b.0 .0));
                    let got: Vec<String> = sorted
                        .iter()
                        .map(|(id, key)| format!("{}|{}", e(Some(&id.0)), e(Some(key))))
                        .collect();
                    check.eq("albumKeys", &ctx, &f[1..].join(" "), &got.join(" "));
                }
                "titlekeys" => {
                    let got: Vec<String> = lib
                        .tracks
                        .iter()
                        .map(|t| e(catalog::album_title_key(t).as_deref()))
                        .collect();
                    check.eq("albumTitleKey", &ctx, &f[1..].join(" "), &got.join(" "));
                }
                "releases" => {
                    let got: Vec<String> = catalog::separate_releases(&lib.tracks)
                        .iter()
                        .map(|r| ids(r))
                        .collect();
                    check.eq("separateReleases", &ctx, &f[1..].join(" "), &got.join(" "));
                }
                _ => {}
            }
        }
    }
    check.finish(&[
        "inAlbumOrder",
        "inFolderOrder",
        "releaseYear",
        "albumKeys",
        "albumTitleKey",
        "separateReleases",
    ]);
}

fn dump_node(tree: &FolderTree, node: &Arc<FolderNode>, out: &mut Vec<String>) {
    let keys = |nodes: Vec<Arc<FolderNode>>| -> String {
        let k: Vec<String> = nodes.iter().map(|n| n.key.clone()).collect();
        enc_list(&k)
    };
    let same = tree.node(&node.key).is_some_and(|n| Arc::ptr_eq(n, node));
    out.push(format!(
        "node {} {} {} {} {} {} {} {} {} {} {} {}",
        e(Some(&node.key)),
        e(node.volume.as_deref()),
        e(Some(&node.path)),
        e(Some(node.name())),
        node.is_volume_root(),
        node.is_library_root,
        node.track_count,
        ids(&node.tracks),
        keys(node.folders_in(SongSortDirection::Ascending)),
        keys(node.folders_in(SongSortDirection::Descending)),
        keys(tree.trail(node)),
        same
    ));
    for child in &node.folders {
        dump_node(tree, child, out);
    }
}

#[test]
fn folder_trees_agree_with_kotlin() {
    let mut check = Check::default();
    for lib in libraries() {
        let ctx = format!("library {}", lib.index);
        let tree = FolderTree::build(&lib.tracks);
        let mut nodes = Vec::new();
        dump_node(&tree, &tree.root, &mut nodes);
        check.eq(
            "folderTree",
            &ctx,
            &expected_lines(&lib, "node", None).join("\n"),
            &nodes.join("\n"),
        );
        for f in &lib.lines {
            match f[0] {
                "spans" => check.eq(
                    "spansVolumes",
                    &ctx,
                    f[1],
                    &tree.spans_volumes().to_string(),
                ),
                "treeorder" => {
                    let order = folder_sort(f[1]).track_order(direction(f[2]));
                    let sorted = FolderTree::build_with(&lib.tracks, &*order);
                    let got = format!(
                        "{} {}",
                        ids(&sorted.root.all_tracks(SongSortDirection::Ascending)),
                        ids(&sorted.root.all_tracks(SongSortDirection::Descending))
                    );
                    check.eq(
                        "allTracks",
                        &format!("{ctx} {} {}", f[1], f[2]),
                        &format!("{} {}", f[3], f[4]),
                        &got,
                    );
                }
                "playorder" => {
                    let order = folder_sort(f[1]).track_order(direction(f[2]));
                    let got = FolderTree::in_play_order(&lib.tracks, direction(f[2]), &*order);
                    check.eq(
                        "inPlayOrder",
                        &format!("{ctx} {} {}", f[1], f[2]),
                        f[3],
                        &ids(&got),
                    );
                }
                "probe" => {
                    let key = s(f[1]);
                    let mut got = e(Some(&tree.nearest(key.as_deref()).key));
                    if let Some(key) = &key {
                        got = format!(
                            "{got} {} {}",
                            FolderTree::holds_folder(&lib.tracks, key),
                            FolderTree::holds_tracks_in(&lib.tracks, key)
                        );
                    }
                    check.eq("probe", &format!("{ctx} {key:?}"), &f[2..].join(" "), &got);
                }
                _ => {}
            }
        }
    }
    check.finish(&[
        "folderTree",
        "spansVolumes",
        "allTracks",
        "inPlayOrder",
        "probe",
    ]);
}
