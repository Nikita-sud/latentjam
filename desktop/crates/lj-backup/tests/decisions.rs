// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: composeApp/src/commonTest/.../app/LocalBackupTest.kt — the v9 tests (favourites and
// duplicate decisions), the restore outcome tests and the concurrent-edit tests, one Rust test for
// each Kotlin test of the same name. The phone injects a racing store; here the edit lands in the
// data folder between the restore's read and its write, which is where the desktop can race.

mod common;

use std::sync::Arc;

use common::*;
use lj_backup::codec::{self, TrackReference};
use lj_backup::engine::{self, merged_favorites};
use lj_backup::settings::GroupSortOrders;
use lj_backup::{
    device as files, dismissals, restore_outcome, BackupError, FormatError, RestoreMessage,
    RestoreMode, RestoreOutcome, RestoreReport, Section, Sections,
};
use lj_library::{Playlist, SongSortDirection, TrackDescriptor, TrackId};

const MERGE: RestoreMode = RestoreMode::Merge;
const REPLACE: RestoreMode = RestoreMode::Replace;
const MODES: [RestoreMode; 2] = [MERGE, REPLACE];

fn songs(names: &[&str], prefix: &str) -> Vec<TrackDescriptor> {
    names
        .iter()
        .map(|n| {
            track(
                &format!("{prefix}{n}"),
                &format!("Song {n}"),
                "Artist",
                "Album",
                100_000,
            )
        })
        .collect()
}

fn verdicts(values: &[&[&str]]) -> Vec<Vec<String>> {
    values.iter().map(|v| ids(v)).collect()
}

/// [`verdicts`] as a backup names them.
fn verdict_refs(values: &[&[&str]]) -> Vec<Vec<Arc<str>>> {
    values.iter().map(|v| refs(v)).collect()
}

#[test]
fn codec_round_trips_favorites_newest_first_and_duplicate_decisions_in_v9() {
    let kino = "file:\nКИНО\t1";
    let mut snapshot = empty_snapshot();
    snapshot.tracks = ["b", "c", "d", kino]
        .iter()
        .map(|id| TrackReference {
            original_id: (*id).into(),
            title: Some(format!("Title {id}").into()),
            artist: Some("Artist".into()),
            album: None,
            duration_ms: Some(200_000),
        })
        .collect();
    snapshot.favorite_track_reference_ids = refs(&["c", kino, "b"]);
    snapshot.duplicate_verdicts = verdict_refs(&[&["b", "c"], &[kino, "c", "d"]]);

    let encoded = codec::encode(&snapshot).unwrap();

    assert_eq!(snapshot, codec::decode(&encoded).unwrap());
    assert!(encoded.starts_with("LATENTJAM-LOCAL-BACKUP\t12\n"));
    let k = lj_backup::kt::hex(kino);
    assert_eq!(
        vec![
            "F\ts63".to_string(),
            format!("F\ts{k}"),
            "F\ts62".to_string()
        ],
        encoded
            .lines()
            .filter(|l| l.starts_with("F\t"))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        vec!["N\ts62\ts63".to_string(), format!("N\ts{k}\ts63\ts64")],
        encoded
            .lines()
            .filter(|l| l.starts_with("N\t"))
            .collect::<Vec<_>>()
    );
    assert!(codec::decode(&encoded)
        .unwrap()
        .carries_favorites_and_duplicate_decisions());
}

#[test]
fn a_frozen_v9_file_reads_its_favorites_and_decisions() {
    let fixture = "LATENTJAM-LOCAL-BACKUP\t9\n\
        C\t5\n\
        S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n\
        T\ts61\ts41\tn\tn\t1000\n\
        T\ts62\ts42\tn\tn\t2000\n\
        F\ts62\n\
        F\ts61\n\
        N\ts61\ts62\n";
    let decoded = codec::decode(fixture).unwrap();
    assert_eq!(refs(&["b", "a"]), decoded.favorite_track_reference_ids);
    assert_eq!(verdict_refs(&[&["a", "b"]]), decoded.duplicate_verdicts);
}

