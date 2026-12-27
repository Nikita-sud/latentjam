// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Backups of the size a long-used device makes, and the bytes the phone writes
//! (`LocalBackupScaleTest`).

mod common;
// The workspace's own SHA-256, for the phone's digest of its file.
#[allow(dead_code)]
#[path = "../../lj-smart/src/golden/sha256.rs"]
mod sha256;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, Read};

use common::*;
use lj_backup::codec::{self, BackupListen, BackupPlaylist, Snapshot, TrackReference};
use lj_backup::{engine, export_to_path, read_backup, BackupError};
use lj_history::files::names;
use lj_history::{ListenOrigin, ListenStart, PickSurface};

const FOLDER: &str = "Музыка/Artist name/Album/";

/// An id as an iPhone gives an imported file: its path in the app's folder.
fn id(index: usize) -> String {
    format!("{FOLDER}{index:06} Song title.m4a")
}

/// The phone test's snapshot, field by field.
fn snapshot(tracks: usize, listens: usize, rows: usize) -> Snapshot {
    let mut s = empty_snapshot();
    s.created_at_ms = 1_001;
    s.tracks = (0..tracks)
        .map(|i| TrackReference {
            original_id: id(i).into(),
            title: Some(format!("Song\t{i}").into()),
            artist: (i % 7 != 0).then(|| format!("Группа {}", i % 50).into()),
            album: Some(format!("Album\n{}", i % 90).into()),
            duration_ms: Some(i as i64 * 1_000),
        })
        .collect();
    if rows > 0 {
        let ids: Vec<String> = (0..rows).map(|i| id(i % tracks)).collect();
        let mut playlist = BackupPlaylist::new("list-0", "Mix 🎵", 5, ids);
        playlist.added_track_reference_ids.reverse();
        s.playlists = vec![playlist];
    }
    s.listening_history = (0..listens)
        .map(|i| BackupListen {
            track_reference_id: id(i % tracks).into(),
            started_at_ms: 1_700_000_000_000 + i as i64 * 200_000,
            played_ms: 180_000,
            track_duration_ms: (i % 5 != 0).then_some(200_000),
            completed: i % 3 == 0,
            skipped: i % 11 == 0,
            shuffle_mode: Some("SMART".into()),
            listened_ms: Some(170_000),
            origin: (i % 13 != 0).then(|| ListenOrigin {
                start: Some(ListenStart::ALL[i % ListenStart::ALL.len()]),
                smart_plan_position: Some(i as i32 % 40 + 1),
                parent_id: Some(format!("playlist:{}", i % 20).into()),
                pick_surface: Some(PickSurface::ALL[i % PickSurface::ALL.len()]),
                personal_changed: Some(i % 2 == 0),
            }),
        })
        .collect();
    s.recent_searches = vec!["Виктор Цой".into()];
    s.hidden_track_reference_ids.insert(id(1));
    s.smart_excluded_track_reference_ids.insert(id(2));
    s.smart_excluded_artists.insert("Various Artists".into());
    s.favorite_track_reference_ids = vec![id(2).into(), id(1).into()];
    s.duplicate_verdicts = vec![vec![id(1).into(), id(2).into()]];
    s
}

#[test]
fn the_bytes_of_a_backup_are_the_phones() {
    let text = codec::encode(&snapshot(300, 2_000, 700)).unwrap();
    assert_eq!(
        "d1c66ce0f3c9f2c175bc27fb8c24ec796f8a5663a19cad65ebd598dad0d5a298",
        sha256::hex_digest(text.as_bytes())
    );
}

/// More rows than 200,000, in one record of more than 16 Mi characters.
#[test]
fn playlists_as_long_as_the_phone_writes_them_are_written_and_read_back() {
    let whole = snapshot(300, 0, 200_001);
    let text = codec::encode(&whole).unwrap();
    assert!(text.lines().any(|line| line.len() > 16 * 1024 * 1024));
    let read = codec::decode(&text).unwrap();
    assert!(read.playlists == whole.playlists);
}

