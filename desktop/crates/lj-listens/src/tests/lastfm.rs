// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: LastFmCsvTest.kt.

use std::collections::HashSet;
use std::io::{self, Read};

use lj_smart::TrackDescriptor;

use super::{history, input, plain, read_all, track};
use crate::importer::Importer;
use crate::lastfm::date_seconds;
use crate::reader::{self, ListenRow, ReadError, ReadSummary, MAX_RECORD_BYTES};

fn read(text: &str, chunk: usize, bom: bool) -> Result<(Vec<ListenRow>, ReadSummary), ReadError> {
    let mut bytes = if bom {
        vec![0xEF, 0xBB, 0xBF]
    } else {
        Vec::new()
    };
    bytes.extend_from_slice(text.as_bytes());
    read_all(input(bytes, chunk))
}

fn rows(text: &str) -> (Vec<ListenRow>, ReadSummary) {
    read(text, 7, false).expect("reads")
}

fn titles(rows: &[ListenRow]) -> Vec<&str> {
    rows.iter()
        .map(|r| r.title.as_deref().unwrap_or(""))
        .collect()
}

fn refused(text: &str) -> bool {
    matches!(read(text, 7, false), Err(ReadError::Invalid(_)))
}

/// 03 Nov 2026 15:29 UTC.
const NOV3: i64 = 1_793_719_740;

#[test]
fn the_current_tools_file_with_its_bom_quotes_and_now_playing_row() {
    let (rows, summary) = read(
        "Now Artist,Now Album,Now Playing,\n\
         TEEN,In Limbo,Roses & Wine,\"03 Nov 2026, 15:29\"\n\
         \"Crosby, Stills & Nash\",,\"Suite: \"\"Judy Blue Eyes\"\"\",\"03 Nov 2026, 15:20\"\n\
         Земфира,Вендетта,\"Line\nbreak\",\"02 Nov 2026, 09:05\"\n\
         坂本龍一,,戦場のメリークリスマス,\"01 Jan 2020, 00:00\"\n",
        7,
        true,
    )
    .unwrap();
    assert_eq!(4, rows.len());
    assert_eq!(0, summary.unreadable);
    assert_eq!(
        ListenRow::new(NOV3, Some("TEEN"), Some("Roses & Wine"), Some("In Limbo")),
        rows[0]
    );
    assert_eq!(Some("Crosby, Stills & Nash"), rows[1].artist.as_deref());
    assert_eq!(Some("Suite: \"Judy Blue Eyes\""), rows[1].title.as_deref());
    assert_eq!(None, rows[1].release);
    assert_eq!(NOV3 - 9 * 60, rows[1].listened_at_seconds);
    assert_eq!(Some("Земфира"), rows[2].artist.as_deref());
    assert_eq!(Some("Line\nbreak"), rows[2].title.as_deref());
    assert_eq!(Some("戦場のメリークリスマス"), rows[3].title.as_deref());
    assert_eq!(1_577_836_800, rows[3].listened_at_seconds);
}

#[test]
fn the_older_files_without_the_comma_or_quotes_and_with_crlf() {
    let (rows, summary) = self::rows(
        "Myrkur,,Hævnen,23 Feb 2016 17:55\r\nSaltillo,,Remember Me?,22 Feb 2016 18:08\r\n",
    );
    assert_eq!(0, summary.unreadable);
    assert_eq!(vec!["Hævnen", "Remember Me?"], titles(&rows));
    assert_eq!(
        vec![1_456_250_100, 1_456_164_480],
        rows.iter()
            .map(|r| r.listened_at_seconds)
            .collect::<Vec<_>>()
    );
    assert_eq!(None, rows[0].release);
}

#[test]
fn the_first_weeks_three_columns() {
    let (rows, _) = self::rows("Band,Song,22 May 2014 20:11\nBand,Other,22 May 2014 20:07\n");
    assert_eq!(vec!["Song", "Other"], titles(&rows));
    assert_eq!(1_400_789_460, rows[0].listened_at_seconds);
    assert_eq!(None, rows[0].release);
}

