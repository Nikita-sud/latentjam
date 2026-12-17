// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: PlaylistM3uTest.kt (the matching tests) and PlaylistM3uPathMatchTest.kt, ported with
// the phone's expectations, then the desktop's whole-path steps under each system's rules.

use std::collections::HashMap;

use crate::kt;
use crate::m3u::parse::parse_m3u;
use crate::m3u::path::{FilePath, Platform};
use crate::m3u::resolve::*;
use crate::track::{TrackDescriptor, TrackId};

use Platform::{Linux, MacOs, Windows};

/// A track with a folder (relative to its volume, as the phone keeps it) and a file name, its
/// duration `seconds` and 400 ms.
pub(super) fn song(
    id: &str,
    folder: Option<&str>,
    file: &str,
    title: Option<&str>,
    artist: Option<&str>,
    seconds: Option<i64>,
) -> TrackDescriptor {
    TrackDescriptor {
        title: title.map(str::to_string),
        artist: artist.map(str::to_string),
        duration_ms: seconds.map(|s| s * 1000 + 400),
        audio_uri: Some(format!("content://media/external/audio/media/{id}")),
        folder_path: folder.map(str::to_string),
        file_name: Some(file.to_string()),
        ..TrackDescriptor::new(id)
    }
}

/// A track known by its tags alone, like a song of the iOS Music library.
fn tagged(id: &str, title: Option<&str>, artist: Option<&str>, ms: Option<i64>) -> TrackDescriptor {
    TrackDescriptor {
        title: title.map(str::to_string),
        artist: artist.map(str::to_string),
        duration_ms: ms,
        ..TrackDescriptor::new(id)
    }
}

fn resolve_with(
    m3u: &str,
    library: &[TrackDescriptor],
    paths: &HashMap<TrackId, String>,
    platform: Platform,
    folder: Option<&str>,
) -> Vec<Resolution> {
    let library = M3uLibrary::new(library, paths, platform);
    let folder = folder.map(FilePath::parse);
    parse_m3u(m3u)
        .entries
        .iter()
        .map(|e| library.resolve(e, folder.as_ref()))
        .collect()
}

fn ids(resolutions: &[Resolution]) -> Vec<Option<&str>> {
    resolutions
        .iter()
        .map(|r| match r {
            Resolution::Found { track, .. } => Some(track.value()),
            _ => None,
        })
        .collect()
}

/// The phone's `matchM3uEntries`: names only, no playlist folder.
fn matched(m3u: &str, library: &[TrackDescriptor]) -> Vec<Option<String>> {
    matched_with(m3u, library, &HashMap::new())
}

fn matched_with(
    m3u: &str,
    library: &[TrackDescriptor],
    paths: &HashMap<TrackId, String>,
) -> Vec<Option<String>> {
    let resolutions = resolve_with(m3u, library, paths, Linux, None);
    // The steps after the whole-path ones are the same under every system's rules.
    for platform in [Windows, MacOs] {
        assert_eq!(
            ids(&resolutions),
            ids(&resolve_with(m3u, library, paths, platform, None)),
            "{platform:?}"
        );
    }
    ids(&resolutions)
        .into_iter()
        .map(|id| id.map(str::to_string))
        .collect()
}

fn some(ids: &[Option<&str>]) -> Vec<Option<String>> {
    ids.iter().map(|id| id.map(str::to_string)).collect()
}

fn freestyler() -> TrackDescriptor {
    TrackDescriptor {
        folder_path: Some("Music".into()),
        ..tagged("1", Some("Freestyler"), Some("Bomfunk MC's"), Some(306_000))
    }
}

// --- PlaylistM3uTest ---

#[test]
fn matching_prefers_the_file_name_stem_then_the_extinf_title() {
    let other = tagged("2", Some("Other Song"), Some("Someone"), None);
    assert_eq!(
        matched(
            "#EXTM3U\n#EXTINF:306,Y\n/anywhere/freestyler.mp3\n#EXTINF:1,Someone - Other Song\n\
             /renamed/file123.flac\n#EXTINF:1,Unknown - Missing\n/gone/missing.mp3",
            &[freestyler(), other],
        ),
        some(&[Some("1"), Some("2"), None])
    );
}

#[test]
fn exact_artist_and_title_win_when_several_tracks_share_the_title() {
    let first = tagged("first", Some("Intro"), Some("Artist A"), Some(61_000));
    let intended = tagged("intended", Some("Intro"), Some("Artist B"), Some(62_000));
    assert_eq!(
        matched(
            "#EXTM3U\n#EXTINF:62,Artist B - Intro\n/a/path/intro.mp3",
            &[first, intended]
        ),
        some(&[Some("intended")])
    );
}

#[test]
fn an_ambiguous_bare_title_never_picks_the_first_library_row() {
    let duplicates = [
        tagged("a", Some("Intro"), Some("Artist A"), None),
        tagged("b", Some("Intro"), Some("Artist B"), None),
    ];
    let resolutions = resolve_with(
        "#EXTM3U\n/somewhere/intro.mp3",
        &duplicates,
        &HashMap::new(),
        Linux,
        None,
    );
    assert_eq!(
        resolutions,
        [Resolution::NotFound(UnresolvedReason::Ambiguous)]
    );
}