/// An import of listens stops near 500,000, and the next one heard is recorded all the same.
#[test]
fn a_history_of_more_than_half_a_million_listens_makes_a_backup() {
    let mut log = String::new();
    for i in 0..500_001 {
        writeln!(log, "v3|61|{i}|1|2|1|0||1").unwrap();
    }
    let files = BTreeMap::from([(names::LISTENING_HISTORY, Some(log.into_bytes()))]);
    let mut here = device(Vec::new());
    let captured = engine::capture(files, &mut here.library, &here.desktop, 1);
    assert_eq!(500_001, captured.unwrap().listening_history.len());
}

/// The numbers of the phone's `LocalBackupCodec`: one that changes there changes here.
#[test]
fn the_limits_are_the_phones() {
    const MI: usize = 1024 * 1024;
    assert_eq!(1024 * MI, codec::MAX_TEXT_CHARS);
    assert_eq!(64 * MI, codec::MAX_KEPT_TEXT_CHARS);
    assert_eq!(128 * MI, codec::MAX_RECORD_CHARS);
    assert_eq!(2 * MI + 1, codec::MAX_ENCODED_FIELD_CHARS);
    assert_eq!(200_000, codec::MAX_TRACKS);
    assert_eq!(10_000, codec::MAX_PLAYLISTS);
    assert_eq!(2_000_000, codec::MAX_PLAYLIST_TRACKS);
    assert_eq!(1_000_000, codec::MAX_HISTORY_EVENTS);
    assert_eq!(100, codec::MAX_SEARCHES);
    assert_eq!(16 * 1024, codec::MAX_RECENT_SEARCH_QUERY_CHARS);
    assert_eq!(16 * 1024, codec::MAX_RECENT_SEARCH_QUERY_BYTES);
    assert_eq!(100_000, codec::MAX_ARTIST_EXCLUSIONS);
    assert_eq!(2_000, codec::MAX_DUPLICATE_VERDICTS);
    assert_eq!(200_000, codec::MAX_DUPLICATE_VERDICT_MEMBERS);
}

/// Gives a file's bytes at most `most` at a time.
struct Slow<'a> {
    bytes: &'a [u8],
    most: usize,
}

impl Read for Slow<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let most = into.len().min(self.most);
        self.bytes.read(&mut into[..most])
    }
}

#[test]
fn a_file_saved_again_as_utf16_or_with_other_line_ends_still_reads() {
    let whole = snapshot(30, 200, 40);
    let text = codec::encode(&whole).unwrap();
    let utf16 = |mark: [u8; 2], bytes: fn(u16) -> [u8; 2]| -> Vec<u8> {
        mark.into_iter()
            .chain(text.encode_utf16().flat_map(bytes))
            .collect()
    };
    for bytes in [
        text.clone().into_bytes(),
        utf16([0xFF, 0xFE], u16::to_le_bytes),
        utf16([0xFE, 0xFF], u16::to_be_bytes),
        text.replace('\n', "\r\n").into_bytes(),
    ] {
        // Whole pieces, and ones that cut every character in two.
        for most in [usize::MAX, 1, 3] {
            let read = codec::read(Slow {
                bytes: &bytes,
                most,
            })
            .unwrap();
            assert_eq!(whole.listening_history, read.listening_history);
            assert_eq!(whole.playlists, read.playlists);
            assert_eq!(whole.tracks, read.tracks);
        }
    }
    let marked = [b"\xEF\xBB\xBF", text.as_bytes()].concat();
    let accented = text.replacen("Q\ts", "Q\té", 1).into_bytes();
    for bytes in [marked, accented, Vec::new(), vec![0xFF]] {
        let read = codec::read(&bytes[..]);
        assert!(matches!(read, Err(BackupError::Format(_))), "{read:?}");
    }
}

/// A document of `start` and then record after record, without an end.
struct Endless<F> {
    piece: Vec<u8>,
    at: usize,
    made: usize,
    record: F,
}

