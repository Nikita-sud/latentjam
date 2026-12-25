// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// A backup made here carries the lines the listening history and the playlist store keep without
// reading them, and the settings of a later phone this build cannot read; a restore puts them
// back, once, beside what the device holds.

mod common;

use std::fs;

use common::*;
use lj_backup::codec::{self, Snapshot};
use lj_backup::settings::{Appearance, BackupSettings};
use lj_backup::RestoreMode;
use lj_history::files::names;
use lj_library::playlist::{PlaylistSerializer, PLAYLISTS_FILE_NAME};

const GARBAGE: &str = "garbage|line";
/// A listen of track "b" in a later format (the home's own, below).
const NEWER: &str = "v7|62|5000|60000|120000|1|0|534d415254|60000|USER_PICK||||1|tail";
/// A listen of track "a" in a later format, with fields this build does not know.
const NEWER_A: &str = "v9|61|8000|60000|120000|0|1|534d415254|59000|USER_PICK||||0|future|more";
/// A torn half of a line, as a crash in the middle of an append leaves it.
const TORN: &str = "v5|61|70";
/// A playlist line of a later store format.
const NEWER_PLAYLIST: &str = "p9|future-playlist|whatever";

fn log_of(device: &Device) -> String {
    fs::read_to_string(device.path().join(names::LISTENING_HISTORY)).unwrap_or_default()
}

fn playlists_file_of(device: &Device) -> String {
    fs::read_to_string(device.path().join(PLAYLISTS_FILE_NAME)).unwrap_or_default()
}

fn count(text: &str, line: &str) -> usize {
    text.lines().filter(|l| *l == line).count()
}