#[test]
fn a_whole_file_name_stem_title_wins_before_an_artist_title_reading() {
    let whole = tagged("whole-title", Some("Artist - Song"), None, None);
    let pair = tagged("artist-title-pair", Some("Song"), Some("Artist"), None);
    assert_eq!(
        matched("#EXTM3U\nArtist - Song.mp3", &[pair, whole]),
        some(&[Some("whole-title")])
    );
}

#[test]
fn an_exact_duration_conservatively_tells_identical_tags_apart() {
    let short = tagged("short", Some("Live"), Some("Band"), Some(181_900));
    let long = tagged("long", Some("Live"), Some("Band"), Some(245_100));
    assert_eq!(
        matched(
            "#EXTM3U\n#EXTINF:245,Band - Live\nrenamed-file.flac",
            &[short, long]
        ),
        some(&[Some("long")])
    );
}

#[test]
fn ambiguous_exact_tags_do_not_fall_through_to_an_unrelated_same_title_track() {
    let library = [
        tagged("band-a", Some("Live"), Some("Band"), Some(180_000)),
        tagged("band-b", Some("Live"), Some("Band"), Some(180_000)),
        tagged(
            "unrelated",
            Some("Live"),
            Some("Someone Else"),
            Some(245_000),
        ),
    ];
    assert_eq!(
        matched("#EXTINF:245,Band - Live\nLive.mp3", &library),
        some(&[None])
    );
}

/// 20 seconds by "Another Artist", with no file name: the iOS Music library's kind of track.
fn intro() -> TrackDescriptor {
    tagged("intro", Some("Intro"), Some("Another Artist"), Some(20_400))
}

#[test]
fn no_tag_step_accepts_a_track_the_rows_duration_contradicts() {
    let resolutions = resolve_with(
        "#EXTINF:200,Another Artist - Intro\nrenamed-file.flac\n#EXTINF:200,Intro\n/x/Intro.m4a\n\
         #EXTINF:200,Intro\nrenamed-file.flac\n#EXTINF:200,Something\n/x/Another Artist - Intro.m4a",
        &[intro()],
        &HashMap::new(),
        Linux,
        None,
    );
    assert_eq!(
        resolutions,
        vec![Resolution::NotFound(UnresolvedReason::Contradicted); 4]
    );
}

#[test]
fn a_title_match_is_rejected_when_the_row_names_another_artist() {
    // -1 carries no duration, so only the artist speaks.
    assert_eq!(
        matched(
            "#EXTINF:-1,Other Artist - Intro\n/x/Intro.m4a\n#EXTINF:-1,Other Artist - Intro\n\
             renamed-file.flac\n#EXTINF:-1,Other Artist - Something\n/x/Another Artist - Intro.m4a",
            &[intro()],
        ),
        some(&[None, None, None])
    );
}

#[test]
fn a_title_match_stands_when_the_row_agrees_or_says_nothing() {
    assert_eq!(
        matched(
            "#EXTINF:21,ANOTHER ARTIST - intro\n/x/Intro.m4a\n#EXTINF:-1,Intro\nrenamed-file.flac\n\
             /x/Intro.m4a\n#EXTINF:18,Another Artist - Something\n/x/Another Artist - Intro.m4a",
            &[intro()],
        ),
        some(&[Some("intro"); 4])
    );
}

#[test]
fn a_row_naming_one_credited_artist_names_the_tracks_artist() {
    // Desktop addition: the catalog's credit joins several artists, a row may name one.
    let duet = TrackDescriptor {
        artists: vec!["Alpha".into(), "Beta".into()],
        ..tagged("duet", Some("Duet"), Some("Alpha, Beta"), Some(200_000))
    };
    assert_eq!(
        matched(
            "#EXTINF:200,Beta - Duet\nrenamed.flac\n#EXTINF:200,Gamma - Duet\nrenamed.flac",
            &[duet],
        ),
        some(&[Some("duet"), None])
    );
}

#[test]
fn a_contradicted_candidate_lets_a_later_step_find_the_right_track() {
    let real = tagged("real", Some("Real Song"), Some("Band"), Some(200_300));
    // The file name says "Intro", but the label says "Real Song", 200 seconds.
    assert_eq!(
        matched("#EXTINF:200,Real Song\n/x/Intro.m4a", &[intro(), real]),
        some(&[Some("real")])
    );
}

#[test]
fn decomposed_rows_match_composed_tags_and_the_artist_check_agrees() {
    // "o\u{301}" is decomposed (NFD, a file name from a Mac), "\u{f3}" composed (NFC).
    let joga = tagged("joga", Some("J\u{f3}ga"), Some("Bj\u{f6}rk"), Some(305_000));
    assert_eq!(
        matched(
            "#EXTINF:305,Bjo\u{308}rk - Jo\u{301}ga\nrenamed-file.flac\n/Users/me/Music/Jo\u{301}ga.m4a\n\
             #EXTINF:-1,Bjo\u{308}rk - Something\n/Users/me/Music/Jo\u{301}ga.m4a\n\
             #EXTINF:-1,Jo\u{301}ga\nrenamed-file.flac",
            &[joga],
        ),
        some(&[Some("joga"); 4])
    );
}

