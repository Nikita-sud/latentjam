// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/src/commonTest/.../app/ReleasePartsTest.kt. Files the sound cannot tell
// apart: every track here has one sound and one length.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use lj_backup::dismissals::Exclusions;
use lj_tags::TrackRecordingIds;

use super::*;
use crate::scan::{find_audio_duplicates, Gatherers, Scan};

/// A file at `path`, titled and numbered as given.
fn track(path: &str, title: &str, album: &str, number: i32, disc: i32) -> TrackDescriptor {
    let known = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    let folder = kt::substring_before_last(path, '/', "");
    TrackDescriptor {
        title: known(title),
        artist: Some("Reader".into()),
        album: known(album),
        track_number: (number > 0).then_some(number),
        disc_number: (disc > 0).then_some(disc),
        duration_ms: Some(300_000),
        folder_path: known(folder),
        file_name: Some(kt::substring_after_last(path, '/').to_owned()),
        ..TrackDescriptor::new(path)
    }
}

fn part(path: &str, title: &str, album: &str, number: i32) -> TrackDescriptor {
    track(path, title, album, number, 0)
}

fn untagged(path: &str) -> TrackDescriptor {
    track(path, "", "", 0, 0)
}

fn shared(tracks: Vec<TrackDescriptor>) -> Vec<Track> {
    tracks.into_iter().map(Arc::new).collect()
}

fn durations(tracks: &[Track]) -> HashMap<String, i64> {
    (tracks.iter())
        .map(|t| (t.id.0.clone(), t.duration_ms.unwrap()))
        .collect()
}

fn groups(tracks: Vec<TrackDescriptor>) -> Vec<Vec<String>> {
    let tracks = shared(tracks);
    let vectors: HashMap<String, Vec<f32>> = (tracks.iter())
        .map(|t| (t.id.0.clone(), vec![1.0, 0.0]))
        .collect();
    let mut groups = Scan::new(&vectors)
        .durations(&durations(&tracks))
        .parts(&ReleaseParts::new(&tracks))
        .groups()
        .unwrap();
    for group in &mut groups {
        group.sort();
    }
    groups.sort();
    groups
}

#[track_caller]
fn apart(tracks: Vec<TrackDescriptor>) {
    assert_eq!(groups(tracks), Vec::<Vec<String>>::new());
}

#[track_caller]
fn copies(tracks: Vec<TrackDescriptor>) {
    let mut all: Vec<String> = tracks.iter().map(|t| t.id.0.clone()).collect();
    all.sort();
    assert_eq!(groups(tracks), [all]);
}

#[track_caller]
fn files_apart(paths: &[&str]) {
    apart(paths.iter().map(|p| untagged(p)).collect());
}

#[track_caller]
fn files_copies(paths: &[&str]) {
    copies(paths.iter().map(|p| untagged(p)).collect());
}

#[test]
fn parts_of_one_book_are_no_copies_of_each_other() {
    apart(vec![
        part("Book/a.mp3", "The Boy", "Book", 1),
        part("Book/b.mp3", "The Sea", "Book", 2),
        part("Book/c.mp3", "The Storm", "Book", 3),
    ]);
    // Every part titled as the book, in one folder or in a folder per disc.
    apart(vec![
        part("Book/a.mp3", "Book", "Book", 1),
        part("Book/b.mp3", "Book", "Book", 2),
    ]);
    apart(vec![
        track("Book/CD1/a.mp3", "Book", "Book", 1, 1),
        track("Book/CD2/a.mp3", "Book", "Book", 1, 2),
    ]);
    apart(vec![
        part("Book/CD1/a.mp3", "Book", "Book", 1),
        part("Book/CD2/b.mp3", "Book", "Book", 2),
    ]);
}

#[test]
fn files_of_one_place_are_copies() {
    copies(vec![
        part("Book/a.mp3", "The Boy", "Book", 1),
        part("Book/b.mp3", "The Boy", "Book", 1),
    ]);
    // A disc one of them does not name tells nothing.
    copies(vec![
        part("Book/a.mp3", "The Boy", "Book", 1),
        track("Book/b.mp3", "The Boy", "Book", 1, 2),
    ]);
}

#[test]
fn one_song_on_two_albums_or_editions_is_still_found() {
    copies(vec![
        part("Album/a.mp3", "Song", "Album", 4),
        part("Hits/b.mp3", "Song", "Hits", 9),
    ]);
    copies(vec![
        part("Loose/01 Song.mp3", "Song", "Album", 0),
        part("Loose/02 Song.mp3", "Song", "Hits", 0),
    ]);
    // The whole original edition, and one song of the longer one, where it has another number.
    copies(vec![
        part("Music/Album/a.mp3", "Song", "Album", 4),
        part("Download/b.mp3", "Song", "Album", 6),
    ]);
    copies(vec![
        part("Music/Album/a.mp3", "Song", "Album", 4),
        part("Download/b.mp3", "Song (Remastered)", "Album", 6),
    ]);
}

