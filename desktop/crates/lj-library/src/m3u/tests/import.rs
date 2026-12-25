// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: PlaylistM3uImportNameTest.kt, PlaylistM3uImportOfferTest.kt, the matching half of
// ImportedTextTest.kt, the import tests of PlaylistM3uPathMatchTest.kt and the file-name half of
// ExternalPlaylistRequestTest.kt; then whole files, the playlist store, and a timed run.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex};

use crate::m3u::export::{encode_m3u, export_file_name, export_m3u_file, ExportOptions, PathStyle};
use crate::m3u::import::*;
use crate::m3u::parse::MAX_M3U_ENTRIES;
use crate::m3u::path::{FilePath, Platform};
use crate::m3u::resolve::{Confidence, M3uLibrary, MatchKind, UnresolvedReason};
use crate::m3u::text::TextEncoding;
use crate::playlist::{DefaultPlaylists, PlaylistStore};
use crate::track::{TrackDescriptor, TrackId};

use super::export::scratch;
use super::resolve::song;
use super::text::{utf16, windows1250, windows1251, windows1252};

fn lib(tracks: &[TrackDescriptor]) -> M3uLibrary {
    M3uLibrary::new(tracks, &HashMap::new(), Platform::Linux)
}

fn import(text: &str, file_name: Option<&str>, tracks: &[TrackDescriptor]) -> ImportReport {
    import_m3u_bytes(text.as_bytes(), file_name, None, &lib(tracks))
}

fn ids(report: &ImportReport) -> Vec<&str> {
    report.resolved.iter().map(|r| r.track.value()).collect()
}

// --- PlaylistM3uImportNameTest ---

fn named(file_name: Option<&str>, header: &str) -> ImportReport {
    let track = TrackDescriptor {
        title: Some("Song".into()),
        ..TrackDescriptor::new("song")
    };
    import(&format!("{header}Song.mp3"), file_name, &[track])
}

#[test]
fn the_embedded_name_wins_over_the_file_name() {
    assert_eq!(
        named(
            Some("Other file.m3u8"),
            "\u{FEFF}#EXTM3U\n#PLAYLIST:  Road trip  \n"
        )
        .name
        .as_deref(),
        Some("Road trip")
    );
}

#[test]
fn plain_and_extended_playlists_use_the_file_name_without_either_extension() {
    for (file_name, expected) in [
        ("Вечер.2026.m3u", "Вечер.2026"),
        ("Вечер.2026.M3U8", "Вечер.2026"),
        ("Road trip.m3U", "Road trip"),
        ("Road trip.M3u8", "Road trip"),
        ("2000s rock💥💥.m3u", "2000s rock💥💥"),
    ] {
        for header in ["", "#EXTM3U\n"] {
            let report = named(Some(file_name), header);
            assert_eq!(report.name.as_deref(), Some(expected));
            assert_eq!(report.tracks(), [TrackId::from("song")]);
        }
    }
}

#[test]
fn a_blank_embedded_name_falls_back_to_the_file_name() {
    assert_eq!(
        named(Some("Road trip.m3u8"), "#EXTM3U\n#PLAYLIST:   \n")
            .name
            .as_deref(),
        Some("Road trip")
    );
}

#[test]
fn file_names_with_folders_use_only_the_base_name() {
    assert_eq!(
        playlist_name_from_file_name("/Playlists/Road trip.m3u8").as_deref(),
        Some("Road trip")
    );
    assert_eq!(
        playlist_name_from_file_name("C:\\Playlists\\Road trip.m3u").as_deref(),
        Some("Road trip")
    );
}

#[test]
fn other_suffixes_and_dots_remain_part_of_the_name() {
    for name in [
        "Road.trip",
        "Road.trip.txt",
        "Road.trip.m3u8.bak",
        "Road trip",
    ] {
        assert_eq!(playlist_name_from_file_name(name).as_deref(), Some(name));
    }
    assert_eq!(
        playlist_name_from_file_name("  Road trip .m3u8  ").as_deref(),
        Some("Road trip")
    );
}