#[test]
fn composed_rows_match_decomposed_tags() {
    let hoppipolla = tagged(
        "hoppipolla",
        Some("Hoppi\u{301}polla"),
        Some("Sigur Ro\u{301}s"),
        Some(268_000),
    );
    assert_eq!(
        matched(
            "#EXTINF:268,Sigur R\u{f3}s - Hopp\u{ed}polla\nrenamed-file.flac\n/x/Hopp\u{ed}polla.mp3",
            &[hoppipolla],
        ),
        some(&[Some("hoppipolla"); 2])
    );
}

fn hint(id: &str) -> String {
    format!("#LATENTJAM-TRACK-ID:{}", kt::encode_hex(id))
}

#[test]
fn a_private_id_hint_that_names_another_song_here_is_not_believed() {
    // Exported on one phone, where "#SELFIE" is row 57 (a title opening with '#' cannot be
    // written in EXTINF, so the row carries the private id). Imported where row 57 is another
    // song and the same file is row 900.
    let path = "/storage/emulated/0/Music/Chainsmokers/#SELFIE.mp3";
    let m3u = format!(
        "#EXTM3U\n#EXTINF:183,The Chainsmokers - #SELFIE\n{}\n{path}",
        hint("57")
    );
    let exported = song(
        "57",
        Some("Music/Chainsmokers"),
        "#SELFIE.mp3",
        Some("#SELFIE"),
        Some("The Chainsmokers"),
        Some(183),
    );
    let same = TrackDescriptor {
        id: TrackId::from("900"),
        ..exported.clone()
    };
    let other = song(
        "57",
        Some("Music/Queen"),
        "Bohemian Rhapsody.mp3",
        Some("Bohemian Rhapsody"),
        Some("Queen"),
        Some(354),
    );
    let paths = HashMap::from([
        (same.id.clone(), path.to_string()),
        (
            other.id.clone(),
            "/storage/emulated/0/Music/Queen/Bohemian Rhapsody.mp3".to_string(),
        ),
    ]);
    let resolutions = resolve_with(&m3u, &[same, other], &paths, Linux, None);
    assert_eq!(
        resolutions,
        [Resolution::Found {
            track: TrackId::from("900"),
            kind: MatchKind::ExactPath
        }]
    );
    // On the machine that wrote it the hint still names its row.
    let paths = HashMap::from([(exported.id.clone(), path.to_string())]);
    assert_eq!(
        resolve_with(&m3u, &[exported], &paths, Linux, None),
        [Resolution::Found {
            track: TrackId::from("57"),
            kind: MatchKind::PrivateId
        }]
    );
}

#[test]
fn a_private_id_hint_still_follows_a_file_renamed_on_the_same_machine() {
    // Written for a track with no title to match by; renamed since, nothing else has the old name.
    let m3u = format!(
        "#EXTINF:183,A - B\n{}\n/storage/emulated/0/Music/a.mp3",
        hint("57")
    );
    let renamed = song("57", Some("Music"), "b.mp3", None, Some("A - B"), Some(183));
    let paths = HashMap::from([(renamed.id.clone(), "/storage/emulated/0/Music/b.mp3".into())]);
    assert_eq!(matched_with(&m3u, &[renamed], &paths), some(&[Some("57")]));
}

#[test]
fn an_unknown_private_id_hint_falls_back_to_ordinary_safe_matching() {
    let known = tagged("known", Some("Freestyler"), Some("Bomfunk MC's"), None);
    let m3u = format!(
        "#EXTINF:306,Bomfunk MC's - Freestyler\n{}\n/elsewhere/freestyler.mp3",
        hint("missing")
    );
    assert_eq!(matched(&m3u, &[known]), some(&[Some("known")]));
}

#[test]
fn a_private_id_locator_finds_its_track_unless_the_duration_rules_it_out() {
    let local = tagged("opaque/\nUnicode 🎧", None, None, Some(100_000));
    let locator = format!(
        "latentjam:track-id:{}",
        kt::encode_hex("opaque/\nUnicode 🎧")
    );
    assert_eq!(
        matched(
            &format!("#EXTINF:100,x\n{locator}\n#EXTINF:300,x\n{locator}\n{locator}"),
            &[local]
        ),
        some(&[
            Some("opaque/\nUnicode 🎧"),
            None,
            Some("opaque/\nUnicode 🎧")
        ])
    );
}

// --- PlaylistM3uPathMatchTest ---