/// The hex the codec gives a field's text.
fn hex(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

/// A device with tracks "a" and "b": one listen of "a" in this build's format, a log line it
/// cannot read, a torn one, a later format's listen of "a", and a playlist store line of a later
/// format after one playlist.
fn source() -> Device {
    let source = device(vec![titled("a", "A"), titled("b", "B")]);
    let recorded = event("a", 9_000).serialize();
    fs::write(
        source.path().join(names::LISTENING_HISTORY),
        format!("{GARBAGE}\n{NEWER_A}\n{recorded}\n{TORN}\n"),
    )
    .unwrap();
    fs::write(
        source.path().join(PLAYLISTS_FILE_NAME),
        format!(
            "{}\n{NEWER_PLAYLIST}",
            PlaylistSerializer::serialize(&playlist("mix", "Mix", &["a"], &["a"]))
        ),
    )
    .unwrap();
    source
}

#[test]
fn a_backup_carries_the_lines_the_stores_keep_unread_as_they_are() {
    let mut source = source();
    let snapshot = codec::decode(&source.export()).unwrap();
    assert_eq!(
        vec![GARBAGE, NEWER_A, TORN],
        snapshot.kept_history_lines,
        "the log's kept lines, in file order"
    );
    assert_eq!(vec![NEWER_PLAYLIST], snapshot.kept_playlist_lines);
    // The later format's listen is an "H" record as well, with its known fields.
    assert_eq!(2, snapshot.listening_history.len());

    // A device whose stores keep nothing unread writes the document as before: no new key.
    let mut plain = device(vec![titled("a", "A")]);
    plain.record(event("a", 1_000));
    let text = plain.export();
    assert!(!text.contains(&hex("history_kept")), "{text}");
    assert!(!text.contains(&hex("playlists_kept")), "{text}");
    let plain = codec::decode(&text).unwrap();
    assert!(plain.kept_history_lines.is_empty());
    assert!(plain.kept_playlist_lines.is_empty());
}

#[test]
fn kept_lines_survive_a_restore_into_an_empty_home_and_merges_into_a_used_one_byte_for_byte() {
    let mut source = source();
    let backup = source.export();
    let recorded_a = event("a", 9_000).serialize();

    for mode in [RestoreMode::Merge, RestoreMode::Replace] {
        let mut empty = device(vec![titled("a", "A"), titled("b", "B")]);
        empty.import(&backup, mode);
        // The unreadable lines first, as the history keeps them; the listens by start.
        let log = log_of(&empty);
        assert_eq!(
            vec![GARBAGE, TORN, NEWER_A, recorded_a.as_str()],
            log.lines().collect::<Vec<_>>(),
            "{mode:?}"
        );
        // The history reads the later format's line as its listen, once.
        assert_eq!(2, empty.events().len(), "{mode:?}");
        let playlists = playlists_file_of(&empty);
        assert_eq!(
            1,
            count(&playlists, NEWER_PLAYLIST),
            "{mode:?}\n{playlists}"
        );
        assert_eq!(
            vec!["mix"],
            empty
                .all_playlists()
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>()
        );
    }

    // A home with kept lines of its own.
    let mut used = device(vec![titled("a", "A"), titled("b", "B")]);
    let own = event("b", 7_000).serialize();
    fs::write(
        used.path().join(names::LISTENING_HISTORY),
        format!("own|garbage\n{NEWER}\n{own}\n"),
    )
    .unwrap();
    fs::write(used.path().join(PLAYLISTS_FILE_NAME), "p9|own-future|x").unwrap();
    used.import(&backup, RestoreMode::Merge);
    let after_first = log_of(&used);
    for line in [
        "own|garbage",
        NEWER,
        own.as_str(),
        GARBAGE,
        NEWER_A,
        TORN,
        recorded_a.as_str(),
    ] {
        assert_eq!(1, count(&after_first, line), "{line} in\n{after_first}");
    }
    assert_eq!(7, after_first.lines().count(), "{after_first}");
    let playlists_first = playlists_file_of(&used);
    assert_eq!(1, count(&playlists_first, "p9|own-future|x"));
    assert_eq!(1, count(&playlists_first, NEWER_PLAYLIST));

    // The same backup merged again changes nothing: no line twice.
    used.import(&backup, RestoreMode::Merge);
    assert_eq!(after_first, log_of(&used));
    assert_eq!(playlists_first, playlists_file_of(&used));

    // A replace keeps the home's unread lines and puts the backup's beside them; the home's own
    // listens are replaced, its later-format one with them.
    used.import(&backup, RestoreMode::Replace);
    let replaced = log_of(&used);
    assert_eq!(
        vec!["own|garbage", GARBAGE, TORN, NEWER_A, recorded_a.as_str()],
        replaced.lines().collect::<Vec<_>>()
    );

    // A backup of the restored home carries the lines again, each once.
    let again = codec::decode(&used.export()).unwrap();
    assert_eq!(
        vec!["own|garbage", GARBAGE, TORN, NEWER_A],
        again.kept_history_lines
    );
}

#[test]
fn a_later_formats_listen_lands_on_the_track_it_matched_and_goes_with_a_listen_left_out() {
    // The backup's "a" is "x" here (the same tags, another id); "b" is not here at all.
    let mut source = device(vec![
        track("a", "Song", "Artist", "Album", 120_000),
        track("b", "Gone", "Nobody", "Nothing", 90_000),
    ]);
    let newer_b = "v9|62|6000|60000|120000|0|0||59000|USER_PICK||||0|future";
    fs::write(
        source.path().join(names::LISTENING_HISTORY),
        format!("{NEWER_A}\n{newer_b}\n"),
    )
    .unwrap();
    let backup = source.export();

    let mut home = device(vec![track("x", "Song", "Artist", "Album", 120_000)]);
    let report = home.import(&backup, RestoreMode::Merge);
    assert_eq!(1, report.unresolved_track_references);
    let expected = NEWER_A.replacen("|61|", &format!("|{}|", hex("x")), 1);
    assert_eq!(
        vec![expected.as_str()],
        log_of(&home).lines().collect::<Vec<_>>()
    );
    assert_eq!("x", home.events()[0].track_id.as_str());

    // Merged again: still the one line.
    home.import(&backup, RestoreMode::Merge);
    assert_eq!(
        vec![expected.as_str()],
        log_of(&home).lines().collect::<Vec<_>>()
    );
}

#[test]
fn a_restore_without_the_history_section_leaves_the_log_alone() {
    let mut source = source();
    let backup = source.export();
    let mut home = device(vec![titled("a", "A")]);
    let own = event("a", 1_000).serialize();
    fs::write(
        home.path().join(names::LISTENING_HISTORY),
        format!("{own}\n"),
    )
    .unwrap();
    let mut sections = no_sections();
    sections.playlists = true;
    home.import_sections(&backup, RestoreMode::Merge, sections)
        .unwrap();
    assert_eq!(format!("{own}\n"), log_of(&home));
    assert_eq!(1, count(&playlists_file_of(&home), NEWER_PLAYLIST));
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

/// `text` with its "K" field's look replaced by `look`.
fn with_look(text: &str, look: &str) -> String {
    text.lines()
        .map(|l| match l.strip_prefix("K\t") {
            Some(rest) => {
                let style = rest.split('\t').nth(1).unwrap();
                format!("K\ts{}\t{style}\n", hex(look))
            }
            None => format!("{l}\n"),
        })
        .collect()
}

#[test]
fn kept_lines_ride_after_the_keys_the_phone_reads_which_read_as_before() {
    let mut snapshot = Snapshot::empty(1, BackupSettings::phone_defaults());
    snapshot.kept_history_lines = vec![GARBAGE.to_owned(), "\u{e9}|\u{1F3B5}".to_owned()];
    snapshot.kept_playlist_lines = vec![NEWER_PLAYLIST.to_owned()];
    let text = codec::encode(&snapshot).unwrap();
    let look = look_of(&text);
    let plain =
        look_of(&codec::encode(&Snapshot::empty(1, BackupSettings::phone_defaults())).unwrap());
    // Every pair the phone reads comes first and is unchanged; the desktop's two keys follow.
    assert!(look.starts_with(&plain), "{look}");
    assert_eq!(
        format!(
            ";history_kept={},{};playlists_kept={}",
            hex(GARBAGE),
            hex("\u{e9}|\u{1F3B5}"),
            hex(NEWER_PLAYLIST)
        ),
        look[plain.len()..]
    );
    // Lower-case hex and commas alone: nothing that ends a pair, the list, the field or a record.
    assert!(look[plain.len()..].split(';').skip(1).all(|pair| pair
        .split_once('=')
        .unwrap()
        .1
        .chars()
        .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c) || c == ',')));
    // The appearance reads as it did (as `decodeAppearance`, which skips keys it does not know).
    assert_eq!(Appearance::default(), Appearance::decode(&look));
    assert_eq!(snapshot, codec::decode(&text).unwrap());
}

