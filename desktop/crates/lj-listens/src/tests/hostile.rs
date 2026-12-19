// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The desktop's own tests of input that is broken or built to hurt: it must fail cleanly, with
//! bounded memory and time.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use miniz_oxide::deflate::compress_to_vec;

use super::{history, input, plain, read_all, stored_zip, track};
use crate::importer::{ImportError, Importer, PROGRESS_EVERY};
use crate::matcher::ListenMatcher;
use crate::reader::{self, Limits, ListenRow, ReadError, Stop};
use crate::{loose_form, version_marks};

fn le16(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&(v as u16).to_le_bytes());
}

fn le32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// One DEFLATE entry: with its sizes in the header, or (`descriptor`) with zero sizes and a data
/// descriptor after the data, as a streaming writer leaves it.
fn deflated_entry(out: &mut Vec<u8>, name: &str, text: &[u8], descriptor: bool) {
    let data = compress_to_vec(text, 6);
    le32(out, 0x0403_4b50);
    le16(out, 20);
    le16(out, if descriptor { 0x8 } else { 0 });
    le16(out, 8);
    le16(out, 0);
    le16(out, 0);
    le32(out, 0);
    le32(out, if descriptor { 0 } else { data.len() as u32 });
    le32(out, if descriptor { 0 } else { text.len() as u32 });
    le16(out, name.len() as u32);
    le16(out, 0);
    out.extend_from_slice(name.as_bytes());
    out.extend_from_slice(&data);
    if descriptor {
        le32(out, 0x0807_4b50);
        le32(out, 0);
        le32(out, data.len() as u32);
        le32(out, text.len() as u32);
    }
}

fn central_end(out: &mut Vec<u8>) {
    le32(out, 0x0201_4b50);
    out.extend_from_slice(&[0; 42]);
}

fn titles(rows: &[ListenRow]) -> Vec<&str> {
    rows.iter()
        .map(|r| r.title.as_deref().unwrap_or(""))
        .collect()
}

#[test]
fn deflated_entries_with_and_without_a_data_descriptor_read_through() {
    let mut zip = Vec::new();
    let first = format!(
        "{}\n{}\n",
        plain(1_700_000_000, "A", "One"),
        plain(1_700_000_100, "A", "Two")
    );
    deflated_entry(&mut zip, "listens/2023/11.jsonl", first.as_bytes(), true);
    deflated_entry(
        &mut zip,
        "feedback.jsonl",
        plain(1_700_000_150, "N", "No").as_bytes(),
        true,
    );
    deflated_entry(
        &mut zip,
        "user.json",
        b"{\"user_name\": \"someone\"}",
        false,
    );
    deflated_entry(
        &mut zip,
        "listens/2023/12.jsonl",
        plain(1_700_000_200, "A", "Three").as_bytes(),
        false,
    );
    central_end(&mut zip);
    for chunk in [1, 5, 4096, usize::MAX] {
        let (rows, summary) = read_all(input(zip.clone(), chunk)).unwrap();
        assert_eq!(vec!["One", "Two", "Three"], titles(&rows), "chunk {chunk}");
        assert_eq!(0, summary.unreadable);
    }
}

#[test]
fn a_zip_that_breaks_off_fails_cleanly() {
    let zip = stored_zip(&[("listens/1.jsonl", &plain(1_700_000_000, "A", "One"))]);
    for cut in [10, 31, 45, zip.len() - 60] {
        let result = read_all(input(zip[..cut].to_vec(), 7));
        assert!(
            matches!(result, Err(ReadError::Invalid(_))),
            "cut at {cut}: {result:?}"
        );
    }
    let mut deflated = Vec::new();
    deflated_entry(
        &mut deflated,
        "listens/1.jsonl",
        "x".repeat(10_000).as_bytes(),
        true,
    );
    let cut = deflated.len() - 30;
    assert!(matches!(
        read_all(input(deflated[..cut].to_vec(), 7)),
        Err(ReadError::Invalid(_))
    ));
}

