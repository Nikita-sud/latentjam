// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The record counts a desktop backup carries in its "K" list: a file they do not match was cut
//! short or damaged and is refused whole; a file without them (a phone's, an older desktop's) is
//! read as before, but a replace from it does not empty a section this device holds data in.

mod common;

use std::fs;

use common::*;
use lj_backup::codec;
use lj_backup::{
    kt, restore_from_path, restore_outcome, BackupError, RestoreMessage, RestoreMode, Section,
    Sections,
};

/// A device with something in every file, and its backup's text.
fn busy_device() -> (Device, String) {
    let tracks = vec![
        track("a", "Song A", "Artist", "Album", 200_000),
        track("b", "Song B", "Artist", "Album", 240_000),
    ];
    let mut d = device(tracks);
    d.replace_playlists(&[playlist("p", "Mix", &["a", "b"], &["a", "b"])]);
    d.record(event("a", 100));
    d.record(event("b", 200));
    d.searches().record("Виктор Цой").unwrap();
    d.hide("b");
    d.exclusions().exclude_track(&hid("a")).unwrap();
    d.exclusions().exclude_artist("Various Artists").unwrap();
    d.set_hearts(&["b", "a"]);
    d.remember_verdict(&["a", "b"]);
    let text = d.export();
    (d, text)
}

/// The text of the "K" record's key list.
fn look_of(text: &str) -> String {
    let record = text.lines().find(|l| l.starts_with("K\t")).unwrap();
    let field = record.split('\t').nth(1).unwrap();
    kt::payload_hex_decode(&field[1..]).unwrap()
}

/// `text` with its "K" key list made by `rewrite`.
fn with_look(text: &str, rewrite: impl Fn(&str) -> String) -> String {
    text.lines()
        .map(|line| match line.strip_prefix("K\t") {
            Some(rest) => {
                let (look, style) = rest.split_once('\t').unwrap();
                let look = rewrite(&kt::payload_hex_decode(&look[1..]).unwrap());
                format!("K\ts{}\t{style}\n", kt::hex(&look))
            }
            None => format!("{line}\n"),
        })
        .collect()
}

/// `look` without its record counts, as an older desktop wrote it.
fn without_counts(look: &str) -> String {
    look.split(';')
        .filter(|pair| !pair.starts_with("record_counts="))
        .collect::<Vec<_>>()
        .join(";")
}

/// `text` as a backup that does not count its records.
fn countless(text: &str) -> String {
    with_look(text, without_counts)
}

/// `text` up to the end of its last line that starts with one of `tags`, as a copy cut there.
fn cut_after_last(text: &str, tags: &[&str]) -> String {
    let mut out = String::new();
    let mut kept = 0;
    for line in text.split_inclusive('\n') {
        out.push_str(line);
        if tags.iter().any(|t| line.starts_with(&format!("{t}\t"))) {
            kept = out.len();
        }
    }
    out.truncate(kept);
    out
}

/// Restores `bytes` from a file into `d` in `mode`.
fn restore_file(
    d: &mut Device,
    bytes: &[u8],
    mode: RestoreMode,
) -> Result<lj_backup::RestoreReport, BackupError> {
    let file = TempDir::new("counts-file");
    let path = file.path().join("backup.ljbackup");
    fs::write(&path, bytes).unwrap();
    restore_from_path(
        &path,
        d.dir.path(),
        &mut d.library,
        &d.desktop,
        mode,
        &Sections::default(),
    )
}