/// Tags that say nothing about the file name. Two albums share song titles, and two files share
/// a name.
fn library() -> Vec<TrackDescriptor> {
    vec![
        song(
            "1",
            Some("Music/Test Tones/Disc One"),
            "01 Opening Tone.mp3",
            Some("Opening"),
            Some("Tone Lab"),
            Some(31),
        ),
        song(
            "2",
            Some("Music/Test Tones/Disc One"),
            "02 - Second Tone.mp3",
            Some("Second"),
            Some("Tone Lab"),
            Some(32),
        ),
        song(
            "3",
            Some("Music/Test Tones/Disc Two"),
            "01 Opening Tone.mp3",
            Some("Opening"),
            Some("Tone Lab"),
            Some(41),
        ),
        song(
            "4",
            Some("Music/Test Tones/Disc Two"),
            "Intro.flac",
            Some("Intro"),
            Some("Tone Lab"),
            Some(42),
        ),
        song(
            "5",
            Some("Music/Other Band/Live"),
            "Intro.flac",
            Some("Intro"),
            Some("Other Band"),
            Some(43),
        ),
        song(
            "6",
            Some("Download/Telegram"),
            "tone_a440 (1).mp3",
            Some("A440"),
            None,
            Some(50),
        ),
        song(
            "7",
            Some("Music/Symbols"),
            "100% Pure #1.ogg",
            Some("Pure"),
            Some("Tone Lab"),
            Some(60),
        ),
        song(
            "8",
            None,
            "root level.mp3",
            Some("Root"),
            Some("Tone Lab"),
            Some(70),
        ),
    ]
}

/// A Musicolet-style export: the phone's own absolute paths under a bare `#EXTM3U`.
const MUSICOLET: &str = "#EXTM3U
/storage/emulated/0/Music/Test Tones/Disc One/01 Opening Tone.mp3
/storage/emulated/0/Music/Test Tones/Disc One/02 - Second Tone.mp3
/storage/emulated/0/Music/Test Tones/Disc Two/01 Opening Tone.mp3
/storage/emulated/0/Music/Test Tones/Disc Two/Intro.flac
/storage/emulated/0/Music/Other Band/Live/Intro.flac
/storage/emulated/0/Download/Telegram/tone_a440 (1).mp3
/storage/emulated/0/Music/Symbols/100% Pure #1.ogg
/storage/emulated/0/root level.mp3";

#[test]
fn a_musicolet_export_finds_every_track_by_its_path() {
    assert_eq!(
        matched(MUSICOLET, &library()),
        some(&["1", "2", "3", "4", "5", "6", "7", "8"].map(Some))
    );
}

#[test]
fn windows_line_endings_and_a_byte_order_mark_change_nothing() {
    let windows = format!("\u{FEFF}{}\r\n", MUSICOLET.replace('\n', "\r\n"));
    assert_eq!(
        matched(MUSICOLET, &library()),
        matched(&windows, &library())
    );
}

#[test]
fn any_root_above_the_library_folders_matches() {
    let m3u = "/sdcard/Music/Test Tones/Disc One/01 Opening Tone.mp3
/storage/1A2B-3C4D/Music/Test Tones/Disc Two/01 Opening Tone.mp3
/mnt/media_rw/1A2B-3C4D/Music/Other Band/Live/Intro.flac
/home/someone/Music/Test Tones/Disc Two/Intro.flac
/Users/someone/Music/Test Tones/Disc One/02 - Second Tone.mp3";
    assert_eq!(
        matched(m3u, &library()),
        some(&["1", "3", "5", "4", "2"].map(Some))
    );
}

#[test]
fn windows_paths_use_backslashes_and_drive_letters() {
    let m3u = "D:\\Music\\Test Tones\\Disc Two\\Intro.flac
C:\\Users\\someone\\Music\\Other Band\\Live\\Intro.flac
\\\\nas\\share\\Music\\Test Tones\\Disc One\\01 Opening Tone.mp3
Music\\Test Tones\\Disc Two\\01 Opening Tone.mp3";
    assert_eq!(
        matched(m3u, &library()),
        some(&["4", "5", "1", "3"].map(Some))
    );
}

#[test]
fn relative_paths_match_whatever_folder_the_playlist_sat_in() {
    let m3u = "../Test Tones/Disc One/01 Opening Tone.mp3
../../Music/./Test Tones/Disc Two/Intro.flac
Live/Intro.flac
./Disc Two/01 Opening Tone.mp3
Test Tones/Disc One/../Disc One/02 - Second Tone.mp3";
    assert_eq!(
        matched(m3u, &library()),
        some(&["1", "4", "5", "3", "2"].map(Some))
    );
}

#[test]
fn a_bare_file_name_matches_when_only_one_file_has_it() {
    assert_eq!(
        matched("tone_a440 (1).mp3\nIntro.flac", &library()),
        some(&[Some("6"), None])
    );
}

#[test]
fn file_uris_and_escaped_paths_are_decoded() {
    let m3u = "file:///storage/emulated/0/Music/Test%20Tones/Disc%20One/01%20Opening%20Tone.mp3
file://localhost/storage/emulated/0/Music/Symbols/100%25%20Pure%20%231.ogg
file:/storage/emulated/0/Download/Telegram/tone_a440%20(1).mp3
/storage/emulated/0/Music/Test%20Tones/Disc%20Two/Intro.flac";
    assert_eq!(
        matched(m3u, &library()),
        some(&["1", "7", "6", "4"].map(Some))
    );
}

