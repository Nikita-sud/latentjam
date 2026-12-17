// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: PlaylistM3uPathMatchTest.kt (aFileOnAnotherMachineOrAnotherSchemeIsNoPath,
// pathNamesAreNormalised) and PlaylistM3uTest.kt (the relativeM3uPath tests), with every path
// form under every system's rules.

use crate::m3u::path::*;
use crate::track::TrackId;

use Platform::{Linux, MacOs, Windows};

const ALL: [Platform; 3] = [Windows, MacOs, Linux];

fn path(s: &str) -> FilePath {
    FilePath::parse(s)
}

/// The file path a locator names, as `/`-joined text, or a marker for what else it is.
fn read(locator: &str) -> String {
    match classify_locator(locator) {
        Locator::File { path, .. } => path.to_slash_string(),
        Locator::PrivateId(id) => format!("id:{}", id.0),
        Locator::Stream { scheme } => format!("stream:{scheme}"),
        Locator::NotAFile => "not a file".to_string(),
    }
}

#[test]
fn every_path_form_reads_into_a_root_and_names() {
    let cases = [
        ("/Users/me/Music/a.flac", "/Users/me/Music/a.flac"),
        ("C:\\Music\\A\\b.flac", "C:/Music/A/b.flac"),
        ("c:/Music/b.flac", "C:/Music/b.flac"),
        ("D:", "D:/"),
        ("\\\\nas\\share\\Music\\a.mp3", "//nas/share/Music/a.mp3"),
        ("//nas/share/Music/a.mp3", "//nas/share/Music/a.mp3"),
        ("\\\\?\\C:\\Long\\a.mp3", "C:/Long/a.mp3"),
        ("\\\\?\\UNC\\nas\\share\\a.mp3", "//nas/share/a.mp3"),
        ("\\\\.\\D:\\a.mp3", "D:/a.mp3"),
        ("Music\\Rock\\a.mp3", "Music/Rock/a.mp3"),
        ("../../Music/./a.mp3", "../../Music/a.mp3"),
        ("./#1 Hit.mp3", "#1 Hit.mp3"),
        ("a/../../b.mp3", "../b.mp3"),
        ("/../x/../../a.mp3", "/a.mp3"),
        (
            "  /sdcard//Music/Old/../New/./a.mp3",
            "/sdcard/Music/New/a.mp3",
        ),
        ("Live: 2020/a.mp3", "Live: 2020/a.mp3"),
        ("C:name.mp3", "C:name.mp3"),
        ("///a.mp3", "/a.mp3"),
    ];
    for (written, expected) in cases {
        assert_eq!(
            path(written.trim()).to_slash_string(),
            expected,
            "{written}"
        );
    }
    assert_eq!(path("../../x").root, PathRoot::Relative { up: 2 });
    assert_eq!(path("C:\\a").root, PathRoot::Drive('C'));
    assert_eq!(
        path("\\\\NAS\\Share\\a").root,
        PathRoot::Unc {
            server: "NAS".into(),
            share: "Share".into()
        }
    );
    assert!(path("\\\\nas").names.is_empty());
    assert!(!path("Music/a.mp3").is_absolute());
    assert!(path("/a").is_absolute());
}

#[test]
fn file_uris_are_decoded_and_name_local_drives_and_shares() {
    assert_eq!(
        read("file:///Users/me/Music/Test%20Tones/01%20Opening.mp3"),
        "/Users/me/Music/Test Tones/01 Opening.mp3"
    );
    assert_eq!(
        read("FILE://localhost/a/100%25%20Pure%20%231.ogg"),
        "/a/100% Pure #1.ogg"
    );
    assert_eq!(
        read("file:/storage/emulated/0/a%20b.mp3"),
        "/storage/emulated/0/a b.mp3"
    );
    assert_eq!(read("file:///C:/Music/a%20b.flac"), "C:/Music/a b.flac");
    assert_eq!(read("file:///c|/Music/a.flac"), "C:/Music/a.flac");
    // Another authority is a network share (the phone gives up on it).
    assert_eq!(
        read("file://nas/share/Music/a.mp3"),
        "//nas/share/Music/a.mp3"
    );
    // A malformed escape keeps the path as written; an ANSI escape is read as Windows-1252.
    assert_eq!(read("file:///Music/a%2"), "/Music/a%2");
    assert_eq!(read("file:///Music/Caf%E9.mp3"), "/Music/Café.mp3");
    assert_eq!(read("file://nas"), "not a file");
    assert_eq!(read("file:///"), "not a file");
}

#[test]
fn streams_and_other_devices_rows_are_no_files() {
    assert_eq!(read("https://example.com/Music/a.mp3"), "stream:https");
    assert_eq!(read("HTTP://example.com:8000/radio"), "stream:http");
    assert_eq!(read("rtsp://cam/live"), "stream:rtsp");
    assert_eq!(
        read("content://media/external/audio/media/42"),
        "stream:content"
    );
    assert_eq!(read("/"), "not a file");
    assert_eq!(read("./.."), "not a file");
    assert_eq!(read("\\\\"), "not a file");
}