#[test]
fn corrupt_deflate_data_fails_cleanly() {
    let mut zip = Vec::new();
    deflated_entry(
        &mut zip,
        "listens/1.jsonl",
        plain(1_700_000_000, "A", "One").repeat(50).as_bytes(),
        false,
    );
    // Garbage where the compressed data starts.
    let data_at = 30 + "listens/1.jsonl".len();
    for b in &mut zip[data_at..data_at + 8] {
        *b = 0xFF;
    }
    central_end(&mut zip);
    assert!(matches!(
        read_all(input(zip, 64)),
        Err(ReadError::Invalid(_))
    ));
}

#[test]
fn a_decompression_bomb_stops_at_the_uncompressed_limit() {
    let mut zip = Vec::new();
    // 4 MiB of zeros deflate to a few kilobytes; the bound here is 64 KiB.
    deflated_entry(&mut zip, "listens/bomb.jsonl", &vec![b' '; 4 << 20], true);
    central_end(&mut zip);
    let limits = Limits {
        max_uncompressed_bytes: 64 << 10,
        ..Limits::default()
    };
    let result = reader::read_with_limits(input(zip.clone(), 4096), limits, |_| Ok(()));
    assert!(
        matches!(result, Err(ReadError::Invalid(ref why)) if why.contains("too large")),
        "{result:?}"
    );
    // A skipped entry counts too: its bytes are decoded to find where it ends.
    let mut skipped = Vec::new();
    deflated_entry(&mut skipped, "user.json", &vec![b' '; 4 << 20], true);
    central_end(&mut skipped);
    let result = reader::read_with_limits(input(skipped, 4096), limits, |_| Ok(()));
    assert!(matches!(result, Err(ReadError::Invalid(_))), "{result:?}");
}

#[test]
fn too_many_entries_and_encrypted_entries_are_refused() {
    let zip = stored_zip(&[("a.txt", ""), ("b.txt", ""), ("c.txt", "")]);
    let limits = Limits {
        max_zip_entries: 2,
        ..Limits::default()
    };
    assert!(matches!(
        reader::read_with_limits(input(zip, 7), limits, |_| Ok(())),
        Err(ReadError::Invalid(_))
    ));
    let mut encrypted = stored_zip(&[("listens/1.jsonl", "{}")]);
    encrypted[6] = 1;
    assert!(matches!(
        read_all(input(encrypted, 7)),
        Err(ReadError::Invalid(_))
    ));
}