#[test]
fn a_percent_sign_that_is_part_of_the_name_is_not_decoded() {
    let mut tracks = vec![
        song(
            "lit",
            Some("Music"),
            "a%20b.mp3",
            Some("Literal"),
            Some("X"),
            None,
        ),
        song(
            "spc",
            Some("Music"),
            "a b.mp3",
            Some("Spaced"),
            Some("X"),
            None,
        ),
    ];
    tracks.extend(library());
    assert_eq!(
        matched(
            "/sdcard/Music/a%20b.mp3\n/sdcard/Music/a b.mp3\n/sdcard/Music/Symbols/100% Pure #1.ogg",
            &tracks,
        ),
        some(&[Some("lit"), Some("spc"), Some("7")])
    );
}

#[test]
fn file_names_that_differ_from_their_titles_still_match() {
    let mut tracks = vec![song(
        "r",
        Some("Music/Rips"),
        "Track 07 (2019 remaster).mp3",
        Some("Completely Different"),
        Some("Band"),
        None,
    )];
    tracks.extend(library());
    assert_eq!(
        matched(
            "/storage/emulated/0/Music/Rips/Track 07 (2019 remaster).mp3",
            &tracks
        ),
        some(&[Some("r")])
    );
}

#[test]
fn duplicate_titles_and_file_names_are_told_apart_by_their_folders() {
    let m3u = "#EXTM3U
#EXTINF:-1,Tone Lab - Opening
/storage/emulated/0/Music/Test Tones/Disc Two/01 Opening Tone.mp3
#EXTINF:-1,Intro
/storage/emulated/0/Music/Other Band/Live/Intro.flac
#EXTINF:-1,Tone Lab - Opening
/storage/emulated/0/Music/Test Tones/Disc One/01 Opening Tone.mp3";
    assert_eq!(matched(m3u, &library()), some(&["3", "5", "1"].map(Some)));
}

#[test]
fn the_same_folder_on_two_volumes_is_told_apart_by_the_volume_when_paths_are_known() {
    let internal = song(
        "int",
        Some("Music/Album"),
        "Song.mp3",
        Some("Song"),
        Some("Band"),
        Some(200),
    );
    let sd_card = song(
        "sd",
        Some("Music/Album"),
        "Song.mp3",
        Some("Song"),
        Some("Band"),
        Some(200),
    );
    let paths = HashMap::from([
        (
            internal.id.clone(),
            "/storage/emulated/0/Music/Album/Song.mp3".to_string(),
        ),
        (
            sd_card.id.clone(),
            "/storage/1A2B-3C4D/Music/Album/Song.mp3".to_string(),
        ),
    ]);
    assert_eq!(
        matched_with(
            "/storage/1A2B-3C4D/Music/Album/Song.mp3\n/storage/emulated/0/Music/Album/Song.mp3\n\
             /sdcard/Music/Album/Song.mp3",
            &[internal, sd_card],
            &paths,
        ),
        some(&[Some("sd"), Some("int"), Some("int")])
    );
}

#[test]
fn identical_copies_that_nothing_tells_apart_stay_unmatched() {
    let internal = song(
        "int",
        Some("Music/Album"),
        "Song.mp3",
        Some("Song"),
        Some("Band"),
        Some(200),
    );
    let sd_card = song(
        "sd",
        Some("Music/Album"),
        "Song.mp3",
        Some("Song"),
        Some("Band"),
        Some(200),
    );
    assert_eq!(
        resolve_with(
            "#EXTINF:200,Band - Song\n/storage/1A2B-3C4D/Music/Album/Song.mp3",
            &[internal, sd_card],
            &HashMap::new(),
            Linux,
            None,
        ),
        [Resolution::NotFound(UnresolvedReason::Ambiguous)]
    );
}

#[test]
fn a_tie_on_the_path_is_resolved_by_exact_duration_as_tags_are() {
    let short = song(
        "short",
        Some("Music/Album"),
        "Song.mp3",
        Some("Song"),
        Some("Band"),
        Some(180),
    );
    let long = song(
        "long",
        Some("Music/Album"),
        "Song.mp3",
        Some("Song"),
        Some("Band"),
        Some(245),
    );
    assert_eq!(
        matched(
            "#EXTINF:245,x\n/sdcard/Music/Album/Song.mp3\n#EXTINF:300,x\n/sdcard/Music/Album/Song.mp3",
            &[short, long],
        ),
        some(&[Some("long"), None])
    );
}

#[test]
fn an_album_hint_tells_apart_what_the_duration_cannot() {
    // Desktop addition: #EXTALB breaks a tie that duration leaves.
    let a = TrackDescriptor {
        album: Some("First".into()),
        ..tagged("a", Some("Live"), Some("Band"), Some(180_000))
    };
    let b = TrackDescriptor {
        album: Some("Second".into()),
        ..tagged("b", Some("Live"), Some("Band"), Some(180_000))
    };
    assert_eq!(
        matched(
            "#EXTINF:180,Band - Live\n#EXTALB:second\nx.flac\n#EXTINF:180,Band - Live\nx.flac",
            &[a, b],
        ),
        some(&[Some("b"), None])
    );
}

#[test]
fn a_generic_file_name_in_a_folder_no_library_file_shares_is_ambiguous() {
    assert_eq!(
        matched(
            "/storage/emulated/0/Music/Test Tones/Disc Three/01 Opening Tone.mp3",
            &library()
        ),
        some(&[None])
    );
}