#[test]
fn a_private_id_locator_is_read_and_a_malformed_one_is_a_path() {
    assert_eq!(
        classify_locator("latentjam:track-id:6162"),
        Locator::PrivateId(TrackId::from("ab"))
    );
    assert_eq!(read("LATENTJAM:TRACK-ID:6162"), "id:ab");
    assert_eq!(read("latentjam:track-id:zz"), "latentjam:track-id:zz");
}

#[test]
fn a_plain_path_with_escapes_offers_its_decoded_reading_too() {
    let Locator::File { path, decoded } = classify_locator("Test%20Tones/a%20b.mp3") else {
        panic!("a file");
    };
    assert_eq!(path.to_slash_string(), "Test%20Tones/a%20b.mp3");
    assert_eq!(decoded.unwrap().to_slash_string(), "Test Tones/a b.mp3");
    let Locator::File { decoded, .. } = classify_locator("Music/a%2") else {
        panic!("a file");
    };
    assert_eq!(
        decoded, None,
        "a malformed escape offers no decoded reading"
    );
    let Locator::File { decoded, .. } = classify_locator("100% Pure.ogg") else {
        panic!("a file");
    };
    assert_eq!(decoded, None);
    assert_eq!(
        percent_decode("M%C3%BAsica/%C3%A4.mp3").as_deref(),
        Some("Música/ä.mp3")
    );
    assert_eq!(percent_decode("a+b").as_deref(), Some("a+b"));
    assert_eq!(percent_decode("%zz"), None);
    assert_eq!(percent_decode("Caf%E9 %C3%A9").as_deref(), Some("Café Ã©"));
}

#[test]
fn keys_fold_case_on_windows_and_macos_and_the_unicode_form_on_macos() {
    let composed = path("/Music/Caf\u{e9}/R\u{ea}ve.MP3");
    let decomposed = path("/music/Cafe\u{301}/Re\u{302}ve.mp3");
    assert_eq!(composed.key(MacOs), decomposed.key(MacOs));
    assert_ne!(
        composed.key(Windows),
        decomposed.key(Windows),
        "NTFS keeps code points"
    );
    assert_ne!(composed.key(Linux), decomposed.key(Linux));
    let upper = path("C:\\MUSIC\\Song.mp3");
    let lower = path("c:/music/song.MP3");
    assert_eq!(upper.key(Windows), lower.key(Windows));
    assert_ne!(upper.exact_key(), lower.exact_key());
    assert_ne!(path("/a/B.mp3").key(Linux), path("/a/b.mp3").key(Linux));
    assert_eq!(
        path("\\\\NAS\\Share\\a").key(Windows),
        path("//nas/share/A").key(Windows)
    );
    // The share's own name compares as names do on Linux.
    assert_ne!(
        path("//nas/Share/a").key(Linux),
        path("//NAS/share/a").key(Linux)
    );
    assert_eq!(
        fold_name("\u{130}", Windows),
        "i\u{307}",
        "Kotlin's root-locale lowercase"
    );
}

#[test]
fn relative_rows_resolve_against_the_playlist_folder() {
    let folder = path("/Users/me/Music/Playlists");
    for platform in ALL {
        assert_eq!(
            path("../Rock/a.mp3")
                .resolved_against(&folder, platform)
                .to_slash_string(),
            "/Users/me/Music/Rock/a.mp3"
        );
        assert_eq!(
            path("../../../../../../a.mp3")
                .resolved_against(&folder, platform)
                .to_slash_string(),
            "/a.mp3"
        );
        assert_eq!(
            path("/elsewhere/a.mp3")
                .resolved_against(&folder, platform)
                .to_slash_string(),
            "/elsewhere/a.mp3"
        );
    }
    let windows_folder = path("D:\\Playlists");
    assert_eq!(
        path("..\\Music\\a.mp3")
            .resolved_against(&windows_folder, Windows)
            .to_slash_string(),
        "D:/Music/a.mp3"
    );
    // A root path is on the playlist's own drive on Windows, and stays itself elsewhere.
    assert_eq!(
        path("\\Music\\a.mp3")
            .resolved_against(&windows_folder, Windows)
            .to_slash_string(),
        "D:/Music/a.mp3"
    );
    assert_eq!(
        path("\\Music\\a.mp3")
            .resolved_against(&windows_folder, MacOs)
            .to_slash_string(),
        "/Music/a.mp3"
    );
    let share = path("\\\\nas\\music\\Playlists");
    assert_eq!(
        path("../A/b.mp3")
            .resolved_against(&share, Windows)
            .to_slash_string(),
        "//nas/music/A/b.mp3"
    );
    // A relative folder resolves nothing.
    assert_eq!(
        path("a.mp3")
            .resolved_against(&path("Music"), Linux)
            .to_slash_string(),
        "a.mp3"
    );
}