#[test]
fn a_book_kept_in_two_formats_pairs_each_part_with_itself() {
    // In the order of the ids part 2 of one format comes right after part 1 of the other.
    let found = groups(vec![
        part("A/FLAC/1.flac", "Part 1", "Book", 1),
        part("A/MP3/2.mp3", "Part 2", "Book", 2),
        part("B/FLAC/2.flac", "Part 2", "Book", 2),
        part("B/MP3/1.mp3", "Part 1", "Book", 1),
    ]);
    assert_eq!(
        found,
        [
            ["A/FLAC/1.flac", "B/MP3/1.mp3"],
            ["A/MP3/2.mp3", "B/FLAC/2.flac"]
        ]
    );
    apart(vec![
        part("FLAC/a.flac", "The Boy", "Book", 1),
        part("MP3/b.mp3", "The Sea", "Book", 2),
    ]);
}

#[test]
fn parts_of_two_volumes_of_one_series_are_no_copies_of_each_other() {
    for (a, b) in [
        (("Chapter 3", 3), ("Chapter 3", 3)),
        (("Chapter 3", 3), ("Chapter 9", 9)),
        (("The Boy", 3), ("The Sea", 3)),
    ] {
        apart(vec![
            part("B1/a.mp3", a.0, "Book 1", a.1),
            part("B2/b.mp3", b.0, "Book 2", b.1),
        ]);
    }
    // Numbered from an introduction on, so that no title has the number of its track.
    apart(vec![
        part("B1/2.mp3", "Chapter 1", "Book (1)", 2),
        part("B1/3.mp3", "Chapter 2", "Book (1)", 3),
        part("B2/2.mp3", "Chapter 1", "Book (2)", 2),
        part("B2/3.mp3", "Chapter 2", "Book (2)", 3),
    ]);
    // Every part titled as the series, and volumes of one file each.
    apart(vec![
        part("B1/1.mp3", "Book", "Book 1", 1),
        part("B1/2.mp3", "Book", "Book 1", 2),
        part("B2/1.mp3", "Book", "Book 2", 1),
        part("B2/2.mp3", "Book", "Book 2", 2),
    ]);
    apart(vec![
        part("Books/a.mp3", "Book", "Book 001", 0),
        part("Books/b.mp3", "Book", "Book 002", 0),
    ]);
    apart(vec![
        part("Books/a.mp3", "Book 001", "Book 001", 0),
        part("Books/b.mp3", "Book 002", "Book 002", 0),
    ]);
}

#[test]
fn volumes_numbered_by_words_or_roman_numerals_are_volumes_too() {
    for (one, other) in [("Book One", "Book Two"), ("Book IV", "Book IX")] {
        apart(vec![
            part("B1/3.mp3", "Chapter 3", one, 3),
            part("B2/3.mp3", "Chapter 3", other, 3),
        ]);
    }
    copies(vec![
        part("H1/3.mp3", "Song", "Hits I", 3),
        part("H2/9.mp3", "Song", "Hits II", 9),
    ]);
}

#[test]
fn one_song_on_two_numbered_compilations_is_still_found() {
    for (one, other, number) in [
        ("Song", "Song", 9),
        ("Song", "Song (Remastered)", 3),
        ("Song 2", "Song 2", 9),
    ] {
        copies(vec![
            part("N1/3.mp3", one, "Now 45", 3),
            part("N2/x.mp3", other, "Now 46", number),
        ]);
    }
    // The title song of an album whose anniversary editions are numbered.
    let opener = |path: &str, album: &str, length: i64| TrackDescriptor {
        duration_ms: Some(length),
        ..part(path, "Opener", album, 1)
    };
    let found = groups(vec![
        part("T1/4.mp3", "Thriller", "Thriller 25", 4),
        opener("T1/1.mp3", "Thriller 25", 100_000),
        part("T2/4.mp3", "Thriller", "Thriller 40", 4),
        opener("T2/1.mp3", "Thriller 40", 200_000),
    ]);
    assert_eq!(found, [["T1/4.mp3", "T2/4.mp3"]]);
}

#[test]
fn untagged_parts_are_told_by_the_number_in_their_names() {
    files_apart(&[
        "Book/Part 001.mp3",
        "Book/Part 002.mp3",
        "Book/Part 010.mp3",
    ]);
    files_apart(&["Book/01.mp3", "Book/02.mp3"]);
    files_apart(&["Book/(1).mp3", "Book/(2).mp3"]);
    files_apart(&["Book/CD1 - 02.mp3", "Book/CD2 - 01.mp3"]);
    files_apart(&["Book/Part 001 (1).mp3", "Book/Part 002.mp3"]);
    // Names alone say nothing of files that lie apart.
    files_copies(&["One/01.mp3", "Two/02.mp3"]);
}