#[test]
fn a_header_names_the_columns_and_unix_seconds_win() {
    let (rows, _) = self::rows(
        "uts,utc_time,artist,artist_mbid,album,album_mbid,track,track_mbid\r\n\
         1793719740,\"03 Nov 2026, 15:29\",Artist,,Album,,Song,0F2E9C33-1234-4C1A-9ABC-0123456789AB\r\n\
         ,,Now,,,,Playing,\r\n\
         1793719000,,Artist,,,,Second,\r\n",
    );
    assert_eq!(2, rows.len());
    assert_eq!(
        ListenRow {
            recording_mbid: Some("0f2e9c33-1234-4c1a-9abc-0123456789ab".to_string()),
            ..ListenRow::new(NOV3, Some("Artist"), Some("Song"), Some("Album"))
        },
        rows[0]
    );
    assert_eq!(1_793_719_000, rows[1].listened_at_seconds);
    // Another exporter's order and names.
    let (other, _) = self::rows("artist,album,name,date,mbid\nA,B,C,\"03 Nov 2026, 15:29\",\n");
    assert_eq!(
        vec![ListenRow::new(NOV3, Some("A"), Some("C"), Some("B"))],
        other
    );
}

#[test]
fn an_empty_artist_still_counts_and_broken_rows_are_unreadable() {
    let (rows, summary) = self::rows(
        ",,Untitled,03 Nov 2026 15:29\n\
         A,B,C,yesterday\n\
         A,B\n\
         \n\
         A,B,C,D,E\n\
         A,B,C,03 Nov 2026 15:29\n",
    );
    assert_eq!(
        vec![None, Some("A")],
        rows.iter().map(|r| r.artist.as_deref()).collect::<Vec<_>>()
    );
    assert_eq!(3, summary.unreadable);
}

#[test]
fn a_record_longer_than_the_limit_is_skipped_and_the_next_one_read() {
    let long = "x".repeat(MAX_RECORD_BYTES + 10);
    let (rows, summary) = read(
        &format!(
            "A,B,C,03 Nov 2026 15:29\nA,B,\"{long}\",03 Nov 2026 15:28\nA,B,D,03 Nov 2026 15:27\n"
        ),
        65_536,
        false,
    )
    .unwrap();
    assert_eq!(vec!["C", "D"], titles(&rows));
    assert_eq!(1, summary.unreadable);
}

#[test]
fn what_is_not_csv_is_refused() {
    assert!(refused("\u{0}\u{1}binary junk,with,commas\n"));
    assert!(refused(
        "#EXTM3U\n#EXTINF:123,Artist - Song\n/music/song.mp3\n"
    ));
    assert!(refused("just some words, and more words\n"));
    // JSON is still JSON.
    let (rows, _) = self::rows(&plain(1_700_000_000, "A", "B"));
    assert_eq!(1, rows.len());
}

#[test]
fn an_artist_in_brackets_or_braces_is_no_json() {
    let (rows, _) = read(
        "[dunkelbunt],Album,Song,\"03 Nov 2026, 15:29\"\n{Artist},,Other,\"03 Nov 2026, 15:20\"\n",
        7,
        true,
    )
    .unwrap();
    assert_eq!(
        vec![Some("[dunkelbunt]"), Some("{Artist}")],
        rows.iter().map(|r| r.artist.as_deref()).collect::<Vec<_>>()
    );
    let (braced, _) = self::rows("{Artist},,Other,03 Nov 2026 15:20\n");
    assert_eq!(1, braced.len());
    // A JSON array or object still opens as one.
    let array = format!("[\n  {}\n]", plain(1_700_000_000, "A", "B"));
    assert_eq!(1, self::rows(&array).0.len());
}

#[test]
fn a_number_is_no_date_and_nothing_predates_scrobbling() {
    // A track list with years, or with lengths: no Last.fm history.
    assert!(refused(
        "Daft Punk,Discovery,One More Time,2001\nA,B,C,1999\n"
    ));
    assert!(refused("Band,Song,320\n"));
    let (rows, summary) = self::rows(
        "A,B,C,03 Nov 2026 15:29\nA,B,D,2001\nA,B,E,\"01 Jan 1999, 10:00\"\nA,B,F,01 Jan 1970 00:10\n",
    );
    assert_eq!(vec!["C"], titles(&rows));
    assert_eq!(3, summary.unreadable);
}

#[test]
fn prose_with_commas_is_refused_even_when_it_ends_in_one() {
    assert!(refused(
        "Hello, how are you, today,\nI am fine, thanks, and you,\n"
    ));
    assert!(refused("Hello, how are you, today,\nFine thanks\n"));
    // A file holding only the track playing when it was saved is a Last.fm CSV with no listens.
    assert_eq!(0, self::rows("Artist,Album,Song,\n").0.len());
}

