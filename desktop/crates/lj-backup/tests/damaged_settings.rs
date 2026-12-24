// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A `backup_settings.txt` this build cannot read (damaged, or a later build's) is read as the
//! phone's defaults; a restore of the settings writes the file from what it read, so the file is
//! kept aside first and never written over.

mod common;

use std::fs;

use common::*;
use lj_backup::codec::Snapshot;
use lj_backup::engine;
use lj_backup::settings::BackupSettings;
use lj_backup::{RestoreMode, Sections, BACKUP_SETTINGS_FILE};

const DAMAGED: &[u8] = b"LatentJam backup v99\nnot settings this build reads\n";

#[test]
fn a_settings_restore_keeps_an_unreadable_settings_file_aside() {
    for mode in [RestoreMode::Merge, RestoreMode::Replace] {
        let mut d = device(vec![track("a", "Song A", "Artist", "Album", 200_000)]);
        let text = d.export();
        let path = d.path().join(BACKUP_SETTINGS_FILE);
        fs::write(&path, DAMAGED).unwrap();
        let report = d.import(&text, mode);
        assert!(report.settings.is_some(), "{mode:?}");
        // What the file held is beside it, byte for byte.
        let bad = d.path().join(format!("{BACKUP_SETTINGS_FILE}.bad"));
        assert_eq!(fs::read(&bad).unwrap(), DAMAGED, "{mode:?}");
        // And the file in its place is one this build reads.
        let written = fs::read_to_string(&path).unwrap();
        assert!(lj_backup::engine::settings_file_readable(
            written.as_bytes()
        ));
        // A second restore keeps the readable file where it is, and the first copy aside.
        d.import(&text, mode);
        assert_eq!(fs::read(&bad).unwrap(), DAMAGED);
        assert!(!d
            .path()
            .join(format!("{BACKUP_SETTINGS_FILE}.bad.2"))
            .exists());
    }
}

#[test]
fn a_restore_without_the_settings_leaves_an_unreadable_settings_file_as_it_is() {
    let mut d = device(vec![track("a", "Song A", "Artist", "Album", 200_000)]);
    d.replace_playlists(&[playlist("p", "Mix", &["a"], &["a"])]);
    let text = d.export();
    let path = d.path().join(BACKUP_SETTINGS_FILE);
    fs::write(&path, DAMAGED).unwrap();
    let sections = Sections {
        playlists: true,
        ..no_sections()
    };
    d.import_sections(&text, RestoreMode::Merge, sections)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), DAMAGED);
    assert!(!d
        .path()
        .join(format!("{BACKUP_SETTINGS_FILE}.bad"))
        .exists());
}

#[test]
fn a_refused_restore_moves_nothing_aside() {
    let mut d = device(vec![track("a", "Song A", "Artist", "Album", 200_000)]);
    let text = d.export();
    fs::write(d.path().join(BACKUP_SETTINGS_FILE), DAMAGED).unwrap();
    let before = d.files();
    // Another data file cannot be read: the restore is refused before anything is planned.
    let unreadable = d.path().join("hidden_tracks.txt");
    fs::create_dir(&unreadable).unwrap();
    assert!(d
        .import_sections(&text, RestoreMode::Merge, Sections::default())
        .is_err());
    fs::remove_dir(&unreadable).unwrap();
    assert_eq!(before, d.files());
}

#[test]
fn an_export_keeps_an_unreadable_settings_file_aside_and_says_so() {
    let mut d = device(vec![titled("a", "A")]);
    let path = d.path().join(BACKUP_SETTINGS_FILE);
    fs::write(&path, DAMAGED).unwrap();
    let target = d.path().join("out.ljbackup");
    let report =
        lj_backup::export_to_path(d.dir.path(), &mut d.library, &d.desktop, 5, &target).unwrap();
    let bad = d.path().join(format!("{BACKUP_SETTINGS_FILE}.bad"));
    assert_eq!(Some(bad.clone()), report.settings_kept_aside);
    assert_eq!(fs::read(&bad).unwrap(), DAMAGED, "byte for byte");
    assert!(!path.exists());
    // The backup carries what a desktop that holds no phone settings carries.
    let snapshot: Snapshot = lj_backup::read_backup(&target).unwrap();
    assert_eq!(
        engine::with_desktop(BackupSettings::phone_defaults(), &d.desktop),
        snapshot.settings
    );

    // The next export has nothing to keep aside, and moves nothing more.
    let report =
        lj_backup::export_to_path(d.dir.path(), &mut d.library, &d.desktop, 6, &target).unwrap();
    assert_eq!(None, report.settings_kept_aside);
    assert_eq!(fs::read(&bad).unwrap(), DAMAGED);
    assert!(!d
        .path()
        .join(format!("{BACKUP_SETTINGS_FILE}.bad.2"))
        .exists());
}

#[test]
fn an_export_leaves_a_readable_settings_file_where_it_is() {
    let mut d = device(vec![titled("a", "A")]);
    let mut settings = BackupSettings::phone_defaults();
    settings.page_header_style = lj_backup::settings::PageHeaderStyle::Pills;
    d.set_phone_settings(&settings);
    let before = d.files();
    let exported =
        lj_backup::export_text(d.dir.path(), &mut d.library, &d.desktop, d.now_ms + 1).unwrap();
    assert_eq!(None, exported.settings_kept_aside);
    assert_eq!(before, d.files());
    assert_eq!(
        lj_backup::settings::PageHeaderStyle::Pills,
        exported.snapshot.settings.page_header_style
    );
}

/// One damaged list of searches or hidden tracks stops neither an export nor a restore of
/// everything else.
#[test]
fn damaged_searches_and_hidden_tracks_do_not_stop_a_backup_or_a_restore() {
    for searches in [
        &b"LATENTJAM-RECENT-SEARCHES\t1\nnot-hex\n"[..],
        b"LATENTJAM-RECENT-SEARCHES\t2\nx\n",
    ] {
        let mut d = device(vec![track("a", "Song A", "Artist", "Album", 200_000)]);
        d.set_hearts(&["a"]);
        let good = d.export();
        let file = |name: &str| d.path().join(name);
        fs::write(file(lj_history::files::names::RECENT_SEARCHES), searches).unwrap();
        fs::write(
            file(lj_library::hidden_tracks::HIDDEN_TRACKS_FILE_NAME),
            b"a\n\xff\xfe",
        )
        .unwrap();
        d.export();
        d.set_hearts(&[]);
        d.import(&good, RestoreMode::Merge);
        assert_eq!(d.hearts(), ["a"]);
        assert!(d.hidden_ids().contains("a"));
    }
}