#[test]
fn favorites_and_decisions_are_v9_records_that_every_malformed_shape_fails_whole() {
    let v9 = "LATENTJAM-LOCAL-BACKUP\t9\nC\t1\n\
        S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n\
        T\ts61\tn\tn\tn\tn\nT\ts62\tn\tn\tn\tn\n";
    let v8 = v9.replacen("\t9\n", "\t8\n", 1);
    assert_eq!(
        1,
        codec::decode(&format!("{v9}F\ts61\n"))
            .unwrap()
            .favorite_track_reference_ids
            .len()
    );
    for malformed in [
        format!("{v8}F\ts61\n"),
        format!("{v8}N\ts61\ts62\n"),
        format!("{v9}F\ts61\nF\ts61\n"),
        format!("{v9}F\ts7a\n"),
        format!("{v9}F\ts61\ts62\n"),
        format!("{v9}F\tnot-hex\n"),
        format!("{v9}N\ts61\n"),
        format!("{v9}N\ts61\ts61\n"),
        format!("{v9}N\ts61\ts7a\n"),
    ] {
        assert!(codec::decode(&malformed).is_err(), "{malformed:?}");
    }
    let mut base = empty_snapshot();
    base.tracks = vec![TrackReference::bare("a"), TrackReference::bare("b")];
    let mut v8_hearts = base.clone();
    v8_hearts.format_version = 8;
    v8_hearts.favorite_track_reference_ids = refs(&["a"]);
    assert!(codec::encode(&v8_hearts).is_err());
    let mut too_many = base.clone();
    too_many.duplicate_verdicts = vec![refs(&["a", "b"]); 2_001];
    assert!(codec::validate(&too_many).is_err());
}

#[test]
fn every_older_version_still_reads_and_carries_no_favorites_or_decisions() {
    let settings3 = "S\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n";
    let fixtures = [
        (1, "C\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\nP\ts6c6567616379\ts4c6567616379206d6978\t2\n".to_string()),
        (
            2,
            "C\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\nT\ts747261636b\tn\tn\tn\tn\n\
             P\ts6964\ts6d6978\t2\t1\ts747261636b\nH\ts747261636b\t10\t20\tn\t0\t0\tn\n"
                .to_string(),
        ),
        (3, format!("C\t1\n{settings3}")),
        (
            4,
            format!(
                "C\t0\n{settings3}L\tLJPL1|map,tracks,albums,artists,genres,folders,playlists,for_you|genres\n\
                 T\ts74\tn\tn\tn\tn\nH\ts74\t10\t20\tn\t0\t0\tn\t15\n"
            ),
        ),
        (
            5,
            format!(
                "C\t1\n{settings3}T\ts74\tn\tn\tn\tn\n\
                 H\ts74\t10\t20\tn\t0\t0\tn\t15\t1\ts534b49505f4e455854\t2\ts616c62756d3a6b\n"
            ),
        ),
        (
            6,
            "C\t17\nS\tDARK\tmap\tsmart\t40\t1\t1\t1\t0\t5\n\
             L\tLJPL1|map,tracks,albums,artists,genres,folders,playlists,for_you|genres\nV\t3\n"
                .to_string(),
        ),
        (
            7,
            format!(
                "C\t1\n{settings3}V\t3\nO\ttitle:ascending\trecent:descending\tyear:ascending\n\
                 T\ts74\ts54\tn\tn\t1000\nD\ts74\nX\ts74\nA\ts56\n"
            ),
        ),
        (
            8,
            format!(
                "C\t1\n{settings3}G\tDESCENDING,ASCENDING,ASCENDING\nV\t3\n\
                 O\ttitle:ascending\trecent:descending\tyear:ascending\n\
                 T\ts74\ts54\tn\tn\t1000\nP\ts6964\ts6d6978\t2\t0\ts74\nQ\ts71\nD\ts74\n"
            ),
        ),
    ];
    for (version, body) in &fixtures {
        let decoded = codec::decode(&format!("LATENTJAM-LOCAL-BACKUP\t{version}\n{body}")).unwrap();
        assert_eq!(*version, decoded.format_version);
        assert!(
            !decoded.carries_favorites_and_duplicate_decisions(),
            "v{version}"
        );
        assert!(
            decoded.favorite_track_reference_ids.is_empty(),
            "v{version}"
        );
        assert!(decoded.duplicate_verdicts.is_empty(), "v{version}");
    }
    let v8 = codec::decode(&format!("LATENTJAM-LOCAL-BACKUP\t8\n{}", fixtures[7].1)).unwrap();
    assert_eq!(
        GroupSortOrders {
            artists: SongSortDirection::Descending,
            ..GroupSortOrders::default()
        },
        v8.settings.group_sort_orders
    );
    assert_eq!(refs(&["t"]), v8.playlists[0].track_reference_ids);
}

