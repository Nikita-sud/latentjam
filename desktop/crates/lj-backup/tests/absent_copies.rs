// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Restores onto a device that lacks a file the backup names while it holds another copy of the
//! song: what belongs to the song goes to the copy that is left, what was said of the absent file
//! alone (hidden, kept out of SMART) does not.

mod common;

use std::collections::BTreeSet;
use std::fs;

use common::*;
use lj_backup::merges::{self, DUPLICATE_MERGES_FILE};
use lj_backup::{codec, RestoreMode};
use lj_library::TrackDescriptor;

const MODES: [RestoreMode; 2] = [RestoreMode::Merge, RestoreMode::Replace];

fn kept() -> TrackDescriptor {
    track("kept", "Song", "Band", "Album", 200_000)
}

fn copy() -> TrackDescriptor {
    track("copy", "Song", "Band", "Album", 200_900)
}

fn other() -> TrackDescriptor {
    track("other", "Else", "Band", "Album", 100_000)
}

/// `track` as another device names it.
fn under(id: &str, track: TrackDescriptor) -> TrackDescriptor {
    TrackDescriptor {
        id: track_id(id),
        ..track
    }
}

fn set(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

fn excluded(device: &Device) -> BTreeSet<String> {
    let state = device.exclusions().load().unwrap();
    state
        .track_ids
        .iter()
        .map(|id| id.as_str().to_owned())
        .collect()
}

fn exclude(device: &Device, id: &str) {
    device.exclusions().exclude_track(&hid(id)).unwrap();
}

/// What the duplicate finder leaves of `copy` merged into `kept`: hidden, and remembered.
fn merge_copies(device: &Device) {
    device.hide("copy");
    remember_merge(device);
}

fn remember_merge(device: &Device) {
    let merged = [("copy".to_string(), "kept".to_string())];
    fs::write(
        device.path().join(DUPLICATE_MERGES_FILE),
        merges::remember(None, &merged),
    )
    .unwrap();
}

#[test]
fn a_restore_does_not_hide_the_kept_copy_in_place_of_a_hidden_one_that_is_gone() {
    let mut source = device(vec![kept(), copy(), other()]);
    source.set_hearts(&["kept"]);
    merge_copies(&source);
    source.hide("other");
    let backup = source.export();
    for mode in MODES {
        // The same device after the copy's file was deleted, and another that got the kept file.
        for id in ["kept", "901"] {
            let mut here = device(vec![under(id, kept()), other()]);
            here.import(&backup, mode);
            assert_eq!(set(&["other"]), here.hidden_ids(), "{mode:?} {id}");
            assert_eq!(vec![id], here.hearts(), "{mode:?} {id}");
        }
        // Both files there, under other ids: the hidden one is hidden, and only it.
        let mut both = device(vec![under("901", kept()), under("902", copy()), other()]);
        both.import(&backup, mode);
        assert_eq!(set(&["902", "other"]), both.hidden_ids(), "{mode:?}");
    }
}

#[test]
fn a_merged_pair_nothing_else_names_is_not_hidden_by_a_restore_either() {
    let mut source = device(vec![kept(), copy(), other()]);
    source.set_hearts(&["other"]);
    merge_copies(&source);
    let backup = source.export();
    // A backup from before the kept track was described beside its hidden copy.
    let mut older = codec::decode(&backup).unwrap();
    older.tracks.retain(|t| &*t.original_id != "kept");
    for mode in MODES {
        let mut another = device(vec![under("901", kept()), other()]);
        another.import(&backup, mode);
        assert_eq!(set(&[]), another.hidden_ids(), "{mode:?}");

        let mut same = device(vec![kept(), other()]);
        remember_merge(&same);
        same.restore(&older, mode, Default::default()).unwrap();
        assert_eq!(set(&[]), same.hidden_ids(), "{mode:?}");
    }
}

#[test]
fn a_restore_does_not_exclude_the_kept_copy_in_place_of_an_excluded_one_that_is_gone() {
    let mut source = device(vec![kept(), copy(), other()]);
    source.set_hearts(&["kept"]);
    exclude(&source, "copy");
    exclude(&source, "other");
    let backup = source.export();
    for mode in MODES {
        let mut here = device(vec![kept(), other()]);
        here.import(&backup, mode);
        assert_eq!(set(&["other"]), excluded(&here), "{mode:?}");
        // Both files there, under other ids: the excluded one stays excluded.
        let mut both = device(vec![under("901", kept()), under("902", copy()), other()]);
        both.import(&backup, mode);
        assert_eq!(set(&["902", "other"]), excluded(&both), "{mode:?}");
    }
}

#[test]
fn a_kept_copy_that_is_itself_out_of_smart_stays_out_beside_its_hidden_one() {
    let mut source = device(vec![kept(), copy(), other()]);
    merge_copies(&source);
    exclude(&source, "kept");
    let backup = source.export();
    for mode in MODES {
        let mut here = device(vec![under("901", kept()), other()]);
        here.import(&backup, mode);
        assert_eq!(set(&["901"]), excluded(&here), "{mode:?}");
        assert_eq!(set(&[]), here.hidden_ids(), "{mode:?}");
    }
}

#[test]
fn a_song_of_which_one_copy_is_left_stands_in_a_restored_playlist_once() {
    let mut before = device(vec![copy(), kept(), other()]);
    before.replace_playlists(&[
        playlist(
            "both",
            "both",
            &["copy", "other", "kept"],
            &["kept", "copy", "other"],
        ),
        // The listener's own repeats stay, whichever copy stands first.
        playlist(
            "twice",
            "twice",
            &["copy", "kept", "other", "kept"],
            &["copy", "kept", "other", "kept"],
        ),
        playlist(
            "again",
            "again",
            &["copy", "other", "copy"],
            &["copy", "other", "copy"],
        ),
    ]);
    let backup = before.export();
    let rows = |device: &Device, id: &str| {
        let all = device.all_playlists();
        let p = all.iter().find(|p| p.id == id).unwrap();
        (p.track_ids.clone(), p.added_track_ids.clone())
    };
    for mode in MODES {
        let mut here = device(vec![kept(), other()]);
        // What a merge that deleted the copy left of the first playlist.
        here.replace_playlists(&[playlist(
            "both",
            "both",
            &["kept", "other"],
            &["kept", "other"],
        )]);
        for _ in 0..2 {
            here.import(&backup, mode);
        }
        let once = ids(&["kept", "other"]);
        assert_eq!((once.clone(), once), rows(&here, "both"), "{mode:?}");
        let twice = ids(&["kept", "other", "kept"]);
        assert_eq!(twice, rows(&here, "twice").0, "{mode:?}");
        assert_eq!(twice, rows(&here, "again").0, "{mode:?}");
        // Both files there: every row is its own.
        let mut both = device(vec![copy(), kept(), other()]);
        both.import(&backup, mode);
        assert_eq!(
            ids(&["copy", "kept", "other", "kept"]),
            rows(&both, "twice").0,
            "{mode:?}"
        );
    }
}

/// A song whose file names no album: a phone gives it its folder's name, the desktop none.
fn untagged(id: &str, folder: Option<&str>, artist: Option<&str>, ms: i64) -> TrackDescriptor {
    TrackDescriptor {
        artist: artist.map(str::to_owned),
        album: folder.map(str::to_owned),
        ..track(id, "Song", "", "", ms)
    }
}

/// Restores the heart of `saved`, a phone's track, onto a device that holds `tracks`: where it
/// landed, and how many references found nothing.
fn heart_of(saved: TrackDescriptor, tracks: Vec<TrackDescriptor>) -> (Vec<String>, usize) {
    let mut snapshot = empty_snapshot();
    snapshot.tracks = vec![reference(&saved)];
    snapshot.favorite_track_reference_ids = vec![saved.id.0.as_str().into()];
    let mut here = device(tracks);
    let report = here
        .restore(&snapshot, RestoreMode::Merge, Default::default())
        .unwrap();
    (here.hearts(), report.unresolved_track_references)
}

#[test]
fn a_song_without_an_album_is_found_though_the_phone_named_its_folder_for_one() {
    let found = (ids(&["9"]), 0);
    let artist = Some("Artist");
    let saved = untagged("1", Some("Download"), artist, 200_000);
    let same = untagged("9", None, artist, 200_000);
    assert_eq!(found, heart_of(saved.clone(), vec![same]));
    // Timed a little differently by another decoder.
    let near = untagged("9", None, artist, 200_030);
    assert_eq!(found, heart_of(saved, vec![near]));
    // No artist either.
    let nameless = untagged("1", Some("Download"), None, 200_000);
    let here = untagged("9", None, None, 200_000);
    assert_eq!(found, heart_of(nameless, vec![here]));
}

#[test]
fn an_album_is_passed_over_only_where_one_track_without_one_fits() {
    let miss = (Vec::<String>::new(), 1);
    let artist = Some("Artist");
    let saved = untagged("1", Some("Download"), artist, 200_000);
    // A real album here is another recording, or nothing tells that it is not.
    let real = track("9", "Song", "Artist", "Second Album", 200_000);
    assert_eq!(miss, heart_of(saved.clone(), vec![real.clone()]));
    let bare = untagged("8", None, artist, 200_000);
    assert_eq!(miss, heart_of(saved.clone(), vec![bare.clone(), real]));
    let twin = untagged("9", None, artist, 200_000);
    assert_eq!(miss, heart_of(saved.clone(), vec![bare, twin]));
    // Another artist, or one side without.
    let stranger = untagged("9", None, Some("Else"), 200_000);
    assert_eq!(miss, heart_of(saved.clone(), vec![stranger]));
    let nameless = untagged("1", Some("Download"), None, 200_000);
    let here = untagged("9", None, artist, 200_000);
    assert_eq!(miss, heart_of(nameless.clone(), vec![here.clone()]));
    // A title alone says little: there the length must be the very same.
    let near = untagged("9", None, None, 200_030);
    assert_eq!(miss, heart_of(nameless, vec![near]));
    // No length to go by.
    let endless = TrackDescriptor {
        duration_ms: None,
        ..saved
    };
    assert_eq!(miss, heart_of(endless, vec![here]));
}

#[test]
fn a_song_found_without_its_album_is_not_also_another_song_of_that_name() {
    let mut source = device(vec![
        track("1", "Song", "Artist", "Studio", 200_000),
        track("2", "Song", "Artist", "Live", 201_000),
    ]);
    source.record(event("1", 100));
    source.record(event("2", 200));
    let backup = source.export();
    let artist = Some("Artist");
    // The file is as long as the first: the second was another one.
    let mut exact = device(vec![untagged("9", None, artist, 200_000)]);
    let report = exact.import(&backup, RestoreMode::Merge);
    assert_eq!(1, report.unresolved_track_references);
    assert_eq!(vec![event("9", 100)], exact.events());
    // As long as neither: it may be either.
    let mut between = device(vec![untagged("9", None, artist, 200_500)]);
    let report = between.import(&backup, RestoreMode::Merge);
    assert_eq!(2, report.unresolved_track_references);
    assert!(between.events().is_empty());
}

#[test]
fn a_song_named_by_its_file_is_found_in_either_spelling_of_its_letters() {
    // A Mac's or an iPhone's file system gives a name back with its marks apart, and an untagged
    // song is titled by its file.
    for (apart, composed) in [
        (
            "\u{41C}\u{43E}\u{438}\u{306} \u{440}\u{430}\u{438}\u{306}",
            "\u{41C}\u{43E}\u{439} \u{440}\u{430}\u{439}",
        ),
        ("Cafe\u{301}", "Caf\u{e9}"),
        (
            "\u{30AB}\u{3099}\u{30E9}\u{30B9}",
            "\u{30AC}\u{30E9}\u{30B9}",
        ),
        ("\u{1100}\u{1161}\u{1102}\u{1161}", "\u{AC00}\u{B098}"),
    ] {
        let here = TrackDescriptor {
            duration_ms: Some(200_000),
            ..titled("1", apart)
        };
        let android = TrackDescriptor {
            title: Some(composed.to_owned()),
            ..untagged("9", Some("Download"), None, 200_000)
        };
        let to_android = heart_of(here.clone(), vec![android.clone()]);
        assert_eq!((ids(&["9"]), 0), to_android, "{composed}");
        assert_eq!(
            (ids(&["1"]), 0),
            heart_of(android, vec![here]),
            "{composed}"
        );
    }
}

#[test]
fn two_songs_one_in_each_spelling_are_two_copies_of_one_name() {
    let saved = track("1", "Caf\u{e9}", "Artist", "Album", 200_000);
    let composed = track("8", "Caf\u{e9}", "Artist", "Album", 200_000);
    let apart = track("9", "Cafe\u{301}", "Artist", "Album", 200_000);
    assert_eq!(
        (Vec::<String>::new(), 1),
        heart_of(saved.clone(), vec![composed.clone(), apart.clone()])
    );
    // The copy of exactly the saved length is the one, as for two copies spelled alike.
    let near = TrackDescriptor {
        duration_ms: Some(200_400),
        ..composed
    };
    assert_eq!((ids(&["9"]), 0), heart_of(saved, vec![near, apart]));
}

#[test]
fn a_replace_with_the_drive_unplugged_keeps_the_marks_of_a_copy_on_it() {
    let mut source = device(vec![kept(), copy(), other()]);
    source.set_hearts(&["other"]);
    merge_copies(&source);
    exclude(&source, "copy");
    let backup = source.export();
    for unplugged in [true, false] {
        let mut here = device(vec![kept(), other()]);
        if !unplugged {
            here.library.missing.insert(track_id("copy"));
        }
        here.hide("copy");
        exclude(&here, "copy");
        here.import(&backup, RestoreMode::Replace);
        let expected = set(if unplugged { &["copy"] } else { &[] });
        assert_eq!(expected, here.hidden_ids(), "unplugged: {unplugged}");
        assert_eq!(expected, excluded(&here), "unplugged: {unplugged}");
    }
}