#[test]
fn a_file_name_found_only_in_another_folder_yields_to_extinf_tags() {
    let other = song(
        "tagged",
        Some("Music/Elsewhere"),
        "opening-tone-final.mp3",
        Some("Real Opening"),
        Some("Real Band"),
        Some(99),
    );
    let only_copy = song(
        "name-only",
        Some("Music/Somewhere"),
        "Unique Name.mp3",
        Some("Unrelated"),
        Some("Someone"),
        Some(100),
    );
    assert_eq!(
        matched(
            "#EXTINF:99,Real Band - Real Opening\n/storage/emulated/0/Music/Gone/Unique Name.mp3\n\
             #EXTINF:100,Not - In Library\n/storage/emulated/0/Music/Gone/Unique Name.mp3",
            &[other, only_copy],
        ),
        some(&[Some("tagged"), Some("name-only")])
    );
}

#[test]
fn a_file_name_found_only_in_another_folder_is_rejected_by_a_contradicting_duration() {
    let only_copy = song(
        "name-only",
        Some("Music/Somewhere"),
        "01 Intro.mp3",
        Some("Intro"),
        Some("Someone"),
        Some(100),
    );
    assert_eq!(
        matched(
            "#EXTINF:240,Someone Else - Something\n/storage/emulated/0/Music/Other Album/01 Intro.mp3\n\
             #EXTINF:101,Someone Else - Something\n/storage/emulated/0/Music/Other Album/01 Intro.mp3\n\
             /storage/emulated/0/Music/Other Album/01 Intro.mp3",
            &[only_copy],
        ),
        some(&[None, Some("name-only"), Some("name-only")])
    );
}

/// Another album's "Intro": 20 seconds, by an artist the rows below never name.
fn wrong_intro() -> TrackDescriptor {
    song(
        "wrong",
        Some("Music/WrongAlbum"),
        "Intro.mp3",
        Some("Intro"),
        Some("Another Artist"),
        Some(20),
    )
}

#[test]
fn a_contradicted_file_name_guess_is_not_taken_back_by_a_title_fallback() {
    assert_eq!(
        matched(
            "#EXTINF:200,Other Artist - Intro\nElsewhere/Intro.mp3",
            &[wrong_intro()]
        ),
        some(&[None])
    );
    assert_eq!(
        matched("#EXTINF:200,Intro\nElsewhere/Intro.mp3", &[wrong_intro()]),
        some(&[None])
    );
}

#[test]
fn a_bare_file_name_is_a_guess_that_a_contradicting_duration_rejects() {
    assert_eq!(
        matched(
            "#EXTINF:200,Intro\nIntro.mp3\n#EXTINF:21,Intro\nIntro.mp3",
            &[wrong_intro()]
        ),
        some(&[None, Some("wrong")])
    );
}

#[test]
fn a_row_without_extinf_contradicts_nothing() {
    assert_eq!(
        matched(
            "Elsewhere/Intro.mp3\nIntro.mp3\n#EXTINF:-1,Intro\nElsewhere/Intro.mp3",
            &[wrong_intro()]
        ),
        some(&[Some("wrong"); 3])
    );
}

#[test]
fn a_row_that_names_the_file_itself_is_not_overruled_by_its_label() {
    // Folder and file agree: any player plays that file; the EXTINF line is only its label.
    // (The phone's second row, a content:// URI, is a stream to the desktop.)
    assert_eq!(
        matched(
            "#EXTINF:200,Other Artist - Intro\n/storage/emulated/0/Music/WrongAlbum/Intro.mp3",
            &[wrong_intro()],
        ),
        some(&[Some("wrong")])
    );
}

#[test]
fn a_playlist_written_on_a_mac_finds_composed_names_folder_and_file() {
    let accented = song(
        "accented",
        Some("Music/Caf\u{e9}"),
        "R\u{ea}ve.mp3",
        Some("Track 1"),
        None,
        Some(200),
    );
    let plain = song(
        "plain",
        Some("Music/Cafe"),
        "R\u{ea}ve.mp3",
        Some("Track 1"),
        None,
        Some(200),
    );
    assert_eq!(
        matched(
            "/Users/me/Music/Cafe\u{301}/Re\u{302}ve.mp3\n/Users/me/Music/Cafe/Re\u{302}ve.mp3",
            &[plain, accented],
        ),
        some(&[Some("accented"), Some("plain")])
    );
}

#[test]
fn decomposed_library_names_match_a_composed_playlist() {
    let decomposed = song(
        "nfd",
        Some("Music/Bjo\u{308}rk"),
        "Jo\u{301}ga.flac",
        Some("Track 3"),
        None,
        Some(305),
    );
    let elsewhere = song(
        "other",
        Some("Music/Other"),
        "Jo\u{301}ga.flac",
        Some("Track 3"),
        None,
        Some(305),
    );
    assert_eq!(
        matched(
            "D:\\Music\\Bj\u{f6}rk\\J\u{f3}ga.flac\nfile:///sdcard/Music/Bj%C3%B6rk/J%C3%B3ga.flac",
            &[elsewhere, decomposed],
        ),
        some(&[Some("nfd"), Some("nfd")])
    );
}

