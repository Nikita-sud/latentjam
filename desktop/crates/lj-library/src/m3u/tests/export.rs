// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: PlaylistM3uTest.kt (the encoding tests), then the desktop's own path forms, and the
// round trip through the parser and the resolver under each system's rules.

use std::collections::HashMap;

use crate::m3u::export::*;
use crate::m3u::parse::parse_m3u;
use crate::m3u::path::{FilePath, Platform};
use crate::m3u::resolve::{M3uLibrary, MatchKind, Resolution};
use crate::track::{TrackDescriptor, TrackId};

use Platform::{Linux, MacOs, Windows};

fn freestyler() -> TrackDescriptor {
    TrackDescriptor {
        title: Some("Freestyler".into()),
        artist: Some("Bomfunk MC's".into()),
        duration_ms: Some(306_000),
        folder_path: Some("Music".into()),
        ..TrackDescriptor::new("1")
    }
}

fn absolute(platform: Platform) -> ExportOptions {
    ExportOptions {
        paths: PathStyle::Absolute,
        platform,
    }
}

fn relative(platform: Platform) -> ExportOptions {
    ExportOptions {
        paths: PathStyle::Relative,
        platform,
    }
}

fn encode(
    tracks: &[TrackDescriptor],
    paths: &[(&str, &str)],
    folder: Option<&str>,
    options: ExportOptions,
) -> Vec<String> {
    let paths: HashMap<TrackId, String> = paths
        .iter()
        .map(|(id, p)| (TrackId::from(*id), p.to_string()))
        .collect();
    let folder = folder.map(FilePath::parse);
    let text = encode_m3u("Party", tracks, &paths, folder.as_ref(), options);
    assert!(text.ends_with('\n') && !text.contains('\r'));
    text.lines().map(str::to_string).collect()
}

#[test]
fn the_header_metadata_and_the_real_path_are_written() {
    assert_eq!(
        encode(
            &[freestyler()],
            &[("1", "/storage/emulated/0/Music/Freestyler.mp3")],
            None,
            absolute(Linux)
        ),
        [
            "#EXTM3U",
            "#PLAYLIST:Party",
            "#EXTINF:306,Bomfunk MC's - Freestyler",
            "/storage/emulated/0/Music/Freestyler.mp3",
        ]
    );
}

#[test]
fn without_a_real_path_the_folder_and_title_stand_in() {
    let lines = encode(&[freestyler()], &[], None, absolute(Linux));
    assert_eq!(lines.last().unwrap(), "Music/Freestyler");
}

#[test]
fn the_name_round_trips_and_line_breaks_become_spaces() {
    let text = encode_m3u(
        "Road\r\ntrip",
        [&freestyler()],
        &HashMap::new(),
        None,
        absolute(Linux),
    );
    assert_eq!(parse_m3u(&text).name.as_deref(), Some("Road  trip"));
}

#[test]
fn a_metadata_less_track_keeps_its_real_path_and_a_private_identity_hint() {
    let local = TrackDescriptor::new("opaque/pathless 🎧");
    let real = "/home/me/Music/unknown-file.bin";
    let lines = encode(
        std::slice::from_ref(&local),
        &[("opaque/pathless 🎧", real)],
        None,
        absolute(Linux),
    );
    assert_eq!(
        lines.last().unwrap(),
        real,
        "other players keep the real locator"
    );
    assert!(lines[lines.len() - 2].starts_with("#LATENTJAM-TRACK-ID:"));
    let text = lines.join("\n");
    assert_eq!(
        parse_m3u(&text).entries[0].private_id,
        Some(local.id.clone())
    );
    let paths = HashMap::from([(local.id.clone(), real.to_string())]);
    let library = M3uLibrary::new([&local], &paths, Linux);
    assert_eq!(
        library.resolve(&parse_m3u(&text).entries[0], None),
        Resolution::Found {
            track: local.id.clone(),
            kind: MatchKind::PrivateId
        }
    );
}

#[test]
fn a_track_with_nothing_to_write_gets_a_lossless_id_locator() {
    // A folder by itself is not a media locator.
    let local = TrackDescriptor {
        folder_path: Some("Downloads".into()),
        ..TrackDescriptor::new("opaque/\nUnicode 🎧")
    };
    let lines = encode(std::slice::from_ref(&local), &[], None, absolute(Linux));
    assert_eq!(lines.len(), 4);
    assert!(lines[3].starts_with("latentjam:track-id:"));
    assert_eq!(lines[2], "#EXTINF:-1,", "an unknown length is -1");
    let library = M3uLibrary::new([&local], &HashMap::new(), Linux);
    assert_eq!(
        library.resolve(&parse_m3u(&lines.join("\n")).entries[0], None),
        Resolution::Found {
            track: local.id,
            kind: MatchKind::PrivateId
        }
    );
}