#[test]
fn missing_or_empty_file_names_leave_the_default_to_the_caller() {
    assert_eq!(named(None, "#EXTM3U\n").name, None);
    for name in ["", "   ", ".M3U", ".m3u8", "/Playlists/"] {
        assert_eq!(named(Some(name), "#EXTM3U\n").name, None, "{name:?}");
    }
}

#[test]
fn a_playlist_is_known_by_its_extension() {
    // ExternalPlaylistRequestTest, the name half.
    assert!(is_m3u_file_name("file:///sdcard/Download/ep.m3u"));
    assert!(is_m3u_file_name("content://x/Road%20Trip.M3U8"));
    assert!(is_m3u_file_name("content://x/list.m3u?ts=1"));
    assert!(is_m3u_file_name("content://x/list.m3u#top"));
    assert!(is_m3u_file_name("C:\\Lists\\Mix.m3u8"));
    // In a path these are no fragment and no query.
    assert!(is_m3u_file_name("/home/me/Best #1.m3u8"));
    assert!(is_m3u_file_name("/Music/C# mixes/road.m3u"));
    assert!(is_m3u_file_name("/home/me/What now?.m3u"));
    assert!(!is_m3u_file_name("/Music/C# mixes/road.mp3"));
    assert!(!is_m3u_file_name("content://media/external/audio/media/42"));
    assert!(!is_m3u_file_name("file:///sdcard/Music/song.mp3"));
    assert!(!is_m3u_file_name("content://x/notes.m3u.txt"));
    // The desktop's addition: shared-mime-info's M3U type also matches `*.vlc`.
    assert!(is_m3u_file_name("/home/me/Mix.VLC"));
    assert!(!is_m3u_file_name("/home/me/vlc"));
    assert_eq!(
        playlist_name_from_file_name("/home/me/Mix.vlc").as_deref(),
        Some("Mix")
    );
}

// --- PlaylistM3uPathMatchTest: the import ---

#[test]
fn an_import_counts_rows_not_distinct_tracks_and_keeps_each_track_once() {
    let library = [
        song(
            "1",
            Some("Music/Test Tones/Disc One"),
            "01 Opening Tone.mp3",
            Some("Opening"),
            Some("Tone Lab"),
            Some(31),
        ),
        song(
            "4",
            Some("Music/Test Tones/Disc Two"),
            "Intro.flac",
            Some("Intro"),
            Some("Tone Lab"),
            Some(42),
        ),
    ];
    let report = import(
        "#EXTM3U\n#PLAYLIST:Road trip\n\
         /storage/emulated/0/Music/Test Tones/Disc One/01 Opening Tone.mp3\n\
         /storage/emulated/0/Music/Gone/missing.mp3\n\
         /storage/emulated/0/Music/Test Tones/Disc Two/Intro.flac\n\
         /storage/emulated/0/Music/Test Tones/Disc One/01 Opening Tone.mp3\n\
         https://radio.example/stream\n",
        None,
        &library,
    );
    assert_eq!(report.name.as_deref(), Some("Road trip"));
    assert_eq!(report.entries_total, 5);
    assert_eq!(report.resolved.len(), 3);
    assert_eq!(report.tracks(), [TrackId::from("1"), TrackId::from("4")]);
    assert_eq!(
        report.unresolved,
        [UnresolvedEntry {
            line: 4,
            text: "/storage/emulated/0/Music/Gone/missing.mp3".into(),
            reason: UnresolvedReason::NotInLibrary,
        }]
    );
    assert_eq!(
        report.unsupported,
        [UnsupportedEntry {
            line: 7,
            text: "https://radio.example/stream".into(),
            scheme: "https".into(),
        }]
    );
    assert_eq!(report.count_by_kind(MatchKind::FolderAndName), 3);
    assert_eq!(report.count_by_confidence(Confidence::Strong), 3);
    assert!(!report.is_complete());
    assert_eq!(report.encoding, TextEncoding::Utf8);
}