#[test]
fn every_cut_of_a_counted_backup_at_a_line_end_is_refused_whole() {
    let (mut d, text) = busy_device();
    let look = look_of(&text);
    assert!(
        look.contains(";record_counts=1001:T2,P1,H2,Q1,D1,X1,A1,F2,N1"),
        "{look}"
    );
    let before = d.files();
    let ends: Vec<usize> = text.match_indices('\n').map(|(i, _)| i + 1).collect();
    assert!(ends.len() > 12, "{} lines", ends.len());
    // Every line end but the last (the whole file), and the whole file less its last line break
    // or more: the end of the last record lost.
    let mut cuts: Vec<usize> = ends[..ends.len() - 1].to_vec();
    cuts.extend([text.len() - 1, text.len() - 3]);
    for cut in cuts {
        let part = &text[..cut];
        assert!(codec::decode(part).is_err(), "cut at {cut} read");
        for mode in [RestoreMode::Merge, RestoreMode::Replace] {
            let result = restore_file(&mut d, part.as_bytes(), mode);
            let outcome = restore_outcome(&result);
            assert!(!outcome.reload_app);
            assert_eq!(outcome.message, RestoreMessage::Invalid);
            let error = result.expect_err("a cut backup was restored");
            assert!(
                matches!(error, BackupError::CutShort(_) | BackupError::Format(_)),
                "cut at {cut}: {error}"
            );
            assert_eq!(before, d.files(), "{mode:?}, cut at {cut}: {error}");
        }
    }
    // A cut after the look record is told as one: its counts say what is missing.
    let after_history = cut_after_last(&text, &["H"]);
    let error = restore_file(&mut d, after_history.as_bytes(), RestoreMode::Replace).unwrap_err();
    assert!(matches!(error, BackupError::CutShort(_)), "{error}");
    assert_eq!(
        "The backup file is cut short or damaged (it says it holds 1 \"Q\" records and holds 0), \
         so it was refused",
        error.to_string()
    );
    // The whole file restores.
    restore_file(&mut d, text.as_bytes(), RestoreMode::Replace).unwrap();
}

#[test]
fn a_counted_backup_round_trips_and_says_it_is_complete() {
    let (mut d, text) = busy_device();
    let snapshot = codec::decode(&text).unwrap();
    assert!(snapshot.complete);
    assert_eq!(text, codec::encode(&snapshot).unwrap());
    // Restored into an empty device and exported again: the same lists.
    let mut fresh = device(d.library.tracks.clone());
    fresh.now_ms = d.now_ms - 1;
    let report = fresh.import(&text, RestoreMode::Replace);
    assert!(report.sections_kept.is_empty());
    assert_eq!(text, fresh.export());
    // A settings-only document (the kept phone settings) counts its records too.
    let settings = codec::encode(&codec::Snapshot::empty(
        0,
        lj_backup::settings::BackupSettings::phone_defaults(),
    ))
    .unwrap();
    assert!(look_of(&settings).contains(";record_counts=0:T0,P0,H0,Q0,D0,X0,A0,F0,N0"));
    assert!(codec::decode(&settings).unwrap().complete);
    // A count that does not match a whole file is refused as well.
    let more = with_look(&text, |look| look.replace(",N1", ",N2"));
    assert!(matches!(
        restore_file(&mut d, more.as_bytes(), RestoreMode::Merge),
        Err(BackupError::CutShort(_))
    ));
    // And a value no build wrote is no backup.
    let broken = with_look(&text, |look| look.replace(":T2,", ":T2x,"));
    assert!(matches!(
        restore_file(&mut d, broken.as_bytes(), RestoreMode::Merge),
        Err(BackupError::Format(_))
    ));
}

#[test]
fn an_older_backup_without_counts_still_restores() {
    let (d, text) = busy_device();
    let old = countless(&text);
    assert!(!look_of(&old).contains("record_counts"));
    let snapshot = codec::decode(&old).unwrap();
    assert!(!snapshot.complete);
    let mut whole = codec::decode(&text).unwrap();
    whole.complete = false;
    // A file that does not count its records says which kind came last: the verdicts.
    assert_eq!(Some("N"), snapshot.last_record.as_deref());
    whole.last_record = Some("N".to_owned());
    assert_eq!(whole, snapshot);
    for mode in [RestoreMode::Merge, RestoreMode::Replace] {
        let mut fresh = device(d.library.tracks.clone());
        let report = restore_file(&mut fresh, old.as_bytes(), mode).unwrap();
        assert!(report.sections_kept.is_empty(), "{mode:?}");
        assert_eq!(d.all_playlists(), fresh.all_playlists());
        assert_eq!(d.events(), fresh.events());
        assert_eq!(d.hearts(), fresh.hearts());
        assert_eq!(d.verdicts(), fresh.verdicts());
        assert_eq!(d.hidden_ids(), fresh.hidden_ids());
    }
}