#[test]
fn restoring_an_older_file_leaves_favorites_and_decisions_exactly_as_they_were() {
    let mut d = device(vec![
        track("t", "T", "Artist", "Album", 1_000),
        track("u", "U", "Artist", "Album", 2_000),
    ]);
    d.set_hearts(&["u", "t"]);
    d.remember_verdict(&["t", "u"]);
    let verdicts_before = d.dismissals_payload();
    let v8 = "LATENTJAM-LOCAL-BACKUP\t8\nC\t1\nS\tSYSTEM\ttracks\tdynamic\t20\t1\t1\t0\t0\t0\n\
              T\ts74\ts54\tn\tn\t1000\nP\ts6964\ts6d6978\t2\t0\ts74\nD\ts74\n";
    for mode in MODES {
        let report = d.import(v8, mode);
        assert_eq!(ids(&["u", "t"]), d.hearts(), "{mode:?}");
        assert_eq!(verdicts_before, d.dismissals_payload(), "{mode:?}");
        assert!(!report.completed_sections.contains(&Section::Favorites));
        assert!(!report
            .completed_sections
            .contains(&Section::DuplicateDecisions));
        assert!(report.completed_sections.contains(&Section::Playlists));
        assert_eq!(0, report.favorites_applied);
    }
    assert_eq!(ids(&["t"]), d.all_playlists()[0].track_ids);
}

#[test]
fn favorites_and_decisions_travel_to_another_device_in_their_order() {
    let tracks = songs(&["a", "b", "c", "d"], "old-");
    let mut source = device(tracks.clone());
    for t in ["old-a", "old-b", "old-c"] {
        source.favorites().toggle(&hid(t)).unwrap();
    }
    source.remember_verdict(&["old-a", "old-b"]);
    source.remember_verdict(&["old-c", "old-d", "old-b"]);
    let encoded = source.export();

    let renamed: Vec<TrackDescriptor> = tracks
        .into_iter()
        .map(|t| TrackDescriptor {
            id: TrackId::new(t.id.0.replace("old", "new")),
            ..t
        })
        .collect();
    let mut destination = device(renamed);
    let report = destination.import(&encoded, MERGE);

    assert_eq!(ids(&["new-c", "new-b", "new-a"]), destination.hearts());
    assert_eq!(
        verdicts(&[&["new-a", "new-b"], &["new-b", "new-c", "new-d"]]),
        destination.verdicts()
    );
    assert_eq!(3, report.favorites_applied);
    assert_eq!(2, report.duplicate_decisions_applied);
    assert_eq!(0, report.unresolved_track_references);
    assert!(report.completed_sections.contains(&Section::Favorites));
    assert!(report
        .completed_sections
        .contains(&Section::DuplicateDecisions));
}