#[test]
fn damaged_kept_lines_and_kept_lines_in_an_older_version_are_refused() {
    let text = codec::encode(&empty_snapshot()).unwrap();
    let look = look_of(&text);
    assert!(codec::decode(&with_look(&text, &format!("{look};history_kept=61"))).is_ok());
    for bad in ["zz", "6", "61,", ",61", "6A", "0a", "ff"] {
        let damaged = with_look(&text, &format!("{look};history_kept={bad}"));
        assert!(codec::decode(&damaged).is_err(), "{bad}");
        let damaged = with_look(&text, &format!("{look};playlists_kept={bad}"));
        assert!(codec::decode(&damaged).is_err(), "{bad}");
    }

    let mut old = empty_snapshot();
    old.format_version = 10;
    old.kept_history_lines = vec![GARBAGE.to_owned()];
    assert!(codec::encode(&old).is_err());
    let mut two_lines = empty_snapshot();
    two_lines.kept_history_lines = vec!["one\ntwo".to_owned()];
    assert!(codec::encode(&two_lines).is_err());
}

#[test]
fn kept_lines_too_many_for_a_backup_still_make_one_with_what_fits_and_say_how_many_stayed() {
    let mut source = device(vec![titled("a", "A")]);
    // Three lines of about 300 KiB: as hex in the "K" field, about 600 KiB each, so one fits
    // and the next two do not; the small lines after them still do.
    let big = |c: char| format!("x{}", c.to_string().repeat(300 * 1024));
    let (one, two, three) = (big('p'), big('q'), big('r'));
    fs::write(
        source.path().join(names::LISTENING_HISTORY),
        format!("{one}\n{two}\n{GARBAGE}\n{three}\n"),
    )
    .unwrap();
    fs::write(source.path().join(PLAYLISTS_FILE_NAME), NEWER_PLAYLIST).unwrap();
    source.set_hearts(&["a"]);
    fs::write(
        source.path().join(names::FAVORITE_TIMES),
        format!("ft1|{}|42\nft9|later", hex("a")),
    )
    .unwrap();
    let target = source.path().join("out.ljbackup");
    let desktop = source.desktop.clone();
    let report =
        lj_backup::export_to_path(source.dir.path(), &mut source.library, &desktop, 5, &target)
            .expect("the backup is made");
    assert_eq!(2, report.kept_lines_left_out);
    let snapshot = lj_backup::read_backup(&target).unwrap();
    // The heart times first, then the heart times', the playlists' and the log's kept lines, each
    // in file order, skipping what does not fit.
    assert_eq!(Some(vec![("a".to_owned(), 42)]), snapshot.heart_times);
    assert_eq!(vec!["ft9|later"], snapshot.kept_heart_time_lines);
    assert_eq!(vec![NEWER_PLAYLIST], snapshot.kept_playlist_lines);
    assert_eq!(vec![one.as_str(), GARBAGE], snapshot.kept_history_lines);
    // The device keeps every line.
    assert_eq!(
        format!("{one}\n{two}\n{GARBAGE}\n{three}\n"),
        log_of(&source)
    );
    // The same data gives the same choice: a second backup carries the same lines.
    let again = codec::decode(&source.export()).unwrap();
    assert_eq!(snapshot.kept_history_lines, again.kept_history_lines);
    // A home the backup is restored into gets what it carries.
    let mut home = device(vec![titled("a", "A")]);
    let text = fs::read_to_string(&target).unwrap();
    home.import(&text, RestoreMode::Merge);
    assert_eq!(1, count(&log_of(&home), &one));
    assert_eq!(0, count(&log_of(&home), &two));

    // A snapshot handed to the codec as it is, without `fit_kept`, is still refused plainly.
    let mut raw = empty_snapshot();
    raw.kept_history_lines = vec![one.clone(), two.clone()];
    match codec::encode(&raw) {
        Err(e) => assert!(e.0.contains("too large"), "{e}"),
        Ok(_) => panic!("encoded"),
    }
    assert_eq!(1, codec::fit_kept(&mut raw));
    assert_eq!(vec![one.clone()], raw.kept_history_lines);
    assert!(codec::encode(&raw).is_ok());
    // Nothing to fit: nothing changes.
    let mut small = empty_snapshot();
    small.kept_history_lines = vec![GARBAGE.to_owned()];
    assert_eq!(0, codec::fit_kept(&mut small));
    assert_eq!(vec![GARBAGE], small.kept_history_lines);
}