#[test]
fn a_phone_backup_with_keys_it_alone_knows_still_restores() {
    let (d, text) = busy_device();
    // The phone writes the keys it reads and none of the desktop's; a later phone, keys more.
    let phone = with_look(&text, |look| {
        let pairs: Vec<&str> = look
            .split(';')
            .filter(|p| {
                ![
                    "record_counts=",
                    "heart_times=",
                    "history_kept=",
                    "playlists_kept=",
                ]
                .iter()
                .any(|k| p.starts_with(k))
            })
            .collect();
        format!("{};future=1;later=a,b", pairs.join(";"))
    });
    let snapshot = codec::decode(&phone).unwrap();
    assert!(!snapshot.complete);
    assert_eq!(
        vec!["future=1".to_owned(), "later=a,b".to_owned()],
        snapshot.settings.other_look_pairs
    );
    let mut fresh = device(d.library.tracks.clone());
    let report = restore_file(&mut fresh, phone.as_bytes(), RestoreMode::Replace).unwrap();
    assert!(report.sections_kept.is_empty());
    assert_eq!(d.all_playlists(), fresh.all_playlists());
    assert_eq!(d.events(), fresh.events());
}

#[test]
fn counts_an_older_desktop_carried_over_from_another_file_are_set_aside() {
    // An older desktop keeps a pair it does not know and writes it into its next backup, made at
    // a time of its own: those counts speak for the other file, and are neither checked nor kept.
    let (d, text) = busy_device();
    let carried = with_look(&text, |look| {
        format!(
            "{};record_counts=5:T9,P9,H9,Q9,D9,X9,A9,F9,N9",
            without_counts(look)
        )
    });
    let snapshot = codec::decode(&carried).unwrap();
    assert!(!snapshot.complete);
    assert!(snapshot.settings.other_look_pairs.is_empty());
    let mut fresh = device(d.library.tracks.clone());
    restore_file(&mut fresh, carried.as_bytes(), RestoreMode::Merge).unwrap();
    assert_eq!(d.all_playlists(), fresh.all_playlists());
    // Exported again, the backup counts its own records, once.
    let again = look_of(&fresh.export());
    assert_eq!(1, again.matches("record_counts=").count(), "{again}");
    assert!(!again.contains("record_counts=5:"), "{again}");
}

#[test]
fn a_replace_from_a_countless_file_cut_off_keeps_what_it_has_nothing_for() {
    // A phone's backup cut off after its listens: the searches, hidden tracks, exclusions, hearts
    // and verdicts that followed are gone, and nothing in the file tells it.
    let (_, text) = busy_device();
    let cut = cut_after_last(&countless(&text), &["H"]);
    assert!(codec::decode(&cut).is_ok());
    let (mut d, _) = busy_device();
    let before = d.files();
    let report = restore_file(&mut d, cut.as_bytes(), RestoreMode::Replace).unwrap();
    assert_eq!(
        vec![
            Section::Favorites,
            Section::RecentSearches,
            Section::HiddenTracks,
            Section::SmartExclusions,
            Section::DuplicateDecisions,
        ],
        report.sections_kept
    );
    for kept in &report.sections_kept {
        assert!(!report.completed_sections.contains(kept), "{kept:?}");
    }
    assert!(report.completed_sections.contains(&Section::Playlists));
    assert!(report
        .completed_sections
        .contains(&Section::ListeningHistory));
    let after = d.files();
    for name in [
        "favorites.txt",
        "favorite_times.txt",
        "recent_searches.txt",
        "hidden_tracks.txt",
        "smart_exclusions.txt",
        "duplicate_dismissals.txt",
    ] {
        assert_eq!(before.get(name), after.get(name), "{name}");
    }
    assert_eq!(vec!["b", "a"], d.hearts());
    assert_eq!(1, d.verdicts().len());
    // A device with nothing in a section has nothing to keep: the restore says nothing of it.
    let mut empty = device(d.library.tracks.clone());
    let report = restore_file(&mut empty, cut.as_bytes(), RestoreMode::Replace).unwrap();
    assert!(report.sections_kept.is_empty());
}

