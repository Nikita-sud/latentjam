// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Files that are not a good backup, and round trips through real files. Every refused restore
//! must leave the data folder byte for byte as it was.

mod common;

use std::fs;

use common::*;
use lj_backup::codec;
use lj_backup::settings::*;
use lj_backup::{
    read_backup, restore_from_path, restore_outcome, suggested_file_name, BackupError,
    RestoreMessage, RestoreMode, Sections,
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
    d.searches().record("Виктор Цой").unwrap();
    d.hide("b");
    d.exclusions().exclude_track(&hid("a")).unwrap();
    d.exclusions().exclude_artist("Various Artists").unwrap();
    d.set_hearts(&["b", "a"]);
    d.remember_verdict(&["a", "b"]);
    let text = d.export();
    (d, text)
}

/// Restores the file `bytes` into a busy device in both modes and checks nothing changed.
fn refused(bytes: &[u8]) -> BackupError {
    let (mut d, _) = busy_device();
    let file = TempDir::new("hostile-file");
    let path = file.path().join("backup.ljbackup");
    fs::write(&path, bytes).unwrap();
    let before = d.files();
    let desktop_before = d.desktop.clone();
    let mut last = None;
    for mode in [RestoreMode::Merge, RestoreMode::Replace] {
        let result = restore_from_path(
            &path,
            d.dir.path(),
            &mut d.library,
            &d.desktop,
            mode,
            &Sections::default(),
        );
        let outcome = restore_outcome(&result);
        assert!(!outcome.reload_app);
        let error = result.expect_err("a hostile file was restored");
        assert_eq!(before, d.files(), "{mode:?}: {error}");
        assert_eq!(desktop_before, d.desktop);
        last = Some(error);
    }
    last.unwrap()
}

/// Refused as no backup, or as one cut short (its record counts say so).
fn is_format(error: &BackupError) -> bool {
    matches!(error, BackupError::Format(_) | BackupError::CutShort(_))
}