#[test]
fn a_merge_keeps_every_current_heart_in_place_and_adds_the_restored_ones_after_in_their_order() {
    let mut d = device(songs(&["a", "b", "c", "x"], ""));
    d.set_hearts(&["c", "b", "a"]);
    let encoded = d.export();
    d.set_hearts(&["x", "c", "b"]);

    d.import(&encoded, MERGE);
    assert_eq!(ids(&["x", "c", "b", "a"]), d.hearts());
    d.import(&encoded, MERGE);
    assert_eq!(ids(&["x", "c", "b", "a"]), d.hearts());

    let h = |v: &[&str]| v.iter().map(|s| hid(s)).collect::<Vec<_>>();
    assert_eq!(
        h(&["b", "c", "x"]),
        merged_favorites(&h(&["b"]), &h(&["c", "b", "x"]))
    );
    assert_eq!(h(&["c"]), merged_favorites(&[], &h(&["c"])));
}

#[test]
fn a_replace_restore_brings_back_the_backups_hearts_exactly() {
    let mut d = device(songs(&["a", "b", "x"], ""));
    d.set_hearts(&["b", "a"]);
    d.remember_verdict(&["a", "b"]);
    let encoded = d.export();
    d.set_hearts(&["x"]);
    d.remember_verdict(&["a", "x"]);

    d.import(&encoded, REPLACE);

    assert_eq!(ids(&["b", "a"]), d.hearts());
    assert_eq!(verdicts(&[&["a", "b"]]), d.verdicts());
}

#[test]
fn hearts_and_verdict_members_that_match_nothing_are_skipped_and_counted() {
    let a = track("a", "Song a", "Artist", "Album", 100_000);
    let b = track("b", "Song b", "Artist", "Album", 110_000);
    let gone = track("gone", "Lost song", "Artist", "Album", 120_000);
    let mut source = device(vec![a.clone(), b.clone(), gone]);
    source.set_hearts(&["gone", "a"]);
    source.remember_verdict(&["a", "gone"]);
    source.remember_verdict(&["a", "b", "gone"]);
    let encoded = source.export();

    let mut destination = device(vec![a, b]);
    let report = destination.import(&encoded, MERGE);

    assert_eq!(1, report.unresolved_track_references);
    assert_eq!(ids(&["a"]), destination.hearts());
    assert_eq!(1, report.favorites_applied);
    assert_eq!(verdicts(&[&["a", "b"]]), destination.verdicts());
    assert_eq!(1, report.duplicate_decisions_applied);
}

#[test]
fn a_restore_never_empties_favorites_or_decisions_while_the_library_is_not_loaded() {
    let mut source = device(vec![
        track("song", "Song", "Artist", "Album", 120_000),
        track("other", "Other", "Artist", "Album", 130_000),
    ]);
    source.set_hearts(&["song"]);
    source.remember_verdict(&["song", "other"]);
    let encoded = source.export();

    let mut destination = device(Vec::new());
    destination.set_hearts(&["kept"]);
    destination.remember_verdict(&["k1", "k2"]);
    let verdicts_before = destination.dismissals_payload();
    let before = destination.files();
    let only_the_new = Sections {
        favorites: true,
        duplicate_decisions: true,
        ..no_sections()
    };

    let failure = destination.import_sections(&encoded, REPLACE, only_the_new);
    assert!(
        matches!(failure, Err(BackupError::LibraryUnavailable)),
        "{failure:?}"
    );
    assert_eq!(ids(&["kept"]), destination.hearts());
    assert_eq!(verdicts_before, destination.dismissals_payload());
    assert_eq!(before, destination.files());

    let report = destination
        .import_sections(&encoded, MERGE, only_the_new)
        .unwrap();
    assert_eq!(2, report.unresolved_track_references);
    assert_eq!(ids(&["kept"]), destination.hearts());
    assert_eq!(verdicts_before, destination.dismissals_payload());
}