#[test]
fn a_replace_from_a_counted_file_empties_a_section_it_has_nothing_for() {
    // The counts say the file had no playlists and no hearts: a replace takes it at its word.
    let mut source = device(vec![track("a", "Song A", "Artist", "Album", 200_000)]);
    source.record(event("a", 100));
    let text = source.export();
    let (mut d, _) = busy_device();
    let report = restore_file(&mut d, text.as_bytes(), RestoreMode::Replace).unwrap();
    assert!(report.sections_kept.is_empty());
    assert!(d.all_playlists().is_empty());
    assert!(d.hearts().is_empty());
    // The same file without its counts keeps them.
    let (mut d, _) = busy_device();
    let report = restore_file(&mut d, countless(&text).as_bytes(), RestoreMode::Replace).unwrap();
    assert!(report.sections_kept.contains(&Section::Playlists));
    assert_eq!(1, d.all_playlists().len());
    assert_eq!(vec!["b", "a"], d.hearts());
    // Only the sections chosen are kept or told of.
    let (mut d, _) = busy_device();
    let sections = Sections {
        favorites: false,
        ..Sections::default()
    };
    let snapshot = codec::decode(&countless(&text)).unwrap();
    let report = d
        .restore(&snapshot, RestoreMode::Replace, sections)
        .unwrap();
    assert!(!report.sections_kept.contains(&Section::Favorites));
    assert!(report.sections_kept.contains(&Section::Playlists));
}

#[test]
fn a_merge_from_a_countless_file_is_as_before() {
    let (_, text) = busy_device();
    let cut = cut_after_last(&countless(&text), &["H"]);
    let (mut d, _) = busy_device();
    let before_searches = d.searches().recent(usize::MAX).unwrap();
    let report = restore_file(&mut d, cut.as_bytes(), RestoreMode::Merge).unwrap();
    assert!(report.sections_kept.is_empty());
    assert_eq!(8, report.completed_sections.len());
    assert_eq!(before_searches, d.searches().recent(usize::MAX).unwrap());
    assert_eq!(vec!["b", "a"], d.hearts());
    assert_eq!(1, d.all_playlists().len());
}

/// `text` up to the end of its first line that starts with `tag`, as a copy cut there: inside
/// that kind's records when more of them follow.
fn cut_after_first(text: &str, tag: &str) -> String {
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        out.push_str(line);
        if line.starts_with(&format!("{tag}\t")) {
            return out;
        }
    }
    panic!("no {tag} record");
}

fn abc() -> Vec<lj_library::TrackDescriptor> {
    vec![
        track("a", "Song A", "Artist", "Album", 200_000),
        track("b", "Song B", "Artist", "Album", 240_000),
        track("c", "Song C", "Artist", "Album", 180_000),
    ]
}

/// A backup with two playlists, three listens and two hearts, and the text of it.
fn source_text() -> String {
    let mut source = device(abc());
    source.replace_playlists(&[
        playlist("p1", "One", &["a"], &["a"]),
        playlist("p2", "Two", &["b"], &["b"]),
    ]);
    source.record(event("a", 100));
    source.record(event("b", 200));
    source.record(event("a", 300));
    source.set_hearts(&["b", "a"]);
    source.export()
}