#[test]
fn a_truncated_backup_is_refused_whole_at_every_cut() {
    let (_, text) = busy_device();
    let bytes = text.as_bytes();
    // Cut inside the header, inside a record, at a record's end (the history record gone) and
    // inside a multi-byte character: none of them may restore half a file.
    let record_end = text.find("\nH\t").unwrap();
    let cyrillic = text.find("d092").unwrap();
    for cut in [5, 30, record_end + 3, bytes.len() - 3, cyrillic + 1] {
        let error = refused(&bytes[..cut]);
        assert!(is_format(&error), "cut at {cut}: {error}");
    }
    // A cut at a record boundary that drops whole trailing records reads as a smaller backup;
    // records referring to what was cut away must still fail.
    let no_tracks: String = text
        .lines()
        .filter(|l| !l.starts_with("T\t"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(is_format(&refused(no_tracks.as_bytes())));
}

#[test]
fn an_oversized_document_is_refused_before_it_is_read() {
    let (mut d, _) = busy_device();
    let file = TempDir::new("hostile-big");
    let path = file.path().join("big.ljbackup");
    let handle = fs::File::create(&path).unwrap();
    // One field without an end, longer than any may be.
    handle.set_len(16 * 1024 * 1024).unwrap();
    drop(handle);
    let before = d.files();
    let result = restore_from_path(
        &path,
        d.dir.path(),
        &mut d.library,
        &d.desktop,
        RestoreMode::Replace,
        &Sections::default(),
    );
    match result {
        Err(BackupError::Format(e)) => assert!(e.0.contains("exceeds the supported size"), "{e}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(before, d.files());
}

#[test]
fn a_backup_from_a_newer_version_is_refused() {
    let (_, text) = busy_device();
    let newer = text.replacen(
        "LATENTJAM-LOCAL-BACKUP\t12",
        "LATENTJAM-LOCAL-BACKUP\t13",
        1,
    );
    match refused(newer.as_bytes()) {
        BackupError::Format(e) => assert_eq!("Unsupported backup version: 13", e.0),
        other => panic!("{other:?}"),
    }
    for version in ["0", "-1", "99999999999999999999", "12.0", " 12"] {
        let odd = text.replacen("BACKUP\t12\n", &format!("BACKUP\t{version}\n"), 1);
        assert!(is_format(&refused(odd.as_bytes())), "{version}");
    }
}

#[test]
fn documents_that_are_no_backup_are_refused() {
    let (_, text) = busy_device();
    let utf16: Vec<u8> = [0xFF, 0xFE]
        .into_iter()
        .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    for (what, bytes) in [
        ("empty", Vec::new()),
        ("binary", (0..=255u8).cycle().take(4096).collect()),
        ("another app", b"LATENTJAM-PLAYLIST\t1\n".to_vec()),
        (
            "a header alone, no settings",
            b"LATENTJAM-LOCAL-BACKUP\t12\n".to_vec(),
        ),
        ("invalid UTF-8 inside", {
            let mut b = text.clone().into_bytes();
            let at = b.len() / 2;
            b[at] = 0xFF;
            b
        }),
        (
            "an unknown record",
            format!("{text}Z\tsomething\n").into_bytes(),
        ),
        (
            "a NUL in the header",
            text.replacen("BACKUP", "BACK\0UP", 1).into_bytes(),
        ),
    ] {
        assert!(is_format(&refused(&bytes)), "{what}");
    }
    // A UTF-16 file with its byte order mark is read as the phone reads one.
    let (mut d, _) = busy_device();
    let file = TempDir::new("utf16");
    let path = file.path().join("b.ljbackup");
    fs::write(&path, &utf16).unwrap();
    assert_eq!(codec::decode(&text).unwrap(), read_backup(&path).unwrap());
    restore_from_path(
        &path,
        d.dir.path(),
        &mut d.library,
        &d.desktop,
        RestoreMode::Merge,
        &Sections::default(),
    )
    .unwrap();
}

#[test]
fn a_utf8_byte_order_mark_is_refused_as_the_phone_refuses_it() {
    // The phone's readImportedText keeps a UTF-8 BOM in the text, so its codec sees no header.
    // The desktop reads the same bytes the same way, so both apps agree on every file.
    let (_, text) = busy_device();
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(text.as_bytes());
    match refused(&bytes) {
        BackupError::Format(e) => assert_eq!("Not a LatentJam local backup", e.0),
        other => panic!("{other:?}"),
    }
}

#[test]
fn line_endings_from_another_system_still_restore() {
    let (_, text) = busy_device();
    assert_eq!(
        codec::decode(&text).unwrap(),
        codec::decode(&text.replace('\n', "\r\n")).unwrap()
    );
    // A bare CR ends no record on the phone (LocalBackup.kt:1045 strips one before a LF only).
    assert!(codec::decode(&text.replace('\n', "\r")).is_err());
}

#[test]
fn an_unreadable_data_file_fails_the_restore_and_changes_nothing() {
    // The data folder itself is damaged: the hidden-tracks file cannot be read.
    let (mut d, text) = busy_device();
    let hidden = d.path().join("hidden_tracks.txt");
    let _ = fs::remove_file(&hidden);
    let before = d.files();
    for mode in [RestoreMode::Merge, RestoreMode::Replace] {
        fs::create_dir(&hidden).unwrap();
        let result = d.import_sections(&text, mode, Sections::default());
        assert!(result.is_err(), "{mode:?}");
        fs::remove_dir(&hidden).unwrap();
        assert_eq!(before, d.files(), "{mode:?}");
    }
}

#[test]
fn an_export_reads_back_to_the_same_text() {
    let (mut d, text) = busy_device();
    let snapshot = codec::decode(&text).unwrap();
    assert_eq!(text, codec::encode(&snapshot).unwrap());
    // A replace of its own backup leaves the device's data as it was, and the next backup equal.
    let before = d.files();
    d.import(&text, RestoreMode::Replace);
    let mut after = d.files();
    // The restore keeps the phone settings it has no switch for beside the data.
    after.remove(lj_backup::BACKUP_SETTINGS_FILE);
    // And the settings it left for the window to take.
    after.remove(lj_backup::PENDING_SETTINGS_FILE);
    assert_eq!(before, after);
    let again = d.export();
    let mut first = codec::decode(&text).unwrap();
    first.created_at_ms = 0;
    let mut second = codec::decode(&again).unwrap();
    second.created_at_ms = 0;
    assert_eq!(first, second);
}

#[test]
fn a_phone_backup_restored_here_gives_the_phone_back_everything_it_had() {
    // A phone with every setting the desktop has no switch for away from its default.
    let mut phone = empty_snapshot();
    let s = &mut phone.settings;
    s.start_page = StartPage::Statistics;
    s.page_layout = PageLayout::default().with_page_enabled(StartPage::Statistics, true);
    s.track_color_mode = TrackColorMode::Custom;
    s.include_novelty_mixes = true;
    s.normalize_volume = true;
    s.artist_album_sort = SortChoice::new(
        lj_library::AlbumSort::Year,
        lj_library::SongSortDirection::Ascending,
    );
    s.group_sort_orders = GroupSortOrders {
        artists: lj_library::SongSortDirection::Descending,
        ..GroupSortOrders::default()
    };
    s.appearance = Appearance {
        pure_black: true,
        album_columns: 3,
        ..Appearance::default()
    };
    s.page_header_style = PageHeaderStyle::Tabs;
    s.smart_enabled = Some(false);
    s.learn_from_habits = Some(false);
    s.adaptive_crossfade = Some(true);
    s.album_folders = Some(["external_primary:Music/Live".to_string()].into());
    s.output_levels = Some("757362:-600".into());
    s.custom_equalizer_presets = Some(vec![lj_backup::eq_presets::CustomEqualizerPreset::new(
        "IEM",
        vec![100; 10],
        0,
    )]);
    let text = codec::encode(&phone).unwrap();

    let mut desktop = device(Vec::new());
    desktop.import(&text, RestoreMode::Replace);
    let mut back = codec::decode(&desktop.export()).unwrap();
    // The desktop's own word, which the phone does not write.
    assert_eq!(
        back.settings.playlist_orders.take(),
        Some(Default::default())
    );
    assert_eq!(phone.settings, back.settings);
}

#[test]
fn export_and_restore_go_through_real_files() {
    let (mut source, _) = busy_device();
    let out = TempDir::new("export");
    let path = out.path().join(suggested_file_name(1_700_000_000_000));
    assert!(path.ends_with("latentjam-backup-1700000000000.ljbackup"));
    let report = lj_backup::export_to_path(
        source.dir.path(),
        &mut source.library,
        &source.desktop,
        5,
        &path,
    )
    .unwrap();
    assert_eq!(2, report.tracks);
    assert_eq!(1, report.playlists);
    assert_eq!(1, report.listening_events);
    assert_eq!(fs::metadata(&path).unwrap().len() as usize, report.bytes);

    let mut target = device(vec![
        track("x", "Song A", "Artist", "Album", 200_000),
        track("y", "Song B", "Artist", "Album", 240_000),
    ]);
    let restored = restore_from_path(
        &path,
        target.dir.path(),
        &mut target.library,
        &target.desktop,
        RestoreMode::Replace,
        &Sections::default(),
    );
    let outcome = restore_outcome(&restored);
    assert!(outcome.reload_app);
    assert_eq!(RestoreMessage::Restored, outcome.message);
    assert_eq!(ids(&["x", "y"]), target.all_playlists()[0].track_ids);
    assert_eq!(ids(&["y", "x"]), target.hearts());
    assert_eq!(
        vec![vec!["x".to_string(), "y".to_string()]],
        target.verdicts()
    );
}
