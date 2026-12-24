// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// A backup made here carries when each heart was given (`favorite_times.txt`), the file's lines
// this build cannot read with them, in a key of the "K" list the phone skips; a restore puts
// them back on the tracks the hearts land on, once.

mod common;

use std::fs;

use common::*;
use lj_backup::codec;
use lj_backup::RestoreMode;
use lj_history::favorite_times::FavoriteTimes;
use lj_history::files::{names, LinesFile};

/// The hex the history gives an id in a heart time line.
fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

fn line(id: &str, at: i64) -> String {
    format!("ft1|{}|{at}", hex(id))
}

/// A heart time line whose id is no hex: kept unread.
const DAMAGED: &str = "ft1|zz|5";
/// A later format's line.
const LATER: &str = "ft9|future|1";

fn set_times(device: &Device, lines: &[String]) {
    fs::write(device.path().join(names::FAVORITE_TIMES), lines.join("\n")).unwrap();
}

fn times_file(device: &Device) -> Vec<String> {
    fs::read_to_string(device.path().join(names::FAVORITE_TIMES))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn times(device: &Device) -> Vec<(String, i64)> {
    FavoriteTimes::new(LinesFile::new(device.path().join(names::FAVORITE_TIMES)))
        .all()
        .iter()
        .map(|(id, at)| (id.as_str().to_owned(), *at))
        .collect()
}

fn tracks() -> Vec<lj_library::TrackDescriptor> {
    vec![
        track("a", "Song A", "Artist", "Album", 120_000),
        track("b", "Song B", "Artist", "Album", 121_000),
        track("c", "Song C", "Artist", "Album", 122_000),
        track("d", "Song D", "Artist", "Album", 123_000),
    ]
}

/// Hearts "c" then "a" (newest first), with times, a time of "b" which is no heart now, and two
/// lines this build does not read.
fn source() -> Device {
    let source = device(tracks());
    source.set_hearts(&["c", "a"]);
    set_times(
        &source,
        &[
            line("a", 100),
            line("b", 200),
            DAMAGED.to_owned(),
            line("c", 300),
            LATER.to_owned(),
        ],
    );
    source
}

/// The decoded text of a document's "K" field.
fn look_of(text: &str) -> String {
    let field = text
        .lines()
        .find_map(|l| l.strip_prefix("K\t"))
        .unwrap()
        .split('\t')
        .next()
        .unwrap();
    let bytes: Vec<u8> = (1..field.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&field[i..i + 2], 16).unwrap())
        .collect();
    String::from_utf8(bytes).unwrap()
}

#[test]
fn a_backup_carries_the_heart_times_by_the_hearts_place_and_the_unread_lines_as_they_are() {
    let mut source = source();
    let text = source.export();
    let snapshot = codec::decode(&text).unwrap();
    assert_eq!(refs(&["c", "a"]), snapshot.favorite_track_reference_ids);
    // The current hearts' times in the order they were recorded; "b" is no heart.
    assert_eq!(
        Some(vec![("a".to_owned(), 100), ("c".to_owned(), 300)]),
        snapshot.heart_times
    );
    assert_eq!(vec![DAMAGED, LATER], snapshot.kept_heart_time_lines);
    // In the "K" list after every key the phone reads: digits, colons and commas, then hex.
    let look = look_of(&text);
    assert!(look.contains(";heart_times=1:100,0:300;"), "{look}");
    assert!(
        look.ends_with(&format!(
            ";heart_times_kept={},{}",
            hex(DAMAGED),
            hex(LATER)
        )),
        "{look}"
    );
    // A device with no times says so: the key is there, empty.
    let mut plain = device(tracks());
    plain.set_hearts(&["a"]);
    let plain = codec::decode(&plain.export()).unwrap();
    assert_eq!(Some(Vec::new()), plain.heart_times);
    assert!(plain.kept_heart_time_lines.is_empty());
}

#[test]
fn heart_times_come_back_into_an_empty_home_in_both_modes() {
    let mut source = source();
    let backup = source.export();
    for mode in [RestoreMode::Merge, RestoreMode::Replace] {
        let mut home = device(tracks());
        home.import(&backup, mode);
        assert_eq!(vec!["c", "a"], home.hearts(), "{mode:?}");
        assert_eq!(
            vec![
                line("a", 100),
                line("c", 300),
                DAMAGED.to_owned(),
                LATER.to_owned()
            ],
            times_file(&home),
            "{mode:?}"
        );
        // A backup of the restored home carries the same again.
        let again = codec::decode(&home.export()).unwrap();
        assert_eq!(
            Some(vec![("a".to_owned(), 100), ("c".to_owned(), 300)]),
            again.heart_times
        );
        assert_eq!(vec![DAMAGED, LATER], again.kept_heart_time_lines);
    }
}

