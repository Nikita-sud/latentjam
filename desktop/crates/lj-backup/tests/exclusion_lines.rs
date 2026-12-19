// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// The lines of `smart_exclusions.txt` this build reads as no exclusion (a later build's, a damaged
// one) are carried in a backup made here, and a restore puts them back, once, beside the lines the
// device keeps of its own.

mod common;

use std::fs;

use common::*;
use lj_backup::codec;
use lj_backup::RestoreMode;
use lj_history::files::names;

const MODES: [RestoreMode; 2] = [RestoreMode::Merge, RestoreMode::Replace];

/// A line of `smart_exclusions.txt` with a tag of a later build: no exclusion here.
const LATER_EXCLUSION: &str = "G:526f636b";
/// A damaged one: bad hex.
const DAMAGED_EXCLUSION: &str = "T:zz";

fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

fn exclusions_file_of(device: &Device) -> String {
    fs::read_to_string(device.path().join(names::SMART_EXCLUSIONS)).unwrap_or_default()
}

fn count(text: &str, line: &str) -> usize {
    text.lines().filter(|l| *l == line).count()
}

#[test]
fn a_backup_carries_the_smart_exclusion_lines_this_build_cannot_read() {
    let mut source = device(vec![titled("a", "A")]);
    source.exclusions().exclude_track(&hid("a")).unwrap();
    let own = exclusions_file_of(&source);
    fs::write(
        source.path().join(names::SMART_EXCLUSIONS),
        format!("{own}\n{LATER_EXCLUSION}\n\n{DAMAGED_EXCLUSION}"),
    )
    .unwrap();
    let text = source.export();
    let snapshot = codec::decode(&text).unwrap();
    assert_eq!(
        vec![LATER_EXCLUSION, DAMAGED_EXCLUSION],
        snapshot.kept_exclusion_lines,
        "in file order, the empty line aside"
    );
    assert!(snapshot.complete, "the counts still match");
    // An export of the same data reads back the same: the kept lines round-trip.
    assert_eq!(
        snapshot.kept_exclusion_lines,
        codec::decode(&codec::encode(&snapshot).unwrap())
            .unwrap()
            .kept_exclusion_lines
    );

    // A device that keeps none writes no new key.
    let mut plain = device(vec![titled("a", "A")]);
    plain.exclusions().exclude_track(&hid("a")).unwrap();
    assert!(!plain.export().contains(&hex("exclusions_kept")));
}

#[test]
fn a_restore_brings_the_backups_unread_exclusion_lines_and_keeps_the_devices_own() {
    let mut source = device(vec![titled("a", "A")]);
    source.exclusions().exclude_track(&hid("a")).unwrap();
    let own = exclusions_file_of(&source);
    fs::write(
        source.path().join(names::SMART_EXCLUSIONS),
        format!("{own}\n{LATER_EXCLUSION}"),
    )
    .unwrap();
    let backup = source.export();

    for mode in MODES {
        // Into a device with none.
        let mut empty = device(vec![titled("a", "A")]);
        empty.import(&backup, mode);
        let text = exclusions_file_of(&empty);
        assert_eq!(1, count(&text, LATER_EXCLUSION), "{mode:?}\n{text}");
        assert!(empty
            .exclusions()
            .load()
            .unwrap()
            .track_ids
            .contains(&hid("a")));
        // Restored again: still once.
        empty.import(&backup, mode);
        let text = exclusions_file_of(&empty);
        assert_eq!(1, count(&text, LATER_EXCLUSION), "{mode:?}\n{text}");

        // Into a device with an unread line of its own: both stay.
        let mut used = device(vec![titled("a", "A")]);
        fs::write(used.path().join(names::SMART_EXCLUSIONS), DAMAGED_EXCLUSION).unwrap();
        used.import(&backup, mode);
        let text = exclusions_file_of(&used);
        assert_eq!(1, count(&text, DAMAGED_EXCLUSION), "{mode:?}\n{text}");
        assert_eq!(1, count(&text, LATER_EXCLUSION), "{mode:?}\n{text}");
    }
}