#[test]
fn the_row_limit_truncates_instead_of_failing() {
    let text = (0..10)
        .map(|i| plain(1_700_000_000 + i, "A", "B"))
        .collect::<Vec<_>>()
        .join("\n");
    let limits = Limits {
        max_rows: 3,
        ..Limits::default()
    };
    let mut rows = 0;
    let summary = reader::read_with_limits(input(text.into_bytes(), 7), limits, |_| {
        rows += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(3, rows);
    assert_eq!(3, summary.rows);
    assert!(summary.truncated);
}

#[test]
fn deep_nesting_and_overlong_records_are_unreadable_lines_not_failures() {
    let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
    let long = format!(
        "{{\"listened_at\": 1700000000, \"track_metadata\": {{\"artist_name\": \"{}\"}}}}",
        "é".repeat(5_000)
    );
    let text = [
        plain(1_700_000_000, "A", "One"),
        deep,
        long,
        plain(1_700_000_100, "A", "Two"),
    ]
    .join("\n");
    let limits = Limits {
        max_record_bytes: 4096,
        ..Limits::default()
    };
    let mut rows = Vec::new();
    let summary = reader::read_with_limits(input(text.clone().into_bytes(), 13), limits, |row| {
        rows.push(row);
        Ok(())
    })
    .unwrap();
    assert_eq!(vec!["One", "Two"], titles(&rows));
    assert_eq!(2, summary.unreadable);
    // In the older array form a broken record cannot be skipped: the read fails.
    let array = format!("[{}]", "[".repeat(100));
    assert!(matches!(
        read_all(input(array.into_bytes(), 7)),
        Err(ReadError::Invalid(_))
    ));
}

#[test]
fn text_in_another_encoding_is_read_with_replacement_characters() {
    // "Björk" in Latin-1: the ö is one byte that is no UTF-8.
    let mut line =
        b"{\"listened_at\": 1700000000, \"track_metadata\": {\"artist_name\": \"Bj".to_vec();
    line.push(0xF6);
    line.extend_from_slice(b"rk\", \"track_name\": \"Song\"}}");
    let (rows, _) = read_all(input(line, 5)).unwrap();
    assert_eq!(Some("Bj\u{FFFD}rk"), rows[0].artist.as_deref());
}

#[test]
fn the_row_callback_can_stop_a_read() {
    let text = (0..10)
        .map(|i| plain(1_700_000_000 + i, "A", "B"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut seen = 0;
    let result = reader::read(input(text.into_bytes(), 7), |_| {
        seen += 1;
        if seen == 4 {
            Err(Stop)
        } else {
            Ok(())
        }
    });
    assert!(matches!(result, Err(ReadError::Cancelled)));
    assert_eq!(4, seen);
}

#[test]
fn a_cancelled_import_writes_nothing() {
    let tracks = [track("t", "A", "B", Some(200_000))];
    let hidden = HashSet::new();
    let history = history();
    let rows = PROGRESS_EVERY as i64 + 10;
    let text = (0..rows)
        .map(|i| plain(1_700_000_000 + i * 300, "A", "B"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut asked = Vec::new();
    let result = Importer::new(&tracks, &hidden, 1_800_000_000_000).import(
        &history,
        input(text.into_bytes(), 4096),
        |read| {
            asked.push(read);
            Err(Stop)
        },
    );
    assert!(matches!(result, Err(ImportError::Cancelled)));
    assert_eq!(vec![PROGRESS_EVERY], asked);
    assert!(history.all_events().unwrap().is_empty());
}

#[test]
fn hostile_titles_are_matched_in_bounded_time() {
    let started = Instant::now();
    for title in [
        // About 100,000 characters each, a tenth of a record's bound.
        "(a)".repeat(33_000),
        " - from".repeat(15_000),
        format!("{}x", " -  feat ".repeat(10_000)),
        format!("Song{}", "\u{a8} ".repeat(50_000)),
        "[".repeat(100_000),
    ] {
        let _ = loose_form(Some(&title), true);
        let _ = version_marks(Some(&title));
        let mut matcher = ListenMatcher::new(&[track("t", "A", "Song", Some(200_000))]);
        let _ = matcher.matches(&ListenRow::new(1, Some(&title), Some(&title), None));
    }
    // Seconds in a debug build, a fraction of one optimised; quadratic work would take hours.
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_zip_cut_right_after_an_entry_fails_as_one_cut_inside_it() {
    let zip = stored_zip(&[
        ("listens/1.jsonl", &plain(1_700_000_000, "A", "One")),
        ("listens/2.jsonl", &plain(1_700_000_100, "A", "Two")),
    ]);
    // Without its central directory (46 bytes here), and cut at the second entry's header.
    let second = zip
        .windows(4)
        .rposition(|w| w == [0x50, 0x4b, 0x03, 0x04])
        .unwrap();
    for cut in [zip.len() - 46, second] {
        let result = read_all(input(zip[..cut].to_vec(), 7));
        assert!(
            matches!(result, Err(ReadError::Invalid(ref why)) if why.contains("breaks off")),
            "cut at {cut}: {result:?}"
        );
    }
    let (rows, summary) = read_all(input(zip, 7)).unwrap();
    assert_eq!(vec!["One", "Two"], titles(&rows));
    assert!(!summary.truncated);
}