#[test]
fn a_file_without_rows_reports_nothing() {
    let report = import("#EXTM3U\n#PLAYLIST:Empty\n", None, &[]);
    assert_eq!(report.entries_total, 0);
    assert!(report.tracks().is_empty());
    assert!(report.is_complete());
}

// --- ImportedTextTest: the matching half ---

fn titled_song(id: &str, folder: &str, file: &str) -> TrackDescriptor {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    song(id, Some(folder), file, Some(stem), None, Some(200))
}

#[test]
fn an_ansi_playlist_still_finds_accented_songs() {
    let library = [TrackDescriptor {
        title: Some("Déjà Vu".into()),
        duration_ms: Some(240_000),
        folder_path: Some("Music/Beyoncé".into()),
        file_name: Some("Déjà Vu – Live.mp3".into()),
        ..TrackDescriptor::new("1")
    }];
    let bytes = windows1252("#EXTM3U\n/storage/emulated/0/Music/Beyoncé/Déjà Vu – Live.mp3\n");
    let report = import_m3u_bytes(&bytes, None, None, &lib(&library));
    assert_eq!(ids(&report), ["1"]);
    assert_eq!(report.encoding, TextEncoding::Windows1252);
}

#[test]
fn a_cyrillic_code_page_playlist_finds_its_songs() {
    let library = [
        titled_song("1", "Music/Кино", "Группа крови.mp3"),
        titled_song("2", "Music/Кино", "Звезда по имени Солнце.mp3"),
        titled_song("3", "Music", "Plain.mp3"),
    ];
    let m3u = "#EXTM3U\r\n#PLAYLIST:Кино\r\nD:\\Music\\Кино\\Группа крови.mp3\r\n\
               D:\\Music\\Кино\\Звезда по имени Солнце.mp3\r\nD:\\Music\\Plain.mp3\r\n";
    let report = import_m3u_bytes(&windows1251(m3u), None, None, &lib(&library));
    assert_eq!(ids(&report), ["1", "2", "3"]);
    assert_eq!(report.name.as_deref(), Some("Кино"));
    assert_eq!(report.encoding, TextEncoding::Windows1251);
}

#[test]
fn a_central_european_code_page_playlist_finds_its_songs() {
    let library = [
        titled_song("1", "Music/Phoenix", "Dă-mi mâna în zori.mp3"),
        titled_song("2", "Music/Maanam", "żółte kalendarze.mp3"),
    ];
    let m3u =
        "#EXTM3U\n/Music/Phoenix/Dă-mi mâna în zori.mp3\n/Music/Maanam/żółte kalendarze.mp3\n";
    let report = import_m3u_bytes(&windows1250(m3u), None, None, &lib(&library));
    assert_eq!(ids(&report), ["1", "2"]);
    assert_eq!(report.encoding, TextEncoding::Windows1250);
}

#[test]
fn a_western_code_page_playlist_is_read_as_before_when_another_reading_finds_no_more() {
    let text = "#EXTM3U\n/storage/emulated/0/Music/Beyoncé/Déjà Vu – Live.mp3\n";
    let library = [titled_song("1", "Music/Beyoncé", "Déjà Vu – Live.mp3")];
    let report = import_m3u_bytes(&windows1252(text), None, None, &lib(&library));
    assert_eq!(ids(&report), ["1"]);
    assert_eq!(report.encoding, TextEncoding::Windows1252);
    // Nothing in the library at all: the reading does not change, so neither does the report.
    let nowhere = import_m3u_bytes(
        &windows1252(text),
        None,
        None,
        &lib(&[titled_song("9", "Music", "Other.mp3")]),
    );
    assert_eq!(nowhere.entries_total, 1);
    assert!(nowhere.resolved.is_empty());
    assert_eq!(nowhere.encoding, TextEncoding::Windows1252);
    assert_eq!(
        nowhere.unresolved[0].text,
        "/storage/emulated/0/Music/Beyoncé/Déjà Vu – Live.mp3"
    );
}