#[test]
fn relative_rows_are_written_where_they_can_be_and_every_other_row_as_before() {
    let on_card = TrackDescriptor {
        title: Some("Elsewhere".into()),
        artist: Some("Someone".into()),
        ..TrackDescriptor::new("2")
    };
    let pathless = TrackDescriptor {
        title: Some("Imported".into()),
        folder_path: Some("Inbox".into()),
        ..TrackDescriptor::new("3")
    };
    assert_eq!(
        encode(
            &[freestyler(), on_card, pathless],
            &[
                ("1", "/storage/emulated/0/Music/Unsorted/Freestyler.mp3"),
                ("2", "/storage/1234-ABCD/Music/Elsewhere.mp3"),
            ],
            Some("/storage/emulated/0/Music/Playlists"),
            relative(Linux),
        ),
        [
            "#EXTM3U",
            "#PLAYLIST:Party",
            "#EXTINF:306,Bomfunk MC's - Freestyler",
            "../Unsorted/Freestyler.mp3",
            "#EXTINF:-1,Someone - Elsewhere",
            "/storage/1234-ABCD/Music/Elsewhere.mp3",
            "#EXTINF:-1,Imported",
            "Inbox/Imported",
        ]
    );
}

#[test]
fn absolute_style_or_no_folder_writes_the_same_absolute_rows() {
    let paths = [("1", "/home/me/Music/Freestyler.mp3")];
    let plain = encode(&[freestyler()], &paths, None, absolute(Linux));
    assert_eq!(
        plain,
        encode(
            &[freestyler()],
            &paths,
            Some("/home/me/Music"),
            absolute(Linux)
        )
    );
    assert_eq!(
        plain,
        encode(&[freestyler()], &paths, None, relative(Linux))
    );
}

#[test]
fn a_relative_name_that_would_read_as_a_comment_is_anchored() {
    let hit = TrackDescriptor {
        title: Some("Number One".into()),
        ..TrackDescriptor::new("hit")
    };
    let lines = encode(
        std::slice::from_ref(&hit),
        &[("hit", "/home/me/Music/#1 Hit.mp3")],
        Some("/home/me/Music"),
        relative(Linux),
    );
    assert_eq!(lines.last().unwrap(), "./#1 Hit.mp3");
    assert_eq!(
        parse_m3u(&lines.join("\n")).entries[0].locator,
        "./#1 Hit.mp3"
    );
    let leading_space = encode(
        &[hit],
        &[("hit", "/home/me/Music/ Spaced.mp3")],
        Some("/home/me/Music"),
        relative(Linux),
    );
    assert_eq!(leading_space.last().unwrap(), "./ Spaced.mp3");
}

#[test]
fn windows_paths_are_written_with_forward_slashes() {
    let t = freestyler();
    assert_eq!(
        encode(
            std::slice::from_ref(&t),
            &[("1", "C:\\Music\\Rock\\a.flac")],
            None,
            absolute(Windows)
        )[3],
        "C:/Music/Rock/a.flac"
    );
    assert_eq!(
        encode(
            std::slice::from_ref(&t),
            &[("1", "\\\\nas\\music\\a.flac")],
            None,
            absolute(Windows)
        )[3],
        "//nas/music/a.flac"
    );
    assert_eq!(
        encode(
            std::slice::from_ref(&t),
            &[("1", "C:\\Music\\Rock\\a.flac")],
            Some("c:\\music\\Lists"),
            relative(Windows)
        )[3],
        "../Rock/a.flac"
    );
    // Another drive stays absolute.
    assert_eq!(
        encode(
            &[t],
            &[("1", "D:\\Music\\a.flac")],
            Some("C:\\Lists"),
            relative(Windows)
        )[3],
        "D:/Music/a.flac"
    );
}

#[test]
fn a_path_no_plain_row_can_carry_becomes_a_file_uri() {
    let t = freestyler();
    let row = |path: &str, platform| {
        encode(
            std::slice::from_ref(&t),
            &[("1", path)],
            None,
            absolute(platform),
        )[3]
        .clone()
    };
    assert_eq!(row("/home/me/a\nb.mp3", Linux), "file:///home/me/a%0Ab.mp3");
    assert_eq!(
        row("/home/me/AC\\DC.mp3", Linux),
        "file:///home/me/AC%5CDC.mp3"
    );
    assert_eq!(
        row("/home/me/trailing .mp3 ", Linux),
        "file:///home/me/trailing%20.mp3%20"
    );
    assert_eq!(
        row("C:\\Music\\a\u{1}.flac", Windows),
        "file:///C:/Music/a%01.flac"
    );
    assert_eq!(
        row("\\\\nas\\m\\a\u{7f}.flac", Windows),
        "file://nas/m/a%7F.flac"
    );
    // Read back, each names its file again.
    for (path, platform) in [
        ("/home/me/a\nb.mp3", Linux),
        ("/home/me/trailing .mp3 ", Linux),
        ("C:\\Music\\a\u{1}#?%.flac", Windows),
        ("\\\\nas\\m\\a\u{7f}.flac", Windows),
    ] {
        let text = encode(
            std::slice::from_ref(&t),
            &[("1", path)],
            None,
            absolute(platform),
        )
        .join("\n");
        let paths = HashMap::from([(t.id.clone(), path.to_string())]);
        let library = M3uLibrary::new([&t], &paths, platform);
        assert_eq!(
            library.resolve(&parse_m3u(&text).entries[0], None),
            Resolution::Found {
                track: t.id.clone(),
                kind: MatchKind::ExactPath
            },
            "{path:?}"
        );
    }
}