#[test]
fn identical_tags_are_told_apart_by_the_file_name_even_from_another_folder() {
    let a = song(
        "a",
        Some("Music/A"),
        "live-a.mp3",
        Some("Live"),
        Some("Band"),
        Some(180),
    );
    let b = song(
        "b",
        Some("Music/B"),
        "live-b.mp3",
        Some("Live"),
        Some("Band"),
        Some(180),
    );
    assert_eq!(
        matched(
            "#EXTINF:180,Band - Live\n/old/phone/Moved/live-b.mp3",
            &[a, b]
        ),
        some(&[Some("b")])
    );
}

#[test]
fn case_is_ignored_and_exact_case_breaks_a_tie() {
    let upper = song(
        "upper",
        Some("Music/Rock"),
        "Song.mp3",
        Some("Song"),
        Some("A"),
        Some(100),
    );
    let lower = song(
        "lower",
        Some("Music/rock"),
        "Song.mp3",
        Some("Song"),
        Some("B"),
        Some(100),
    );
    // The third row matches neither folder's case, so it fits both equally well.
    assert_eq!(
        matched(
            "/sdcard/Music/Rock/Song.mp3\n/sdcard/Music/rock/Song.mp3\nE:\\MUSIC\\ROCK\\SONG.MP3",
            &[lower, upper],
        ),
        some(&[Some("upper"), Some("lower"), None])
    );
    assert_eq!(
        matched("/SDCARD/music/test tones/disc two/INTRO.FLAC", &library()),
        some(&[Some("4")])
    );
}

#[test]
fn the_librarys_absolute_paths_are_used_when_it_has_them() {
    let no_folder = tagged("abs", Some("Unrelated"), None, None);
    let paths = HashMap::from([(
        no_folder.id.clone(),
        "/storage/emulated/0/Music/Album/x.mp3".to_string(),
    )]);
    assert_eq!(
        matched_with("/sdcard/Music/Album/x.mp3", &[no_folder], &paths),
        some(&[Some("abs")])
    );
}

#[test]
fn tracks_without_a_file_name_keep_the_old_fallbacks() {
    let music_app = TrackDescriptor {
        folder_path: Some("Music".into()),
        ..tagged("ios", Some("Opening Tone"), None, None)
    };
    assert_eq!(
        matched("/x/y/Opening Tone.m4a", &[music_app]),
        some(&[Some("ios")])
    );
}

#[test]
fn a_stream_is_unsupported_and_never_guessed_from_its_last_segment() {
    // Deliberate difference: the phone still matches `https://…/Song.mp3` by its file name as a
    // last resort. The desktop plays files on this machine only and says so.
    let named = tagged("song", Some("Song"), Some("Band"), Some(200_000));
    let radio = tagged("radio", Some("Jazz FM"), None, None);
    assert_eq!(
        resolve_with(
            "#EXTINF:-1,Jazz FM\nhttp://example.com:8000/radio\nhttps://example.com/Music/Song.mp3\n\
             content://media/external/audio/media/1979",
            &[named, radio],
            &HashMap::new(),
            Linux,
            None,
        ),
        [
            Resolution::Unsupported { scheme: "http".into() },
            Resolution::Unsupported { scheme: "https".into() },
            Resolution::Unsupported { scheme: "content".into() },
        ]
    );
}

// --- The desktop's whole-path steps ---

fn found(id: &str, kind: MatchKind) -> Resolution {
    Resolution::Found {
        track: TrackId::from(id),
        kind,
    }
}

/// A desktop catalog track: an absolute folder and a file name, as lj-ui builds them.
fn desk(id: &str, folder: &str, file: &str, title: &str) -> TrackDescriptor {
    TrackDescriptor {
        title: Some(title.into()),
        duration_ms: Some(0),
        folder_path: Some(folder.into()),
        file_name: Some(file.into()),
        ..TrackDescriptor::new(id)
    }
}

#[test]
fn exact_and_normalised_paths_follow_each_systems_rules() {
    let mac = [
        desk("a", "/Users/me/Music/Caf\u{e9}", "Song.flac", "Song"),
        desk("b", "/Users/me/Music/Rock", "b.mp3", "B"),
    ];
    let rows = "/Users/me/Music/Caf\u{e9}/Song.flac\n/users/ME/music/Cafe\u{301}/song.FLAC\n\
                /Users/me/Music/Rock/b.mp3";
    assert_eq!(
        resolve_with(rows, &mac, &HashMap::new(), MacOs, None),
        [
            found("a", MatchKind::ExactPath),
            found("a", MatchKind::NormalizedPath),
            found("b", MatchKind::ExactPath),
        ]
    );
    // Linux compares bytes: the second row is another file, found again by its trailing names.
    assert_eq!(
        resolve_with(rows, &mac, &HashMap::new(), Linux, None)[1],
        found("a", MatchKind::FolderAndName)
    );
    // Windows ignores case but keeps the Unicode form; the trailing names forgive both.
    let windows = [desk("w", "C:\\Music\\Caf\u{e9}", "Song.flac", "Song")];
    assert_eq!(
        resolve_with(
            "C:\\Music\\Caf\u{e9}\\Song.flac\nc:/MUSIC/caf\u{e9}/song.flac\nC:/Music/Cafe\u{301}/Song.flac\n\
             file:///C:/Music/Caf%C3%A9/Song.flac\n\\Music\\Caf\u{e9}\\Song.flac",
            &windows,
            &HashMap::new(),
            Windows,
            Some("C:\\Playlists"),
        ),
        [
            found("w", MatchKind::ExactPath),
            found("w", MatchKind::NormalizedPath),
            found("w", MatchKind::FolderAndName),
            found("w", MatchKind::ExactPath),
            found("w", MatchKind::ExactPath),
        ]
    );
}