#[test]
fn a_record_of_many_empty_fields_is_unreadable_not_collected() {
    let text = format!(
        "A,B,C,03 Nov 2026 15:29\n{}\nA,B,D,03 Nov 2026 15:28\n",
        ",".repeat(200_000)
    );
    let (rows, summary) = read(&text, 65_536, false).unwrap();
    assert_eq!(vec!["C", "D"], titles(&rows));
    assert_eq!(1, summary.unreadable);
}

#[test]
fn a_quote_inside_an_overlong_record_does_not_swallow_the_next_lines() {
    let text = format!(
        "A,B,C,03 Nov 2026 15:29\n{}12\" Mix,x\nA,B,D,03 Nov 2026 15:28\nA,B,E,03 Nov 2026 15:27\n",
        ",".repeat(200_000)
    );
    let (rows, summary) = read(&text, 65_536, false).unwrap();
    assert_eq!(vec!["C", "D", "E"], titles(&rows));
    assert_eq!(1, summary.unreadable);
}

#[test]
fn only_last_fms_minute_dates_are_whole_minutes() {
    assert!(self::rows("A,B,C,03 Nov 2026 15:29\n").1.minute_precision);
    assert!(
        !self::rows("artist,track,date\nA,C,2021-01-31T16:58:20Z\n")
            .1
            .minute_precision
    );
    assert!(
        !self::rows("uts,artist,track\n1793719740,A,C\n")
            .1
            .minute_precision
    );
}

#[test]
fn last_fm_dates() {
    assert_eq!(Some(NOV3), date_seconds("03 Nov 2026, 15:29"));
    assert_eq!(Some(NOV3), date_seconds("3 nov 2026 15:29"));
    assert_eq!(Some(NOV3), date_seconds("2026-11-03T15:29:00Z"));
    assert_eq!(None, date_seconds("31 Foo 2026 15:29"));
    assert_eq!(None, date_seconds("03 Nov 2026 25:29"));
    assert_eq!(None, date_seconds("1793719740"));
}

/// Last.fm's date text for epoch `seconds`, UTC: `"14 Nov 2023, 22:13"` (`LastFmCsvTestDates`).
fn format_date(seconds: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let days = seconds.div_euclid(86_400);
    let in_day = seconds - days * 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    format!(
        "\"{day:02} {} {year}, {:02}:{:02}\"",
        MONTHS[(month - 1) as usize],
        in_day / 3600,
        (in_day % 3600) / 60
    )
}

/// `artist,album,name,date` rows produced on demand: the file is never held (`GeneratedCsv`).
struct GeneratedCsv {
    rows: u64,
    row: u64,
    pending: Vec<u8>,
    at: usize,
}