#[test]
fn utf16_playlists_find_their_songs_in_both_byte_orders() {
    let library = [titled_song("1", "Music/Кино", "Группа крови.flac")];
    let text =
        "#EXTM3U\r\n#EXTINF:200,Кино - Группа крови\r\nC:\\Music\\Кино\\Группа крови.flac\r\n";
    for little_endian in [true, false] {
        let report = import_m3u_bytes(&utf16(text, little_endian), None, None, &lib(&library));
        assert_eq!(ids(&report), ["1"]);
        let expected = if little_endian {
            TextEncoding::Utf16Le
        } else {
            TextEncoding::Utf16Be
        };
        assert_eq!(report.encoding, expected);
    }
    let mut marked = vec![0xEF, 0xBB, 0xBF];
    marked.extend(text.as_bytes());
    let report = import_m3u_bytes(&marked, None, None, &lib(&library));
    assert_eq!(
        (ids(&report), report.encoding),
        (vec!["1"], TextEncoding::Utf8Bom)
    );
}

#[test]
fn ansi_percent_escapes_find_their_song() {
    let library = [titled_song("1", "Music", "Café.mp3")];
    let report = import(
        "#EXTM3U\nfile:///storage/emulated/0/Music/Caf%E9.mp3\n",
        None,
        &library,
    );
    assert_eq!(ids(&report), ["1"]);
}

// --- Malformed input ---

#[test]
fn binary_garbage_reports_rows_and_never_panics() {
    let library = [titled_song("1", "Music", "a.mp3")];
    let mut state = 0x2545_F491_u32;
    let mut bytes = Vec::with_capacity(1 << 16);
    for _ in 0..(1 << 16) {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        bytes.push((state >> 24) as u8);
    }
    let report = import_m3u_bytes(&bytes, Some("noise.bin"), None, &lib(&library));
    assert_eq!(
        report.entries_total,
        report.resolved.len() + report.unresolved.len() + report.unsupported.len()
    );
    assert!(report.resolved.is_empty());
    assert!(report.encoding.is_ansi());
    assert!(report
        .unresolved
        .iter()
        .any(|u| u.reason == UnresolvedReason::ControlCharacters));
}

#[test]
fn nul_bytes_a_huge_line_and_no_trailing_newline_are_reported_by_line() {
    let library = [titled_song("1", "Music", "a.mp3")];
    let huge = "y".repeat(100_000);
    let text = format!("#EXTM3U\r\nx\u{0}.mp3\r\n{huge}\r\n/Music/a.mp3");
    let report = import(&text, None, &library);
    let reasons: Vec<(usize, UnresolvedReason)> = report
        .unresolved
        .iter()
        .map(|u| (u.line, u.reason))
        .collect();
    assert_eq!(
        reasons,
        [
            (2, UnresolvedReason::ControlCharacters),
            (3, UnresolvedReason::LineTooLong)
        ]
    );
    assert_eq!(report.unresolved[1].text.len(), 200);
    assert_eq!(report.resolved[0].line, 4);
    assert_eq!(ids(&report), ["1"]);
}

#[test]
fn a_file_of_more_rows_than_the_limit_is_refused_whole() {
    let library = [titled_song("1", "Music", "a.mp3")];
    let mut text = String::from("#EXTM3U\n#PLAYLIST:Huge\n");
    for _ in 0..=MAX_M3U_ENTRIES {
        text.push_str("/Music/a.mp3\n");
    }
    let report = import(&text, None, &library);
    assert!(report.too_many_entries);
    assert_eq!(report.entries_total, 0);
    assert!(report.tracks().is_empty());
    assert!(!report.is_complete());
    assert_eq!(report.name.as_deref(), Some("Huge"));
}