#[test]
fn relative_rows_resolve_against_the_playlist_folder_before_names_are_compared() {
    // Two albums hold "01.flac" in a "Disc 1" folder: only the playlist's folder tells them apart.
    let tracks = [
        desk("mine", "/Users/me/Music/Album/Disc 1", "01.flac", "One"),
        desk("theirs", "/Users/me/Other/Album/Disc 1", "01.flac", "One"),
    ];
    let rows = "../Album/Disc 1/01.flac\nDisc 1/01.flac";
    for platform in [Linux, MacOs] {
        assert_eq!(
            resolve_with(
                rows,
                &tracks,
                &HashMap::new(),
                platform,
                Some("/Users/me/Music/Lists")
            ),
            [
                found("mine", MatchKind::ExactPath),
                // `Lists/Disc 1/01.flac` is no file, and its names fit both albums alike.
                Resolution::NotFound(UnresolvedReason::Ambiguous),
            ]
        );
        // Without the folder the rows fit both equally well.
        assert_eq!(
            resolve_with(rows, &tracks, &HashMap::new(), platform, None),
            [
                Resolution::NotFound(UnresolvedReason::Ambiguous),
                Resolution::NotFound(UnresolvedReason::Ambiguous),
            ]
        );
    }
    let windows = [desk("w", "D:\\Music\\Album", "a.flac", "A")];
    assert_eq!(
        resolve_with(
            "..\\Music\\Album\\a.flac\n../music/album/A.FLAC",
            &windows,
            &HashMap::new(),
            Windows,
            Some("D:\\Lists"),
        ),
        [
            found("w", MatchKind::ExactPath),
            found("w", MatchKind::NormalizedPath)
        ]
    );
}

#[test]
fn network_shares_match_from_unc_paths_and_file_uris() {
    // A server name ignores case on every system (it is a host name).
    let tracks = [desk("n", "\\\\nas\\music\\Album", "a.flac", "A")];
    assert_eq!(
        resolve_with(
            "\\\\nas\\music\\Album\\a.flac\nfile://NAS/music/Album/a.flac\n//nas/music/Album/a.flac",
            &tracks,
            &HashMap::new(),
            Windows,
            None,
        ),
        [
            found("n", MatchKind::ExactPath),
            found("n", MatchKind::ExactPath),
            found("n", MatchKind::ExactPath),
        ]
    );
}

#[test]
fn a_plain_path_with_escapes_matches_its_decoded_file_exactly() {
    let tracks = [desk("t", "/Music/Test Tones", "a b.flac", "x")];
    assert_eq!(
        resolve_with(
            "/Music/Test%20Tones/a%20b.flac",
            &tracks,
            &HashMap::new(),
            Linux,
            None
        ),
        [found("t", MatchKind::ExactPath)]
    );
}

#[test]
fn unusable_rows_say_why() {
    let tracks = [desk("t", "/Music", "a.flac", "A")];
    let huge = "x".repeat(40_000);
    assert_eq!(
        resolve_with(
            &format!("a\u{0}b.flac\n{huge}\n/\n/Music/zzz.flac\n#EXTINF:-1,Nothing\n./."),
            &tracks,
            &HashMap::new(),
            Linux,
            None,
        ),
        [
            Resolution::NotFound(UnresolvedReason::ControlCharacters),
            Resolution::NotFound(UnresolvedReason::LineTooLong),
            Resolution::NotFound(UnresolvedReason::NotAFile),
            Resolution::NotFound(UnresolvedReason::NotInLibrary),
            Resolution::NotFound(UnresolvedReason::NotAFile),
        ]
    );
}

#[test]
fn a_track_path_comes_from_its_folder_and_file_name() {
    assert_eq!(
        track_file_path(&desk("x", "/Music", "a.flac", "A")).as_deref(),
        Some("/Music/a.flac")
    );
    assert_eq!(
        track_file_path(&desk("x", "C:\\Music", "a.flac", "A")).as_deref(),
        Some("C:\\Music\\a.flac")
    );
    assert_eq!(
        track_file_path(&desk("x", "C:\\", "a.flac", "A")).as_deref(),
        Some("C:\\a.flac")
    );
    assert_eq!(track_file_path(&TrackDescriptor::new("x")), None);
    assert_eq!(MatchKind::ALL.len(), 7);
    assert_eq!(MatchKind::Tags.confidence(), Confidence::Strong);
    assert_eq!(MatchKind::FileName.confidence(), Confidence::Guess);
    assert_eq!(MatchKind::NormalizedPath.confidence(), Confidence::Certain);
}