impl Read for GeneratedCsv {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.at == self.pending.len() {
            if self.row == self.rows {
                return Ok(0);
            }
            let seconds = 1_700_000_000 - self.row as i64 * 180;
            let song = self.row % 3001;
            self.pending = format!(
                "\"Artist {}, the Band\",Album {},Song {song},{}\n",
                song % 997,
                self.row % 83,
                format_date(seconds)
            )
            .into_bytes();
            self.at = 0;
            self.row += 1;
        }
        let count = buffer.len().min(self.pending.len() - self.at);
        buffer[..count].copy_from_slice(&self.pending[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

#[test]
fn a_hundred_thousand_rows_stream_through_a_small_buffer() {
    let generated = GeneratedCsv {
        rows: 100_000,
        row: 0,
        pending: Vec::new(),
        at: 0,
    };
    let mut rows = 0u64;
    let mut last = 0;
    let summary = reader::read(generated, |row| {
        rows += 1;
        last = row.listened_at_seconds;
        Ok(())
    })
    .unwrap();
    assert_eq!(100_000, rows);
    assert_eq!(100_000, summary.rows);
    assert!(!summary.truncated);
    assert!(last > 0);
}

fn csv_tracks() -> Vec<TrackDescriptor> {
    vec![
        track(
            "t1",
            "Crosby, Stills & Nash",
            "Suite: Judy Blue Eyes",
            Some(450_000),
        ),
        track("t2", "Земфира", "Хочешь?", Some(220_000)),
        TrackDescriptor {
            artists: vec!["Calvin Harris".to_string(), "Dua Lipa".to_string()],
            ..track("t3", "Calvin Harris & Dua Lipa", "One Kiss", Some(214_000))
        },
    ]
}

#[test]
fn a_csv_import_matches_writes_and_does_not_double_on_reimport() {
    let history = history();
    let file = "Now,,Playing,\n\
                \"Crosby, Stills & Nash\",CSN,\"Suite: Judy Blue Eyes\",\"03 Nov 2026, 15:29\"\n\
                Земфира,Вендетта,Хочешь?,\"03 Nov 2026, 15:20\"\n\
                Calvin Harris,One Kiss,One Kiss,\"02 Nov 2026, 10:00\"\n\
                Somebody Else,,Unknown,\"02 Nov 2026, 09:00\"\n";
    let tracks = csv_tracks();
    let hidden = HashSet::new();
    let importer = Importer::new(&tracks, &hidden, 1_800_000_000_000);
    let first = importer
        .import(&history, input(file.as_bytes(), 4096), |_| Ok(()))
        .unwrap();
    assert_eq!(4, first.listens_read);
    assert_eq!(3, first.imported);
    assert_eq!(1, first.not_in_library);
    assert_eq!(0, first.unreadable);
    let events = history.all_events().unwrap();
    assert_eq!(
        ["t1", "t2", "t3"].into_iter().collect::<HashSet<_>>(),
        events
            .iter()
            .map(|e| e.track_id.as_str())
            .collect::<HashSet<_>>()
    );
    assert_eq!(
        Some(NOV3 * 1000),
        events.iter().map(|e| e.started_at_ms).max()
    );

    let again = Importer::new(&tracks, &hidden, 1_800_000_000_000)
        .import(&history, input(file.as_bytes(), 4096), |_| Ok(()))
        .unwrap();
    assert_eq!(0, again.imported);
    assert_eq!(3, again.already_present);
    assert_eq!(events, history.all_events().unwrap());
}

#[test]
fn repeats_a_whole_play_apart_stay_two_listens_at_minute_precision() {
    let tracks = vec![
        track("s", "A", "S", Some(150_000)),
        track("r", "A", "R", Some(100_000)),
    ];
    let hidden = HashSet::new();
    let history = history();
    // Played 15:29:10 and 15:31:40 (150 s), 15:29:05 and 15:30:45 (100 s); one play scrobbled twice
    // in one minute.
    let file = "A,,S,\"03 Nov 2026, 15:31\"\nA,,S,\"03 Nov 2026, 15:29\"\n\
                A,,R,\"02 Nov 2026, 15:30\"\nA,,R,\"02 Nov 2026, 15:29\"\n\
                A,,S,\"01 Nov 2026, 10:00\"\nA,,S,\"01 Nov 2026, 10:00\"\n";
    let report = Importer::new(&tracks, &hidden, 1_800_000_000_000)
        .import(&history, input(file.as_bytes(), 4096), |_| Ok(()))
        .unwrap();
    assert_eq!(5, report.imported);
    assert_eq!(1, report.already_present);
}

#[test]
fn only_the_first_row_without_a_date_is_the_playing_track() {
    // Further down, a row without its date is a listen that cannot be read, and is counted.
    let (rows, summary) = self::rows(
        "Now,,Playing,\nA,B,C,03 Nov 2026 15:29\nA,B,Lost,\nA,B,D,03 Nov 2026 15:20\nA,B,Also lost,\n",
    );
    assert_eq!(vec!["C", "D"], titles(&rows));
    assert_eq!(2, summary.unreadable);
    // With a header naming the columns, the first row after it is the one that may be playing.
    let (rows, summary) =
        self::rows("artist,album,name,date\nNow,,Playing,\nA,B,C,03 Nov 2026 15:29\nA,B,Lost,\n");
    assert_eq!(vec!["C"], titles(&rows));
    assert_eq!(1, summary.unreadable);
}

#[test]
fn the_track_that_was_playing_may_be_named_on_every_page() {
    let (rows, summary) = self::rows(
        "Now,,Playing,\nA,B,C,03 Nov 2026 15:29\nNow,,Playing,\nA,B,D,03 Nov 2026 15:20\nA,B,Lost,\nNow,,Playing,\n",
    );
    assert_eq!(vec!["C", "D"], titles(&rows));
    assert_eq!(1, summary.unreadable);
}
