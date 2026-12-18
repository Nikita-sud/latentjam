// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: ListenBrainzExportReaderTest.kt.

use super::{input, listen, plain, read_all, stored_zip};
use crate::json::Json;
use crate::reader::{is_listen_entry, listened_at_seconds, ListenRow, ReadError};

fn read(bytes: &[u8], chunk: usize) -> (Vec<ListenRow>, crate::ReadSummary) {
    read_all(input(bytes, chunk)).expect("reads")
}

#[test]
fn reads_json_lines_and_skips_broken_lines() {
    let text = [
        listen(
            1_700_000_000,
            "Artist",
            "Song",
            Some("Album"),
            Some(200_000),
        ),
        "{\"listened_at\": 1700000100, \"track_metadata\": {broken".to_string(),
        "{\"user_name\": \"someone\"}".to_string(),
        plain(1_700_000_200, "Other", "Tune"),
        String::new(),
    ]
    .join("\n");
    let (rows, summary) = read(text.as_bytes(), usize::MAX);
    assert_eq!(
        vec!["Song", "Tune"],
        rows.iter()
            .map(|r| r.title.as_deref().unwrap())
            .collect::<Vec<_>>()
    );
    assert_eq!(2, summary.rows);
    assert_eq!(1, summary.unreadable);
    assert!(!summary.truncated);
    assert_eq!(
        ListenRow {
            duration_ms: Some(200_000),
            ..ListenRow::new(1_700_000_000, Some("Artist"), Some("Song"), Some("Album"))
        },
        rows[0]
    );
}

#[test]
fn reads_the_older_json_array_with_a_byte_order_mark() {
    let text = format!(
        "\u{FEFF}[\n{}\n]\n",
        [
            plain(1_600_000_000, "A", "One"),
            plain(1_600_000_300, "B", "Two")
        ]
        .join(",\n")
    );
    let (rows, summary) = read(text.as_bytes(), 7);
    assert_eq!(
        vec!["One", "Two"],
        rows.iter()
            .map(|r| r.title.as_deref().unwrap())
            .collect::<Vec<_>>()
    );
    assert_eq!(2, summary.rows);
}

#[test]
fn a_broken_json_array_fails_the_read() {
    let text = format!("[{}, {{\"listened_at\": ", plain(1_600_000_000, "A", "One"));
    assert!(matches!(
        read_all(input(text.as_bytes(), usize::MAX)),
        Err(ReadError::Invalid(_))
    ));
}

#[test]
fn a_file_that_is_neither_zip_nor_json_fails_at_once() {
    let mut not_an_export = vec![0x49, 0x44, 0x33, 0x04];
    not_an_export.extend(std::iter::repeat_n(0x0A, 10_000));
    assert!(matches!(
        read_all(input(not_an_export, usize::MAX)),
        Err(ReadError::Invalid(_))
    ));
    // Leading whitespace before JSON still reads, and an empty file holds no listens.
    let spaced = format!("\n  {}", plain(1_700_000_000, "A", "B"));
    assert_eq!(1, read(spaced.as_bytes(), usize::MAX).0.len());
    assert_eq!(0, read(&[], usize::MAX).0.len());
}

#[test]
fn decodes_escapes_and_multibyte_text() {
    let line = "{\"listened_at\":1700000000,\"track_metadata\":{\"artist_name\":\"Bj\\u00f6rk \\ud83c\\udfb5\",\
                \"track_name\":\"Привет \\\"мир\\\" ✓\"}}";
    let (rows, _) = read(line.as_bytes(), 3);
    assert_eq!(1, rows.len());
    assert_eq!(Some("Björk 🎵"), rows[0].artist.as_deref());
    assert_eq!(Some("Привет \"мир\" ✓"), rows[0].title.as_deref());
}