#[test]
fn settings_of_a_later_phone_this_build_cannot_read_are_given_back_by_the_next_backup() {
    let mut phone = Snapshot::empty(1, BackupSettings::phone_defaults());
    phone.settings.other_look_pairs = vec!["future=1".to_owned(), "later=a,b".to_owned()];
    let text = codec::encode(&phone).unwrap();
    assert!(look_of(&text).ends_with(";future=1;later=a,b"));
    assert_eq!(
        vec!["future=1", "later=a,b"],
        codec::decode(&text).unwrap().settings.other_look_pairs
    );

    let mut home = device(vec![]);
    home.import(&text, RestoreMode::Merge);
    let again = codec::decode(&home.export()).unwrap();
    assert_eq!(
        vec!["future=1", "later=a,b"],
        again.settings.other_look_pairs
    );

    // A merge of a file that names one of them takes its value and keeps the other.
    let mut newer = Snapshot::empty(2, BackupSettings::phone_defaults());
    newer.settings.other_look_pairs = vec!["future=2".to_owned()];
    let newer = codec::encode(&newer).unwrap();
    home.import(&newer, RestoreMode::Merge);
    let merged = codec::decode(&home.export()).unwrap();
    assert_eq!(
        vec!["later=a,b", "future=2"],
        merged.settings.other_look_pairs
    );

    // A replace takes the file's alone.
    home.import(&newer, RestoreMode::Replace);
    let replaced = codec::decode(&home.export()).unwrap();
    assert_eq!(vec!["future=2"], replaced.settings.other_look_pairs);
}