fn relative(target: &str, folder: &str, platform: Platform) -> Option<String> {
    path(target)
        .relative_to(&path(folder), platform)
        .map(|p| p.to_slash_string())
}

#[test]
fn a_relative_path_climbs_from_the_playlist_folder() {
    for platform in ALL {
        assert_eq!(
            relative(
                "/Users/me/Music/Unsorted/track.mp3",
                "/Users/me/Music/Playlists",
                platform
            )
            .as_deref(),
            Some("../Unsorted/track.mp3")
        );
        assert_eq!(
            relative("/Users/me/Music/track.mp3", "/Users/me/Music", platform).as_deref(),
            Some("track.mp3")
        );
        assert_eq!(
            relative("/Users/me/Music/Album/t.mp3", "/Users/me/Music", platform).as_deref(),
            Some("Album/t.mp3")
        );
        assert_eq!(
            relative("/home/me/Music/b.flac", "/home/me/Documents/x/y", platform).as_deref(),
            Some("../../../Music/b.flac")
        );
        // Dot segments and repeated slashes are resolved first; a trailing slash changes nothing.
        assert_eq!(
            relative(
                "/home//me/Music/Rock/../Unsorted/./t.mp3",
                "/home/me/Music/./Playlists//",
                platform
            )
            .as_deref(),
            Some("../Unsorted/t.mp3")
        );
    }
}

#[test]
fn a_relative_path_never_crosses_volumes_or_climbs_to_the_system_root() {
    for platform in ALL {
        // Only two absolute paths have a relative path.
        assert_eq!(relative("/a/b.mp3", "a", platform), None);
        assert_eq!(relative("a/b.mp3", "/a", platform), None);
        // The folder itself, or one above it, is no file below it.
        assert_eq!(relative("/a/Music", "/a/Music", platform), None);
        assert_eq!(relative("/a/Music", "/a/Music/Playlists", platform), None);
        // Different drives and shares.
        assert_eq!(relative("C:/Music/a.mp3", "D:/Music", platform), None);
        assert_eq!(relative("//nas/a/x.mp3", "//nas/b/x", platform), None);
        assert_eq!(relative("C:/Music/a.mp3", "/Music", platform), None);
    }
    // The root file system: no shared folder, no relative path.
    assert_eq!(relative("/opt/a.mp3", "/Users/me", MacOs), None);
    assert_eq!(relative("/opt/a.mp3", "/home/me", Linux), None);
    // Mounted volumes on macOS and Linux.
    assert_eq!(relative("/Volumes/A/a.mp3", "/Volumes/B/x", MacOs), None);
    assert_eq!(relative("/Volumes/A/a.mp3", "/Users/me", MacOs), None);
    assert_eq!(relative("/media/me/A/a.mp3", "/media/me/B", Linux), None);
    assert_eq!(
        relative("/run/media/me/A/a.mp3", "/run/media/me/B", Linux),
        None
    );
    assert_eq!(relative("/mnt/a/x.mp3", "/mnt/b", Linux), None);
    // Within one volume the climb may reach its root: the playlist works wherever it is mounted.
    assert_eq!(
        relative("/Volumes/Ext/Music/a.mp3", "/Volumes/Ext/Playlists", MacOs).as_deref(),
        Some("../Music/a.mp3")
    );
    assert_eq!(
        relative("/media/me/USB/Music/a.mp3", "/media/me/USB/Lists", Linux).as_deref(),
        Some("../Music/a.mp3")
    );
    assert_eq!(
        relative("C:/a.flac", "C:/Playlists", Windows).as_deref(),
        Some("../a.flac")
    );
    assert_eq!(
        relative("//nas/music/A/b.mp3", "//NAS/music/Lists", Windows).as_deref(),
        Some("../A/b.mp3")
    );
}

#[test]
fn folders_compare_as_the_system_compares_names() {
    assert_eq!(
        relative("C:/MUSIC/Rock/a.mp3", "c:/music/Lists", Windows).as_deref(),
        Some("../Rock/a.mp3")
    );
    assert_eq!(
        relative("/Users/Me/Caf\u{e9}/a.mp3", "/users/me/Cafe\u{301}", MacOs).as_deref(),
        Some("a.mp3")
    );
    // Linux: `Music` and `music` are two folders.
    assert_eq!(
        relative("/home/me/Music/a.mp3", "/home/me/music", Linux).as_deref(),
        Some("../Music/a.mp3")
    );
}

#[test]
fn every_platform_names_itself() {
    let current = Platform::current();
    #[cfg(target_os = "macos")]
    assert_eq!(current, MacOs);
    #[cfg(windows)]
    assert_eq!(current, Windows);
    #[cfg(target_os = "linux")]
    assert_eq!(current, Linux);
    assert!(Windows.ignores_case() && MacOs.ignores_case() && !Linux.ignores_case());
    assert!(MacOs.ignores_unicode_form() && !Windows.ignores_unicode_form());
}