/// A device with its own playlist, listen and heart, none of them the backup's.
fn own_device() -> Device {
    let d = device(abc());
    d.replace_playlists(&[playlist("q", "Own", &["c"], &["c"])]);
    d.record(event("c", 999));
    d.set_hearts(&["c"]);
    d
}

fn playlist_ids(d: &Device) -> Vec<String> {
    let mut ids: Vec<String> = d.all_playlists().into_iter().map(|p| p.id).collect();
    ids.sort();
    ids
}

fn starts(d: &Device) -> Vec<i64> {
    d.events().iter().map(|e| e.started_at_ms).collect()
}

#[test]
fn a_replace_from_a_countless_file_cut_inside_the_listens_merges_them() {
    let cut = cut_after_first(&countless(&source_text()), "H");
    let snapshot = codec::decode(&cut).unwrap();
    assert_eq!(
        1,
        snapshot.listening_history.len(),
        "a shorter backup, as it reads"
    );
    let mut d = own_device();
    let report = restore_file(&mut d, cut.as_bytes(), RestoreMode::Replace).unwrap();
    assert_eq!(vec![Section::ListeningHistory], report.sections_merged);
    assert!(report
        .completed_sections
        .contains(&Section::ListeningHistory));
    // The device's listen beyond what the file holds is kept, beside the file's.
    assert_eq!(vec![100, 999], starts(&d));
    // The playlists before the cut are whole: replaced as asked.
    assert_eq!(vec!["p1", "p2"], playlist_ids(&d));
    // The hearts after it are not in the file: kept, as before.
    assert!(report.sections_kept.contains(&Section::Favorites));
    assert_eq!(vec!["c"], d.hearts());
}

#[test]
fn a_replace_from_a_countless_file_cut_inside_the_hearts_merges_them() {
    let cut = cut_after_first(&countless(&source_text()), "F");
    let mut d = own_device();
    let report = restore_file(&mut d, cut.as_bytes(), RestoreMode::Replace).unwrap();
    assert_eq!(vec![Section::Favorites], report.sections_merged);
    assert_eq!(vec!["c", "b"], d.hearts());
    // The listens and the playlists come before the hearts: whole, and replaced.
    assert_eq!(vec![100, 200, 300], starts(&d));
    assert_eq!(vec!["p1", "p2"], playlist_ids(&d));
}

#[test]
fn a_replace_from_a_countless_file_cut_inside_the_playlists_merges_them() {
    let cut = cut_after_first(&countless(&source_text()), "P");
    let mut d = own_device();
    let report = restore_file(&mut d, cut.as_bytes(), RestoreMode::Replace).unwrap();
    assert_eq!(vec![Section::Playlists], report.sections_merged);
    assert_eq!(vec!["p1", "q"], playlist_ids(&d));
    assert!(report.sections_kept.contains(&Section::ListeningHistory));
    assert_eq!(vec![999], starts(&d));
    assert_eq!(vec!["c"], d.hearts());
}

#[test]
fn a_replace_from_a_counted_file_replaces_every_section_exactly() {
    let text = source_text();
    let mut d = own_device();
    let report = restore_file(&mut d, text.as_bytes(), RestoreMode::Replace).unwrap();
    assert!(report.sections_merged.is_empty());
    assert!(report.sections_kept.is_empty());
    assert_eq!(vec!["p1", "p2"], playlist_ids(&d));
    assert_eq!(vec![100, 200, 300], starts(&d));
    assert_eq!(vec!["b", "a"], d.hearts());
    // A whole countless file merges only the section it ends in; one the device holds nothing
    // in is the replace, and is not told of.
    let mut empty = device(abc());
    let report = restore_file(
        &mut empty,
        countless(&text).as_bytes(),
        RestoreMode::Replace,
    )
    .unwrap();
    assert!(report.sections_merged.is_empty());
    assert_eq!(vec!["b", "a"], empty.hearts());
}