#[test]
fn reads_durations_mbids_and_mapped_names() {
    let line = r#"{"listened_at": 1700000000, "track_metadata": {"artist_name": "a", "track_name": "t",
        "additional_info": {"duration": 215.5},
        "mbid_mapping": {"recording_mbid": "0F8D2E36-7C4B-4C8C-9F5E-1A2B3C4D5E6F", "recording_name": "Mapped",
        "artists": [{"artist_credit_name": "X", "join_phrase": " & "}, {"artist_credit_name": "Y", "join_phrase": ""}]}}}"#
        .replace('\n', " ");
    let (rows, _) = read(line.as_bytes(), usize::MAX);
    assert_eq!(1, rows.len());
    let row = &rows[0];
    assert_eq!(Some(215_500), row.duration_ms);
    assert_eq!(
        Some("0f8d2e36-7c4b-4c8c-9f5e-1a2b3c4d5e6f"),
        row.recording_mbid.as_deref()
    );
    assert_eq!(Some("Mapped"), row.mapped_title.as_deref());
    assert_eq!(Some("X & Y"), row.mapped_artist.as_deref());
}

#[test]
fn reads_timestamps_in_seconds_milliseconds_and_iso() {
    let text = |s: &str| listened_at_seconds(Some(&Json::Str(s.to_string())));
    assert_eq!(
        Some(1_700_000_000),
        listened_at_seconds(Some(&Json::Long(1_700_000_000)))
    );
    assert_eq!(
        Some(1_700_000_000),
        listened_at_seconds(Some(&Json::Long(1_700_000_000_123)))
    );
    assert_eq!(Some(1_700_000_000), text("1700000000"));
    assert_eq!(Some(1_700_000_000), text("2023-11-14T22:13:20Z"));
    assert_eq!(Some(1_700_000_000), text("2023-11-15T00:13:20+02:00"));
    assert_eq!(Some(1_700_000_000), text("2023-11-14 22:13:20.5"));
    assert_eq!(None, text("yesterday"));
    assert_eq!(None, listened_at_seconds(None));
}

#[test]
fn reads_the_api_envelope() {
    let text = format!(
        "{{\"payload\": {{\"count\": 2, \"listens\": [{},{}]}}}}",
        plain(1_700_000_000, "A", "One"),
        plain(1_700_000_001, "A", "Two")
    );
    assert_eq!(2, read(text.as_bytes(), usize::MAX).0.len());
}

#[test]
fn reads_the_listen_files_of_a_stored_zip_and_skips_the_rest() {
    let feedback = plain(1_700_000_009, "Nope", "Feedback");
    let first = format!("{}\n", plain(1_700_000_000, "A", "One"));
    let second = format!(
        "{}\n{}",
        plain(1_702_000_000, "B", "Two"),
        plain(1_702_000_500, "C", "Three")
    );
    let zip = stored_zip(&[
        (
            "user.json",
            "{\"user_name\": \"someone\", \"listened_at\": 1}",
        ),
        ("feedback.jsonl", &feedback),
        ("listens/", ""),
        ("listens/2023/11.jsonl", &first),
        ("listens/2023/12.jsonl", &second),
    ]);
    let (rows, summary) = read(&zip, 11);
    assert_eq!(
        vec!["One", "Two", "Three"],
        rows.iter()
            .map(|r| r.title.as_deref().unwrap())
            .collect::<Vec<_>>()
    );
    assert_eq!(3, summary.rows);
    assert_eq!(0, summary.unreadable);
}

#[test]
fn picks_listen_entries_by_name() {
    assert!(is_listen_entry("listens/2024/1.jsonl"));
    assert!(is_listen_entry("someone_lb-2023-01-01.json"));
    assert!(!is_listen_entry("user.json"));
    assert!(!is_listen_entry("pinned_recording.jsonl"));
    assert!(!is_listen_entry("__MACOSX/listens/._1.jsonl"));
    assert!(!is_listen_entry("listens/"));
}

#[test]
fn an_empty_file_has_no_listens() {
    let (rows, summary) = read(&[], usize::MAX);
    assert!(rows.is_empty());
    assert_eq!(0, summary.rows);
}