#[test]
fn a_merge_keeps_the_devices_own_later_line_of_a_listen_the_backup_carries_too() {
    let mut source = source();
    let backup = source.export();
    // The same listen of "a" as `NEWER_A`, in a later format of the device's own.
    let own = "v9|61|8000|60000|120000|0|1|534d415254|59000|USER_PICK||||0|mine";
    let mut home = device(vec![titled("a", "A"), titled("b", "B")]);
    fs::write(
        home.path().join(names::LISTENING_HISTORY),
        format!("{own}\n"),
    )
    .unwrap();
    home.import(&backup, RestoreMode::Merge);
    let log = log_of(&home);
    assert_eq!(1, count(&log, own), "{log}");
    assert_eq!(0, count(&log, NEWER_A), "{log}");
    assert_eq!(2, home.events().len(), "{log}");

    // A replace takes the backup's line for it.
    home.import(&backup, RestoreMode::Replace);
    let log = log_of(&home);
    assert_eq!(0, count(&log, own), "{log}");
    assert_eq!(1, count(&log, NEWER_A), "{log}");
    assert_eq!(2, home.events().len(), "{log}");
}

#[test]
fn a_later_formats_line_with_a_place_is_put_back_as_it_is_and_once() {
    let line = "v7|61|5000|60000|120000|0|0|534d415254|60000|USER_PICK||||1|40000|tail";
    let mut source = device(vec![titled("a", "A")]);
    fs::write(
        source.path().join(names::LISTENING_HISTORY),
        format!("{line}\n"),
    )
    .unwrap();
    let backup = source.export();
    for mode in [RestoreMode::Merge, RestoreMode::Replace] {
        let mut home = device(vec![titled("a", "A")]);
        for _ in 0..2 {
            home.import(&backup, mode);
            let log = log_of(&home);
            assert_eq!(vec![line], log.lines().collect::<Vec<_>>(), "{mode:?}");
        }
    }
}

#[test]
fn a_place_a_desktop_that_stops_at_v5_kept_as_a_line_adds_no_second_listen() {
    // Such a desktop carries the v6 line among the kept ones, and its listen as a record.
    let line = "v6|61|5000|60000|120000|0|0|534d415254|60000|USER_PICK||||1|40000";
    let mut home = device(vec![titled("a", "A")]);
    fs::write(
        home.path().join(names::LISTENING_HISTORY),
        format!("{line}\n"),
    )
    .unwrap();
    let mut backup = codec::decode(&home.export()).unwrap();
    assert!(backup.kept_history_lines.is_empty());
    backup.kept_history_lines.push(line.to_owned());
    let backup = codec::encode(&backup).unwrap();
    home.import(&backup, RestoreMode::Merge);
    let log = log_of(&home);
    assert_eq!(vec![line], log.lines().collect::<Vec<_>>());

    let mut empty = device(vec![titled("a", "A")]);
    empty.import(&backup, RestoreMode::Replace);
    assert_eq!(1, empty.events().len());
}