#[test]
fn the_offered_file_name_is_safe_on_every_system() {
    assert_eq!(export_file_name("Road trip"), "Road trip.m3u8");
    assert_eq!(export_file_name("AC/DC: Live?"), "AC_DC_ Live_.m3u8");
    assert_eq!(export_file_name("  \n "), "playlist.m3u8");
    assert_eq!(export_file_name("a\nb"), "a b.m3u8");
    assert_eq!(export_file_name("CON"), "_CON.m3u8");
}

/// Desktop tracks of one album under `root`, as the catalog builds them.
fn album(root: &str, separator: &str) -> Vec<TrackDescriptor> {
    let names = [
        ("1", "01 Intro.flac", "Intro"),
        ("2", "02 Caf\u{e9} #2.flac", "Caf\u{e9} #2"),
        ("3", "03 - Same Name.flac", "Same Name"),
        ("4", "04 Same Name.flac", "Same Name"),
    ];
    names
        .iter()
        .map(|(id, file, title)| TrackDescriptor {
            title: Some(title.to_string()),
            artist: Some("Band".into()),
            duration_ms: Some(200_000 + id.parse::<i64>().unwrap()),
            folder_path: Some(format!("{root}{separator}Album")),
            file_name: Some(file.to_string()),
            ..TrackDescriptor::new(*id)
        })
        .collect()
}

#[test]
fn an_export_reads_back_as_the_same_tracks_in_order_on_every_system() {
    for (platform, root, separator, folder) in [
        (Linux, "/home/me/Music", "/", "/home/me/Music/Lists"),
        (MacOs, "/Users/me/Music", "/", "/Users/me/Music/Lists"),
        (Windows, "C:\\Music", "\\", "C:\\Music\\Lists"),
        (Windows, "\\\\nas\\music", "\\", "\\\\nas\\music\\Lists"),
    ] {
        let tracks = album(root, separator);
        // Playlist order, a repeat included.
        let order = [&tracks[3], &tracks[0], &tracks[2], &tracks[1], &tracks[0]];
        let library = M3uLibrary::new(&tracks, &HashMap::new(), platform);
        let folder = FilePath::parse(folder);
        for style in [PathStyle::Relative, PathStyle::Absolute] {
            let options = ExportOptions {
                paths: style,
                platform,
            };
            let text = encode_m3u("Mix", order, &HashMap::new(), Some(&folder), options);
            if style == PathStyle::Relative {
                assert!(text.contains("\n../Album/"), "{text}");
            }
            let read: Vec<Resolution> = parse_m3u(&text)
                .entries
                .iter()
                .map(|e| library.resolve(e, Some(&folder)))
                .collect();
            let expected: Vec<Resolution> = order
                .iter()
                .map(|t| Resolution::Found {
                    track: t.id.clone(),
                    kind: MatchKind::ExactPath,
                })
                .collect();
            assert_eq!(read, expected, "{platform:?} {style:?}\n{text}");
        }
    }
}

/// A fresh folder of this test process's own.
pub(super) fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("lj-library-m3u-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn an_export_file_is_written_whole_from_its_own_folder() {
    let dir = scratch("export");
    let music = dir.join("Music");
    let tracks = album(music.to_str().unwrap(), std::path::MAIN_SEPARATOR_STR);
    let target = dir.join("Lists").join(export_file_name("Mix"));
    let options = relative(Platform::current());
    export_m3u_file(&target, "Mix", &tracks, &HashMap::new(), options).unwrap();
    let written = std::fs::read(&target).unwrap();
    assert!(written.starts_with(
        b"#EXTM3U\n#PLAYLIST:Mix\n#EXTINF:200,Band - Intro\n../Music/Album/01 Intro.flac\n"
    ));
    // Replaced whole, leaving nothing beside it.
    export_m3u_file(&target, "Mix", &tracks[..1], &HashMap::new(), options).unwrap();
    assert_eq!(std::fs::read_dir(dir.join("Lists")).unwrap().count(), 1);
    assert_eq!(std::fs::read_to_string(&target).unwrap().lines().count(), 4);
    std::fs::remove_dir_all(&dir).unwrap();
}
