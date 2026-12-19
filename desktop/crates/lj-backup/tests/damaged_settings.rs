// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A `backup_settings.txt` this build cannot read (damaged, or a later build's) is read as the
//! phone's defaults; a restore of the settings writes the file from what it read, so the file is
//! kept aside first and never written over.

mod common;

use std::fs;

use common::*;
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
    // Another data file is damaged: the restore is refused before anything is planned.
    fs::write(d.path().join("hidden_tracks.txt"), [0xFF, 0xFE, 0x00, 0xC3]).unwrap();
    let before = d.files();
    assert!(d
        .import_sections(&text, RestoreMode::Merge, Sections::default())
        .is_err());
    assert_eq!(before, d.files());
}