#[test]
fn a_file_too_large_to_be_a_playlist_is_refused_before_it_is_read() {
    let dir = scratch("too-large");
    let path = dir.join("big.m3u");
    let file = std::fs::File::create(&path).unwrap();
    // Sparse: no data is written.
    file.set_len(MAX_M3U_FILE_BYTES + 1).unwrap();
    let error = import_m3u_file(&path, &lib(&[])).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    assert!(import_m3u_file(&dir.join("missing.m3u"), &lib(&[])).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

// --- Whole files ---

#[cfg(target_os = "linux")]
#[test]
fn a_playlist_in_a_folder_that_is_no_unicode_finds_the_songs_beside_it() {
    use std::os::unix::ffi::OsStrExt;
    let dir = scratch("latin1");
    let folder = dir.join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
    std::fs::create_dir_all(&folder).unwrap();
    let list = folder.join(std::ffi::OsStr::from_bytes(b"\xe9t\xe9.m3u"));
    std::fs::write(&list, "01.mp3\n").unwrap();
    let song = |id: &str, folder: &std::path::Path| TrackDescriptor {
        folder_path: Some(folder.to_string_lossy().into_owned()),
        file_name: Some("01.mp3".into()),
        ..TrackDescriptor::new(id)
    };
    let tracks = [song("other", &dir.join("other")), song("own", &folder)];
    let report = import_m3u_file(&list, &lib(&tracks)).unwrap();
    assert_eq!(report.tracks(), [TrackId("own".into())]);
    assert_eq!(report.name.as_deref(), Some("\u{fffd}t\u{fffd}"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Desktop tracks under `root`, as the catalog builds them (absolute folder, file name).
fn desk_album(root: &std::path::Path) -> Vec<TrackDescriptor> {
    let folder = root.join("Bj\u{f6}rk").join("Album");
    [
        "01 J\u{f3}ga.flac",
        "02 #Hunter.flac",
        "03 Bachelorette.flac",
    ]
    .iter()
    .enumerate()
    .map(|(i, file)| TrackDescriptor {
        title: Some(file[3..file.len() - 5].to_string()),
        artist: Some("Bj\u{f6}rk".into()),
        duration_ms: Some(300_000 + i as i64 * 1000),
        folder_path: Some(folder.to_str().unwrap().to_string()),
        file_name: Some(file.to_string()),
        ..TrackDescriptor::new(format!("t{i}"))
    })
    .collect()
}

#[test]
fn an_exported_file_imports_as_the_same_tracks_in_order() {
    let dir = scratch("round-trip");
    let tracks = desk_album(&dir.join("Music"));
    let order = [&tracks[2], &tracks[0], &tracks[1]];
    let library = M3uLibrary::new(&tracks, &HashMap::new(), Platform::current());
    for paths in [PathStyle::Relative, PathStyle::Absolute] {
        let target = dir.join("Lists").join(export_file_name("Björk / best"));
        let options = ExportOptions {
            paths,
            platform: Platform::current(),
        };
        export_m3u_file(&target, "Björk / best", order, &HashMap::new(), options).unwrap();
        let report = import_m3u_file(&target, &library).unwrap();
        assert_eq!(report.name.as_deref(), Some("Björk / best"));
        assert_eq!(report.tracks(), order.map(|t| t.id.clone()));
        // "#Hunter" is no title a row can stand on (it opens with '#'), so the export writes the
        // track's private id beside its path, and that finds it first.
        assert_eq!(report.count_by_kind(MatchKind::ExactPath), 2, "{paths:?}");
        assert_eq!(report.count_by_kind(MatchKind::PrivateId), 1, "{paths:?}");
        assert_eq!(report.count_by_confidence(Confidence::Certain), 3);
        assert!(report.is_complete());
        assert_eq!(report.encoding, TextEncoding::Utf8);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_moved_playlist_and_music_folder_still_import_by_their_relative_rows() {
    // Exported on one machine, then the whole folder copied elsewhere (another user, a disk).
    let mut tracks = desk_album(std::path::Path::new("/home/one/Music"));
    for t in &mut tracks {
        // Joined on Windows, this Linux path has the other separator in it.
        t.folder_path = t.folder_path.as_ref().map(|f| f.replace('\\', "/"));
    }
    let text = encode_m3u(
        "Mix",
        &tracks,
        &HashMap::new(),
        Some(&FilePath::parse("/home/one/Music/Lists")),
        ExportOptions {
            paths: PathStyle::Relative,
            platform: Platform::Linux,
        },
    );
    let moved: Vec<TrackDescriptor> = tracks
        .iter()
        .map(|t| TrackDescriptor {
            folder_path: t
                .folder_path
                .as_ref()
                .map(|f| f.replace("/home/one/", "/Volumes/Disk/")),
            ..t.clone()
        })
        .collect();
    let report = import_m3u_bytes(
        text.as_bytes(),
        None,
        Some(&FilePath::parse("/Volumes/Disk/Music/Lists")),
        &M3uLibrary::new(&moved, &HashMap::new(), Platform::MacOs),
    );
    assert_eq!(report.count_by_confidence(Confidence::Certain), 3);
    assert_eq!(report.count_by_kind(MatchKind::ExactPath), 2);
}

// --- The playlist store ---

/// An in-memory store; `fail_after` writes succeed, then every write fails.
#[derive(Clone, Default)]
struct MemStore {
    lines: Arc<Mutex<Vec<String>>>,
    fail_after: Arc<Mutex<Option<usize>>>,
}

impl PlaylistStore for MemStore {
    fn read(&mut self) -> io::Result<Vec<String>> {
        Ok(self.lines.lock().unwrap().clone())
    }

    fn write(&mut self, lines: &[String]) -> io::Result<()> {
        let mut fail_after = self.fail_after.lock().unwrap();
        if let Some(left) = fail_after.as_mut() {
            if *left == 0 {
                return Err(io::Error::other("disk full"));
            }
            *left -= 1;
        }
        *self.lines.lock().unwrap() = lines.to_vec();
        Ok(())
    }
}

fn report(name: Option<&str>, total: usize, found: &[&str]) -> ImportReport {
    ImportReport {
        name: name.map(str::to_string),
        encoding: TextEncoding::Utf8,
        entries_total: total,
        too_many_entries: false,
        resolved: found
            .iter()
            .enumerate()
            .map(|(line, id)| ResolvedEntry {
                line: line + 1,
                track: TrackId::from(*id),
                kind: MatchKind::ExactPath,
            })
            .collect(),
        unresolved: Vec::new(),
        unsupported: Vec::new(),
    }
}

#[test]
fn an_import_becomes_a_playlist_of_its_found_tracks_once_each() {
    let playlists = DefaultPlaylists::with_clock(MemStore::default(), Box::new(|| 7));
    let made = create_playlist_from_import(
        &playlists,
        &report(Some("Road trip"), 4, &["1", "2", "1"]),
        "Imported",
    )
    .unwrap()
    .unwrap();
    assert_eq!(made.name, "Road trip");
    assert_eq!(made.track_ids, ["1", "2"]);
    assert_eq!(playlists.all().unwrap(), [made]);
}

#[test]
fn a_file_with_no_found_track_makes_no_playlist() {
    let playlists = DefaultPlaylists::new(MemStore::default());
    assert_eq!(
        create_playlist_from_import(&playlists, &report(Some("Elsewhere"), 4, &[]), "Imported")
            .unwrap(),
        None
    );
    assert!(playlists.all().unwrap().is_empty());
}

#[test]
fn an_import_appends_what_the_playlist_does_not_hold_yet() {
    let playlists = DefaultPlaylists::new(MemStore::default());
    let existing = playlists.create("Mine", &[TrackId::from("2")]).unwrap();
    let added =
        add_import_to_playlist(&playlists, &existing.id, &report(None, 3, &["1", "2", "3"]))
            .unwrap();
    assert_eq!(added, 2);
    assert_eq!(playlists.all().unwrap()[0].track_ids, ["2", "1", "3"]);
    assert_eq!(
        add_import_to_playlist(&playlists, "gone", &report(None, 1, &["9"])).unwrap(),
        0
    );
}

#[test]
fn several_files_become_one_playlist_each_and_the_nameless_take_the_default() {
    let playlists = DefaultPlaylists::new(MemStore::default());
    let created = create_playlists_from_imports(
        &playlists,
        &[
            report(Some("2000s rock"), 3, &["1", "2"]),
            report(Some("Elsewhere"), 4, &[]),
            report(None, 1, &["4"]),
        ],
        "Imported",
    );
    assert!(created.failure.is_none());
    let made: Vec<(&str, Vec<String>)> = created
        .created
        .iter()
        .map(|p| (p.name.as_str(), p.track_ids.clone()))
        .collect();
    assert_eq!(
        made,
        [
            ("2000s rock", vec!["1".to_string(), "2".to_string()]),
            ("Imported", vec!["4".to_string()])
        ]
    );
}

#[test]
fn a_failure_part_way_keeps_and_counts_the_playlists_already_made() {
    let store = MemStore::default();
    *store.fail_after.lock().unwrap() = Some(1);
    let playlists = DefaultPlaylists::new(store);
    let created = create_playlists_from_imports(
        &playlists,
        &[
            report(Some("2000s rock"), 3, &["1", "2"]),
            report(Some("2000 Fun"), 2, &["2", "3"]),
            report(Some("Third"), 1, &["4"]),
        ],
        "Imported",
    );
    assert_eq!(created.created.len(), 1);
    assert_eq!(created.created[0].name, "2000s rock");
    assert_eq!(created.failure.unwrap().to_string(), "disk full");
    assert_eq!(playlists.all().unwrap().len(), 1);
}

// --- Time and memory ---

/// A synthetic library of `n` tracks in 10-track albums under one root, as the catalog builds
/// them, and a playlist of `rows` rows over it in every form the resolver meets.
fn synthetic(n: usize, rows: usize) -> (Vec<TrackDescriptor>, String) {
    let tracks: Vec<TrackDescriptor> = (0..n)
        .map(|i| TrackDescriptor {
            title: Some(format!("Song {i} ({})", i % 7)),
            artist: Some(format!("Artist {}", i / 50)),
            album: Some(format!("Album {}", i / 10)),
            duration_ms: Some(120_000 + (i as i64 % 300) * 1000),
            folder_path: Some(format!(
                "/Users/me/Music/Artist {}/Album {}",
                i / 50,
                i / 10
            )),
            file_name: Some(format!("{:02} Song {i}.flac", i % 10 + 1)),
            ..TrackDescriptor::new(format!("id-{i}"))
        })
        .collect();
    let mut text = String::from("#EXTM3U\n#PLAYLIST:Everything\n");
    for row in 0..rows {
        let i = (row * 7919) % n;
        let t = &tracks[i];
        let (folder, file) = (
            t.folder_path.as_ref().unwrap(),
            t.file_name.as_ref().unwrap(),
        );
        text.push_str(&format!(
            "#EXTINF:{},{} - {}\n",
            t.duration_ms.unwrap() / 1000,
            t.artist.as_ref().unwrap(),
            t.title.as_ref().unwrap()
        ));
        match row % 5 {
            0 => text.push_str(&format!("{folder}/{file}\n")),
            1 => text.push_str(&format!("{}/{file}\n", folder.to_uppercase())),
            2 => text.push_str(&format!(
                "D:\\Other\\Root{}\\{file}\n",
                folder.replace('/', "\\")
            )),
            3 => text.push_str(&format!("../renamed/{row}.flac\n")),
            _ => text.push_str(&format!("/gone/{row}.flac\n")),
        }
    }
    (tracks, text)
}

/// Times a 100,000-row file against an `n`-track library and prints what it found. With
/// `misses`, every row is a path to no file and the file is ANSI (one `é`), so no row finds a
/// track and the Cyrillic and Central European readings are matched too: the slowest import.
fn time_import(n: usize, misses: bool) {
    let (tracks, mut text) = synthetic(n, MAX_M3U_ENTRIES);
    let bytes = if misses {
        text = String::from("#EXTM3U\n#PLAYLIST:Caf\u{e9}\n");
        for row in 0..MAX_M3U_ENTRIES {
            text.push_str(&format!(
                "#EXTINF:1,Nobody - Nothing {row}\n/gone/away/{row}.flac\n"
            ));
        }
        windows1252(&text)
    } else {
        text.into_bytes()
    };
    let started = std::time::Instant::now();
    let library = M3uLibrary::new(&tracks, &HashMap::new(), Platform::MacOs);
    let built = started.elapsed();
    let folder = FilePath::parse("/Users/me/Music/Lists");
    let started = std::time::Instant::now();
    let report = import_m3u_bytes(&bytes, None, Some(&folder), &library);
    let imported = started.elapsed();
    println!(
        "library {n}: prepared in {built:?}; {} rows ({} bytes, {:?}) parsed and resolved in \
         {imported:?}: {} found ({} exact, {} normalised, {} folder+name, {} tags, {} title), \
         {} not found",
        report.entries_total,
        bytes.len(),
        report.encoding,
        report.resolved.len(),
        report.count_by_kind(MatchKind::ExactPath),
        report.count_by_kind(MatchKind::NormalizedPath),
        report.count_by_kind(MatchKind::FolderAndName),
        report.count_by_kind(MatchKind::Tags),
        report.count_by_kind(MatchKind::Title),
        report.unresolved.len(),
    );
    assert_eq!(report.entries_total, MAX_M3U_ENTRIES);
    let expected = if misses { 0 } else { MAX_M3U_ENTRIES };
    assert_eq!(report.resolved.len(), expected);
}

// Measurements, run on request in release, one per process so each one's peak memory can be
// read (`/usr/bin/time -l` on macOS, `-v` on Linux):
// `cargo test --release -p lj-library --lib m3u_import_timing -- --ignored --nocapture`.

#[test]
#[ignore = "a measurement, run on request in release"]
fn m3u_import_timing_10k() {
    time_import(10_000, false);
}

#[test]
#[ignore = "a measurement, run on request in release"]
fn m3u_import_timing_50k() {
    time_import(50_000, false);
}

#[test]
#[ignore = "a measurement, run on request in release"]
fn m3u_import_timing_50k_ansi_misses() {
    time_import(50_000, true);
}

#[test]
fn the_synthetic_playlist_finds_every_row_by_the_step_meant_for_it() {
    // The timing test's input, small: each row form lands on its own step.
    let (tracks, text) = synthetic(200, 10);
    let library = M3uLibrary::new(&tracks, &HashMap::new(), Platform::MacOs);
    let report = import_m3u_bytes(
        text.as_bytes(),
        None,
        Some(&FilePath::parse("/Users/me/Music/Lists")),
        &library,
    );
    let kinds: Vec<MatchKind> = report.resolved.iter().map(|r| r.kind).collect();
    use MatchKind::*;
    assert_eq!(
        kinds,
        [
            ExactPath,
            NormalizedPath,
            FolderAndName,
            Tags,
            Tags,
            ExactPath,
            NormalizedPath,
            FolderAndName,
            Tags,
            Tags
        ]
    );
}