#[test]
fn a_heart_changed_while_the_merge_runs_is_kept_not_overwritten() {
    let tracks = songs(&["a", "b", "x"], "");
    let mut source = device(tracks.clone());
    source.set_hearts(&["b", "a"]);
    let snapshot = codec::decode(&source.export()).unwrap();

    let mut destination = device(tracks);
    // The restore reads and plans; the listener hearts x before it writes.
    let read = files::read_files(destination.path()).unwrap();
    let plan = engine::plan_restore(
        &snapshot,
        MERGE,
        &Sections::default(),
        &read,
        &mut destination.library,
        &destination.desktop,
    )
    .unwrap();
    destination.favorites().toggle(&hid("x")).unwrap();
    let raced = files::commit(destination.path(), &read, &plan.writes, &mut |a, b| {
        std::fs::rename(a, b)
    });
    assert!(matches!(raced, Err(files::CommitError::Changed)));
    assert_eq!(
        ids(&["x"]),
        destination.hearts(),
        "nothing written over the heart"
    );

    // The service computes again from what is there now.
    destination
        .restore(&snapshot, MERGE, Sections::default())
        .unwrap();
    assert_eq!(ids(&["x", "b", "a"]), destination.hearts());
}

#[test]
fn the_finders_verdict_and_a_restore_write_through_the_same_store() {
    let payload = dismissals::remember(None, &ids(&["b", "a"]));
    let stored = dismissals::verdicts(Some(&payload));
    let (merged, _) = dismissals::restored(&stored, &verdicts(&[&["c", "d"]]));
    assert_eq!(
        verdicts(&[&["c", "d"], &["a", "b"]]),
        dismissals::verdicts(Some(&merged))
    );

    let (replaced, _) = dismissals::restored(&[], &verdicts(&[&["f", "e"]]));
    assert_eq!(
        verdicts(&[&["e", "f"]]),
        dismissals::verdicts(Some(&replaced))
    );
}

#[test]
fn a_decision_that_outgrows_the_phones_store_under_this_devices_ids_is_kept_whole() {
    let tracks: Vec<TrackDescriptor> = (1..=1_000)
        .map(|i| {
            track(
                &i.to_string(),
                &format!("Song {i}"),
                "Artist",
                "Album",
                100_000 + i,
            )
        })
        .collect();
    let mut source = device(tracks.clone());
    let all: Vec<String> = tracks.iter().map(|t| t.id.0.to_owned()).collect();
    let all_refs: Vec<&str> = all.iter().map(String::as_str).collect();
    source.remember_verdict(&all_refs);
    let encoded = source.export();
    let folder = "Imported/A rather long artist name/An album title (Remastered Deluxe Edition)/";
    let long_ids: Vec<TrackDescriptor> = tracks
        .into_iter()
        .map(|t| {
            let id = format!("{folder:_<140}{}.flac", t.id.0);
            TrackDescriptor {
                id: TrackId::new(id),
                ..t
            }
        })
        .collect();

    for mode in MODES {
        let mut destination = device(long_ids.clone());
        let report = destination
            .import_sections(
                &encoded,
                mode,
                Sections {
                    duplicate_decisions: true,
                    ..no_sections()
                },
            )
            .unwrap();
        assert_eq!(destination.verdicts()[0].len(), 1_000, "{mode:?}");
        assert_eq!(0, report.unresolved_track_references, "{mode:?}");
        assert_eq!(1, report.duplicate_decisions_applied, "{mode:?}");
        assert_eq!(0, report.duplicate_decisions_not_kept, "{mode:?}");
    }
}