#[test]
fn a_mark_of_a_copy_is_no_part_number() {
    files_copies(&["M/song.mp3", "M/song (1).mp3", "M/song (2).mp3"]);
    files_copies(&["M/song (1).mp3", "M/song (2).mp3"]);
    files_copies(&["M/song.mp3", "M/song copy.mp3", "M/song copy 2.mp3"]);
    files_copies(&["M/Song - Copy.mp3", "M/Song - Copy (2).mp3"]);
    files_copies(&["M/song.mp3", "M/song 2.mp3", "M/song 3.mp3"]);
    files_copies(&["M/Part 1.mp3", "M/Part 01.flac"]);
}

#[test]
fn three_or_more_counted_files_without_an_original_are_parts() {
    // What Windows makes of several files renamed at once.
    let book: Vec<String> = (1..=30).map(|i| format!("Book/Book ({i}).mp3")).collect();
    let book: Vec<&str> = book.iter().map(String::as_str).collect();
    files_apart(&book);
    // The first parts are not in the library.
    files_apart(&book[6..9]);
    files_apart(&["B/Книга (1).mp3", "B/Книга (2).mp3", "B/Книга (3).mp3"]);
    files_apart(&["B/Book 1 (1).mp3", "B/Book 1 (2).mp3", "B/Book 1 (3).mp3"]);
    files_apart(&["B/Book (127).mp3", "B/Book (128).mp3", "B/Book (160).mp3"]);
    // Parts of a tagged book that has no track numbers.
    apart(
        (book.iter())
            .map(|path| part(path, "Book", "Book", 0))
            .collect(),
    );
    // Another name in the folder is no original of theirs, and its files do not count as theirs.
    let other = |path: &str| TrackDescriptor {
        duration_ms: Some(100_000),
        ..untagged(path)
    };
    apart(vec![
        untagged("B/Book (1).mp3"),
        untagged("B/Book (2).mp3"),
        untagged("B/Book (3).mp3"),
        other("B/Intro.mp3"),
    ]);
    copies(vec![untagged("B/song (1).mp3"), untagged("B/song (2).mp3")]);
    let found = groups(vec![
        untagged("B/song (1).mp3"),
        untagged("B/song (2).mp3"),
        other("B/tune (3).mp3"),
    ]);
    assert_eq!(found, [["B/song (1).mp3", "B/song (2).mp3"]]);
}

#[test]
fn a_count_with_a_leading_zero_is_a_part_number() {
    files_apart(&["B/Book (01).mp3", "B/Book (02).mp3"]);
    files_apart(&["B/Book (09).mp3", "B/Book (10).mp3"]);
    files_copies(&["B/Book (01).mp3", "B/Book (1).flac"]);
}

#[test]
fn a_copy_of_a_counted_part_is_found_beside_the_other_parts() {
    for copy in [
        "B/Book (2) (1).mp3",
        "B/Book (2) - Copy.mp3",
        "B/Book (2) copy 3.mp3",
        "B/Book (2).flac",
    ] {
        let mut pair = vec!["B/Book (2).mp3".to_owned(), copy.to_owned()];
        pair.sort();
        let found = groups(vec![
            untagged("B/Book (1).mp3"),
            untagged("B/Book (2).mp3"),
            untagged(copy),
            untagged("B/Book (3).mp3"),
        ]);
        assert_eq!(found, [pair]);
    }
}

#[test]
fn counted_copies_stay_copies() {
    files_copies(&[
        "M/song.flac",
        "M/song (1).mp3",
        "M/song (2).mp3",
        "M/song (3).mp3",
    ]);
    files_copies(&[
        "M/Song - Copy (2).mp3",
        "M/Song - Copy (3).mp3",
        "M/Song - Copy (4).mp3",
    ]);
    files_copies(&[
        "M/song copy 2.mp3",
        "M/song copy 3.mp3",
        "M/song copy 4.mp3",
    ]);
    // The first copy of a Windows in German has no number.
    files_copies(&[
        "M/Song - Kopie.mp3",
        "M/Song - Kopie (2).mp3",
        "M/Song - Kopie (3).mp3",
        "M/Song - Kopie (4).mp3",
    ]);
    files_copies(&["M/Song (128).mp3", "M/Song (192).mp3", "M/Song (320).mp3"]);
    files_copies(&[
        "M/Rec (20240101).mp3",
        "M/Rec (20240102).mp3",
        "M/Rec (20240103).mp3",
    ]);
    // Names alone say nothing of files that lie apart.
    files_copies(&["A/song (1).mp3", "B/song (2).mp3", "C/song (3).mp3"]);
}