impl<F: FnMut(usize) -> String> Read for Endless<F> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        if self.at == self.piece.len() {
            self.piece = (self.record)(self.made).into_bytes();
            self.made += 1;
            self.at = 0;
        }
        let count = into.len().min(self.piece.len() - self.at);
        into[..count].copy_from_slice(&self.piece[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

fn refused(why: &str, record: impl FnMut(usize) -> String) {
    let start = codec::encode(&empty_snapshot()).unwrap();
    let read = codec::read(Endless {
        piece: start.into_bytes(),
        at: 0,
        made: 0,
        record,
    });
    match read {
        Err(BackupError::Format(e)) => assert!(e.0.contains(why), "{e}"),
        other => panic!("{why}: {other:?}"),
    }
}

#[test]
fn a_file_that_never_ends_is_refused_before_it_fills_the_memory() {
    refused("Backup field exceeds", |_| "61".repeat(5_000));
    refused("Too many track references", |i| {
        let id = hex(i);
        format!("H\ts{id}\t1\t1\tn\t0\t0\tn\tn\t0\tn\tn\tn\tn\tn\n")
    });
    // A playlist that says it is of a size no file may have reserves nothing for it.
    refused("Too many playlist entries", |_| {
        "P\ts61\ts61\t1\t1\t2000001\ts61\n".into()
    });
}

/// `i` as a field holds it: the hex of its decimal digits.
fn hex(i: usize) -> String {
    i.to_string().bytes().map(|b| format!("{b:02x}")).collect()
}

/// Slow without optimisation: it reads some hundred megabytes.
#[test]
#[ignore = "long: run in release"]
fn a_file_of_too_much_text_is_refused_before_it_fills_the_memory() {
    let long = "61".repeat(500_000);
    refused("Backup exceeds the supported size", |i| {
        let number = hex(i);
        format!("T\ts{number}\ts{number}{long}\tn\tn\tn\n")
    });
    refused("Backup record exceeds", |i| {
        if i == 0 {
            "N".into()
        } else {
            // Few and long: many fields would be too many entries first.
            format!("\ts{long}")
        }
    });
}

/// The most listens and playlist rows a backup holds, through a file and back.
#[test]
#[ignore = "long: writes a file of 700 MB; run in release"]
fn the_largest_backup_is_written_and_read_back() {
    let mut whole = snapshot(30_000, codec::MAX_HISTORY_EVENTS, 250_000);
    let one = whole.playlists.remove(0);
    whole.playlists = (0..codec::MAX_PLAYLIST_TRACKS / 250_000)
        .map(|i| BackupPlaylist {
            id: format!("list-{i}").into(),
            ..one.clone()
        })
        .collect();
    let dir = TempDir::new("largest");
    let path = dir.path().join("largest.ljbackup");
    let file = io::BufWriter::new(fs::File::create(&path).unwrap());
    let written = codec::write(&whole, file).unwrap();
    assert_eq!(written as u64, fs::metadata(&path).unwrap().len());
    let read = read_backup(&path).unwrap();
    assert!(read.listening_history == whole.listening_history);
    assert!(read.playlists == whole.playlists);
    assert!(read.tracks == whole.tracks);
}

#[test]
fn an_export_that_fails_leaves_the_backup_that_was_there() {
    let long = "a".repeat(1024 * 1024 + 1);
    let mut here = device(vec![track("1", &long, "Artist", "Album", 1_000)]);
    here.set_hearts(&["1"]);
    let out = TempDir::new("earlier");
    let path = out.path().join("mine.ljbackup");
    fs::write(&path, "the earlier one").unwrap();
    let result = export_to_path(here.dir.path(), &mut here.library, &here.desktop, 1, &path);
    match result {
        Err(BackupError::Format(e)) => assert_eq!("Backup field exceeds the supported size", e.0),
        other => panic!("{other:?}"),
    }
    assert_eq!("the earlier one", fs::read_to_string(&path).unwrap());
    assert_eq!(1, fs::read_dir(out.path()).unwrap().count());
}