#[test]
fn a_restored_decision_a_full_store_leaves_out_is_reported_not_claimed() {
    let tracks = songs(&["a", "b"], "");
    let mut source = device(tracks.clone());
    let both: Vec<&str> = tracks.iter().map(|t| t.id.0.as_ref()).collect();
    source.remember_verdict(&both);
    let encoded = source.export();

    let mut destination = device(tracks.clone());
    let mine: Vec<Vec<String>> = (1..=dismissals::MAX_VERDICTS)
        .map(|i| vec![format!("m{i}"), format!("n{i}")])
        .collect();
    destination.set_dismissals_payload(&dismissals::restored(&[], &mine).0);
    let sections = Sections {
        duplicate_decisions: true,
        ..no_sections()
    };
    let report = destination
        .import_sections(&encoded, MERGE, sections)
        .unwrap();
    assert_eq!(mine, destination.verdicts());
    assert_eq!(0, report.duplicate_decisions_applied);
    assert_eq!(1, report.duplicate_decisions_not_kept);
    assert_eq!(
        RestoreOutcome {
            reload_app: true,
            message: RestoreMessage::Restored,
            unmatched_track_references: 0,
            duplicate_decisions_not_kept: 1,
        },
        restore_outcome(&Ok(report))
    );
}

#[test]
fn a_merge_into_a_full_store_counts_the_restored_decisions_it_left_out() {
    let mine: Vec<Vec<String>> = (1..=dismissals::MAX_VERDICTS)
        .map(|i| vec![format!("m{i}"), format!("n{i}")])
        .collect();
    let (payload, _) = dismissals::restored(&[], &mine);
    let stored = dismissals::verdicts(Some(&payload));
    assert_eq!(mine, stored);
    let restored = verdicts(&[&["r1", "r2"], &["n7", "m7"]]);

    let (merged, kept) = dismissals::restored(&stored, &restored);
    assert_eq!(1, kept);
    assert_eq!(mine, dismissals::verdicts(Some(&merged)));
    assert_eq!(2, dismissals::restored(&[], &restored).1);
}

#[test]
fn a_restore_that_cannot_write_changes_nothing_and_says_it_failed() {
    // aRestoreThatStopsAfterTheFavouritesStillReloadsTheAppAndSaysItStopped: on the phone the
    // sections land one by one, so a failing history write leaves the hearts restored (PARTIAL).
    // The desktop commits every section or none: the same failure leaves every file as it was.
    let tracks = songs(&["a", "b"], "");
    let mut source = device(tracks.clone());
    source.set_hearts(&["b", "a"]);
    source.record(event("a", 100));
    let snapshot = codec::decode(&source.export()).unwrap();

    let mut destination = device(tracks);
    destination.set_hearts(&["a"]);
    let before = destination.files();
    let read = files::read_files(destination.path()).unwrap();
    let plan = engine::plan_restore(
        &snapshot,
        MERGE,
        &Sections::default(),
        &read,
        &mut destination.library,
        &destination.desktop,
    )
    .unwrap();
    assert!(
        plan.writes.len() >= 2,
        "{:?}",
        plan.writes.iter().map(|w| w.0).collect::<Vec<_>>()
    );
    let mut renames = 0;
    let result = files::commit(destination.path(), &read, &plan.writes, &mut |a, b| {
        renames += 1;
        if renames == 2 {
            Err(std::io::Error::other("disk full"))
        } else {
            std::fs::rename(a, b)
        }
    });
    assert!(matches!(result, Err(files::CommitError::Io(_))));
    assert_eq!(
        before,
        destination.files(),
        "the first file written is rolled back"
    );
    let failed: Result<RestoreReport, BackupError> = Err(std::io::Error::other("disk full").into());
    assert_eq!(
        RestoreOutcome {
            reload_app: false,
            message: RestoreMessage::Failed,
            unmatched_track_references: 0,
            duplicate_decisions_not_kept: 0,
        },
        restore_outcome(&failed)
    );
}

