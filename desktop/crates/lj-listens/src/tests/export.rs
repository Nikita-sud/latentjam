// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The desktop's own export and removal (no phone counterpart).

use std::collections::HashSet;

use lj_history::{ListenEvent, ListenOrigin, ListenStart};
use lj_smart::TrackDescriptor;

use super::{history, input, plain, read_all, track};
use crate::export::{export_history, ExportOptions, ExportReport};
use crate::importer::{remove_imported, Importer};

fn played(
    id: &str,
    at_ms: i64,
    played_ms: i64,
    duration: Option<i64>,
    skipped: bool,
) -> ListenEvent {
    ListenEvent {
        listened_ms: Some(played_ms),
        origin: Some(ListenOrigin::new(Some(ListenStart::UserPick), None, None)),
        ..ListenEvent::new(
            id,
            at_ms,
            played_ms,
            duration,
            duration.is_some_and(|d| played_ms * 100 >= d * 85),
            skipped,
        )
    }
}

fn library() -> Vec<TrackDescriptor> {
    vec![
        TrackDescriptor {
            album: Some("Album \"One\"".into()),
            ..track("a", "Artist \\ Two", "Song \"Quoted\"\nLine", Some(200_000))
        },
        track("b", "Other", "Tune", Some(180_000)),
        track("c", "Short", "Jingle", Some(20_000)),
        TrackDescriptor {
            artist: None,
            ..track("d", "", "No Artist", Some(200_000))
        },
    ]
}

#[test]
fn the_history_exports_as_listenbrainz_lines_that_import_back() {
    let source = history();
    // Heard whole; heard half; skipped; heard too little; a 20 s jingle; a track with no artist;
    // a track the library no longer has; and an imported listen.
    source
        .record(played(
            "a",
            1_700_000_000_123,
            200_000,
            Some(200_000),
            false,
        ))
        .unwrap();
    source
        .record(played("b", 1_700_000_500_000, 95_000, Some(180_000), false))
        .unwrap();
    source
        .record(played("b", 1_700_001_000_000, 5_000, Some(180_000), true))
        .unwrap();
    source
        .record(played("a", 1_700_002_000_000, 60_000, Some(200_000), false))
        .unwrap();
    source
        .record(played("c", 1_700_003_000_000, 20_000, Some(20_000), false))
        .unwrap();
    source
        .record(played(
            "d",
            1_700_004_000_000,
            200_000,
            Some(200_000),
            false,
        ))
        .unwrap();
    source
        .record(played(
            "gone",
            1_700_005_000_000,
            200_000,
            Some(200_000),
            false,
        ))
        .unwrap();
    source
        .record(ListenEvent::new(
            "b",
            1_600_000_000_000,
            180_000,
            Some(180_000),
            true,
            false,
        ))
        .unwrap();
    let library = library();
    let mut out = Vec::new();
    let report = export_history(&source, &library, ExportOptions::default(), &mut out).unwrap();
    assert_eq!(
        ExportReport {
            written: 2,
            not_listens: 3,
            imported_left_out: 1,
            unknown_tracks: 2,
        },
        report
    );
    let (rows, summary) = read_all(input(out.clone(), 7)).unwrap();
    assert_eq!(2, summary.rows);
    assert_eq!(0, summary.unreadable);
    assert_eq!(1_700_000_000, rows[0].listened_at_seconds);
    assert_eq!(Some("Artist \\ Two"), rows[0].artist.as_deref());
    assert_eq!(Some("Song \"Quoted\"\nLine"), rows[0].title.as_deref());
    assert_eq!(Some("Album \"One\""), rows[0].release.as_deref());
    assert_eq!(Some(200_000), rows[0].duration_ms);

    // Into a fresh history on the same library: the same listens, to the second, as imports.
    let target = history();
    let hidden = HashSet::new();
    let imported = Importer::new(&library, &hidden, 1_800_000_000_000)
        .import(&target, input(out, 4096), |_| Ok(()))
        .unwrap();
    assert_eq!(2, imported.imported);
    let events = target.all_events().unwrap();
    assert_eq!(
        vec![
            ("a".to_string(), 1_700_000_000_000),
            ("b".to_string(), 1_700_000_500_000)
        ],
        events
            .iter()
            .map(|e| (e.track_id.as_str().to_string(), e.started_at_ms))
            .collect::<Vec<_>>()
    );
    assert!(events.iter().all(|e| e.is_imported()));

    // With the imported listens too.
    let mut all = Vec::new();
    let options = ExportOptions {
        include_imported: true,
    };
    assert_eq!(
        3,
        export_history(&source, &library, options, &mut all)
            .unwrap()
            .written
    );
}

#[test]
fn removing_imports_keeps_the_listens_recorded_here() {
    let history = history();
    let in_app = played("b", 1_700_000_000_000, 180_000, Some(180_000), false);
    history.record(in_app.clone()).unwrap();
    let tracks = [
        track("a", "Artist", "First", Some(200_000)),
        track("b", "Other", "Tune", Some(180_000)),
    ];
    let hidden = HashSet::new();
    let lines = [
        plain(1_690_000_000, "Artist", "First"),
        plain(1_690_000_500, "Other", "Tune"),
    ]
    .join("\n");
    let report = Importer::new(&tracks, &hidden, 1_800_000_000_000)
        .import(&history, input(lines.into_bytes(), 4096), |_| Ok(()))
        .unwrap();
    assert_eq!(2, report.imported);
    assert_eq!(3, history.all_events().unwrap().len());

    assert_eq!(2, remove_imported(&history).unwrap());
    let left = history.all_events().unwrap();
    assert_eq!(1, left.len());
    assert_eq!(in_app, *left[0]);
    // Nothing more to remove: nothing is written.
    assert_eq!(0, remove_imported(&history).unwrap());
}