#[test]
fn dates_ids_bitrates_and_message_counts_are_no_part_numbers() {
    files_copies(&["M/AUD-20240101-WA0001.mp3", "M/AUD-20240305-WA0007.mp3"]);
    files_copies(&["M/AUD-20240101-WA0001.mp3", "M/AUD-20240101-WA0007.mp3"]);
    files_copies(&["M/song 128kbps.mp3", "M/song 320 kbps.mp3"]);
    files_copies(&["M/Artist - Song 128.mp3", "M/Artist - Song 320.mp3"]);
    files_copies(&["M/Song_128.mp3", "M/Song_320.mp3"]);
    files_copies(&["M/Song [128].mp3", "M/Song [320].mp3"]);
}

#[test]
fn a_part_whose_number_is_also_a_bitrate_stays_a_part() {
    // Another part of the book beside them says what the numbers count.
    files_apart(&[
        "Book/Part 127.mp3",
        "Book/Part 128.mp3",
        "Book/Part 160.mp3",
    ]);
    files_apart(&["Book/CD1 128.mp3", "Book/CD2 160.mp3"]);
}

/// What the whole finder finds among `tracks`, all of one sound but those in "Songs".
fn found(
    tracks: &[Track],
    ids: impl Fn(&str) -> Option<TrackRecordingIds> + Send + Sync + 'static,
    sound: impl Fn(&str) -> Option<i64> + Send + Sync + 'static,
) -> Vec<Vec<String>> {
    let row = |id: &str| match id.starts_with("Songs/") {
        true => vec![0.0, 1.0],
        false => vec![1.0, 0.0],
    };
    let vectors = (tracks.iter())
        .map(|t| (t.id.0.clone(), row(&t.id.0)))
        .collect();
    find_audio_duplicates(
        &vectors,
        &durations(tracks),
        &Exclusions::default(),
        &ReleaseParts::new(tracks),
        &Gatherers::new(Arc::new(ids), Arc::new(sound)),
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .unwrap()
}

#[test]
fn an_equal_recording_id_outweighs_the_places() {
    let tracks = shared(vec![
        part("Album/a.mp3", "Song", "Album", 1),
        part("Album/b.mp3", "Reprise", "Album", 9),
    ]);
    let recording = |id: &str| TrackRecordingIds {
        recording: Some(id.to_owned()),
        ..TrackRecordingIds::default()
    };
    let no_decode = |_: &str| -> Option<i64> { panic!("no decode can join two parts") };
    let one = found(&tracks, move |_| Some(recording("one")), no_decode);
    assert_eq!(one, [["Album/a.mp3", "Album/b.mp3"]]);
    let own = found(&tracks, move |id| Some(recording(id)), no_decode);
    assert!(own.is_empty());
    assert!(found(&tracks, |_| None, no_decode).is_empty());
}

#[test]
fn a_long_book_leaves_room_for_other_undecided_pairs() {
    // 100 parts are 4,950 pairs, more than a scan keeps. The padded copy comes after them all.
    let mut tracks: Vec<TrackDescriptor> = (1..=100)
        .map(|i| part(&format!("Book/{i}.mp3"), &format!("Part {i}"), "Book", i))
        .collect();
    tracks.push(part("Songs/a.mp3", "Song", "Album", 1));
    tracks.push(TrackDescriptor {
        duration_ms: Some(304_000),
        ..part("Songs/b.mp3", "Song", "Hits", 1)
    });
    let found = found(&shared(tracks), |_| None, |_| Some(299_000));
    assert_eq!(found, [["Songs/a.mp3", "Songs/b.mp3"]]);
}

/// Folders as Windows writes them are told apart like any other: two copies far from each other
/// are no parts of one release, two disc folders side by side are.
#[test]
fn windows_folders_are_read_as_folders() {
    let windows = |folder: &str, disc: i32, number: i32| TrackDescriptor {
        folder_path: Some(folder.to_owned()),
        ..track(&format!("{disc}/song.mp3"), "Song", "Hits", number, disc)
    };
    let apart = |a: TrackDescriptor, b: TrackDescriptor| {
        let tracks = shared(vec![a, b]);
        ReleaseParts::new(&tracks).are_different(&tracks[0].id.0, &tracks[1].id.0)
    };
    let (new, old) = (r"D:\Music\Hits", r"D:\Old\Rips\Hits");
    for slashes in [false, true] {
        let written = |f: &str| {
            if slashes {
                f.replace('\\', "/")
            } else {
                f.to_owned()
            }
        };
        assert!(!apart(
            windows(&written(new), 1, 5),
            windows(&written(old), 2, 3)
        ));
        let (one, two) = (r"D:\Music\Hits\CD1", r"D:\Music\Hits\CD2");
        assert!(apart(
            windows(&written(one), 1, 5),
            windows(&written(two), 2, 3)
        ));
    }
}