fn report(unresolved: usize) -> RestoreReport {
    RestoreReport {
        completed_sections: Vec::new(),
        resolved_track_references: 10,
        unresolved_track_references: unresolved,
        playlists_applied: 1,
        listening_events_applied: 1,
        recent_searches_applied: 0,
        hidden_tracks_applied: 0,
        smart_track_exclusions_applied: 0,
        smart_artist_exclusions_applied: 0,
        favorites_applied: 0,
        duplicate_decisions_applied: 0,
        duplicate_decisions_not_kept: 0,
        settings: None,
        sections_kept: Vec::new(),
        sections_merged: Vec::new(),
    }
}

#[test]
fn the_app_reloads_after_every_restore_that_wrote_a_section_and_only_then() {
    let outcome = |reload_app, message, unmatched| RestoreOutcome {
        reload_app,
        message,
        unmatched_track_references: unmatched,
        duplicate_decisions_not_kept: 0,
    };
    assert_eq!(
        outcome(false, RestoreMessage::Failed, 0),
        restore_outcome(&Err(BackupError::LibraryUnavailable))
    );
    assert_eq!(
        outcome(false, RestoreMessage::Invalid, 0),
        restore_outcome(&Err(BackupError::Format(FormatError(
            "Unsupported backup version".into()
        ))))
    );
    assert_eq!(
        outcome(false, RestoreMessage::Failed, 0),
        restore_outcome(&Err(BackupError::KeptChanging))
    );
    assert_eq!(
        outcome(true, RestoreMessage::Restored, 0),
        restore_outcome(&Ok(report(0)))
    );
    assert_eq!(
        outcome(true, RestoreMessage::RestoredUnmatched, 3),
        restore_outcome(&Ok(report(3)))
    );
}

#[test]
fn a_merge_restore_changes_each_store_in_one_step_and_keeps_an_edit_made_meanwhile() {
    let tracks = vec![titled("a", "A"), titled("b", "B"), titled("c", "C")];
    let mut source = device(tracks.clone());
    source.replace_playlists(&[Playlist::new("p", "Mix", ids(&["a"]))]);
    source.hide("a");
    source.searches().record("from the backup").unwrap();
    source.exclusions().exclude_track(&hid("a")).unwrap();
    let snapshot = codec::decode(&source.export()).unwrap();

    let mut d = device(tracks);
    d.replace_playlists(&[Playlist::new("p", "Mix", ids(&["a"]))]);
    d.hide("c");
    d.searches().record("typed here").unwrap();
    d.exclusions().exclude_track(&hid("c")).unwrap();
    // The restore reads; a track is added to the playlist before it writes.
    let read = files::read_files(d.path()).unwrap();
    let plan = engine::plan_restore(
        &snapshot,
        MERGE,
        &Sections::default(),
        &read,
        &mut d.library,
        &d.desktop,
    )
    .unwrap();
    d.playlists().add_tracks("p", &[TrackId::new("b")]).unwrap();
    let raced = files::commit(d.path(), &read, &plan.writes, &mut |a, b| {
        std::fs::rename(a, b)
    });
    // Whether the restore had to write the playlists or not, what it wrote took the edit along:
    // a file it writes must still hold what it read, else it computes again.
    match raced {
        Ok(()) => {}
        Err(files::CommitError::Changed) => {
            d.restore(&snapshot, MERGE, Sections::default()).unwrap();
        }
        Err(files::CommitError::Io(e)) => panic!("{e}"),
    }

    assert_eq!(ids(&["a", "b"]), d.all_playlists()[0].track_ids);
    assert_eq!(
        ["a", "c"]
            .map(String::from)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        d.hidden_ids()
    );
    assert_eq!(
        ids(&["typed here", "from the backup"]),
        d.searches().recent(usize::MAX).unwrap()
    );
    let excluded: Vec<String> = d
        .exclusions()
        .load()
        .unwrap()
        .track_ids
        .iter()
        .map(|t| t.as_str().to_owned())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    assert_eq!(ids(&["a", "c"]), excluded);
}