#[test]
fn a_heart_time_lands_on_the_track_its_heart_lands_on() {
    let mut source = source();
    let backup = source.export();
    // Here "a" is "x": the same tags, another id; "c" is not here at all.
    let mut home = device(vec![track("x", "Song A", "Artist", "Album", 120_000)]);
    home.import(&backup, RestoreMode::Merge);
    assert_eq!(vec!["x"], home.hearts());
    assert_eq!(vec![("x".to_owned(), 100)], times(&home));
}

#[test]
fn a_merge_keeps_the_earlier_time_of_a_heart_both_have_and_changes_nothing_the_second_time() {
    let mut source = source();
    let backup = source.export();
    let mut home = device(tracks());
    home.set_hearts(&["d", "c", "a"]);
    set_times(
        &home,
        &[
            // Later than the backup's 100: the backup's is when "a" was first hearted.
            line("a", 150),
            // Earlier than the backup's 300: stays.
            line("c", 10),
            line("d", 70),
            "own|line".to_owned(),
            LATER.to_owned(),
        ],
    );
    home.import(&backup, RestoreMode::Merge);
    let first = times_file(&home);
    assert_eq!(
        vec![
            line("a", 100),
            line("c", 10),
            line("d", 70),
            "own|line".to_owned(),
            LATER.to_owned(),
            DAMAGED.to_owned(),
        ],
        first
    );
    home.import(&backup, RestoreMode::Merge);
    assert_eq!(first, times_file(&home), "no line twice");

    // A heart only the backup has gets the backup's time, after the device's.
    let mut other = device(tracks());
    other.set_hearts(&["d"]);
    set_times(&other, &[line("d", 70)]);
    other.import(&backup, RestoreMode::Merge);
    assert_eq!(
        vec![
            ("d".to_owned(), 70),
            ("a".to_owned(), 100),
            ("c".to_owned(), 300)
        ],
        times(&other)
    );
}

#[test]
fn a_replace_takes_the_backups_times_and_keeps_the_devices_when_the_backup_does_not_say() {
    let mut source = source();
    let backup = source.export();
    let home_times = [line("a", 150), line("d", 70), "own|line".to_owned()];
    let mut home = device(tracks());
    home.set_hearts(&["d", "a"]);
    set_times(&home, &home_times);
    home.import(&backup, RestoreMode::Replace);
    assert_eq!(vec!["c", "a"], home.hearts());
    assert_eq!(
        vec![
            line("a", 100),
            line("c", 300),
            "own|line".to_owned(),
            DAMAGED.to_owned(),
            LATER.to_owned(),
        ],
        times_file(&home)
    );

    // A phone's backup carries no times: the device's times of the hearts that stay are kept.
    let mut phone = codec::decode(&backup).unwrap();
    phone.heart_times = None;
    phone.kept_heart_time_lines.clear();
    let phone = codec::encode(&phone).unwrap();
    assert!(!look_of(&phone).contains("heart_times"));
    let mut home = device(tracks());
    home.set_hearts(&["d", "a"]);
    set_times(&home, &home_times);
    home.import(&phone, RestoreMode::Replace);
    assert_eq!(vec!["c", "a"], home.hearts());
    assert_eq!(
        vec![line("a", 150), "own|line".to_owned()],
        times_file(&home)
    );
}

#[test]
fn a_restore_without_the_favourites_leaves_the_times_alone() {
    let mut source = source();
    let backup = source.export();
    let mut home = device(tracks());
    home.set_hearts(&["d"]);
    set_times(&home, &[line("d", 70)]);
    let mut sections = no_sections();
    sections.playlists = true;
    home.import_sections(&backup, RestoreMode::Replace, sections)
        .unwrap();
    assert_eq!(vec![line("d", 70)], times_file(&home));
}

#[test]
fn damaged_heart_times_and_heart_times_in_an_older_version_are_refused() {
    let mut source = source();
    let text = source.export();
    let look = look_of(&text);
    let with = |value: &str| -> String {
        let look = look.replace(";heart_times=1:100,0:300", &format!(";heart_times={value}"));
        text.lines()
            .map(|l| match l.strip_prefix("K\t") {
                Some(rest) => {
                    let style = rest.split('\t').nth(1).unwrap();
                    format!("K\ts{}\t{style}\n", hex(&look))
                }
                None => format!("{l}\n"),
            })
            .collect()
    };
    assert!(codec::decode(&with("0:5")).is_ok());
    assert!(codec::decode(&with("")).is_ok());
    assert!(codec::decode(&with("0:-5")).is_ok());
    for bad in [
        "x", "2:1", "0:1,0:2", "01:5", "0:", ":5", "0:1,", "0:5x", "+0:5",
    ] {
        assert!(codec::decode(&with(bad)).is_err(), "{bad}");
    }

    let mut old = empty_snapshot();
    old.format_version = 10;
    old.heart_times = Some(Vec::new());
    assert!(codec::encode(&old).is_err());
    // A time of a track that is no heart is no time a backup can carry.
    let mut stray = empty_snapshot();
    stray.heart_times = Some(vec![("a".to_owned(), 1)]);
    assert!(codec::encode(&stray).is_err());
}
