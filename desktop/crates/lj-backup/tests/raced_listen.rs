// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// A listen the player writes after a restore read the log and before it commits is never
// written over: the commit finds the log changed and the restore is computed again, in both modes.

mod common;

use common::*;
use lj_backup::codec;
use lj_backup::{device as files, engine, RestoreMode, Sections};

const MODES: [RestoreMode; 2] = [RestoreMode::Merge, RestoreMode::Replace];

#[test]
fn a_listen_recorded_between_the_restores_read_and_its_write_is_kept() {
    let tracks = vec![titled("a", "A"), titled("b", "B")];
    let mut source = device(tracks.clone());
    source.record(event("a", 1_000));
    let snapshot = codec::decode(&source.export()).unwrap();
    let history_only = Sections {
        listening_history: true,
        ..no_sections()
    };
    for mode in MODES {
        for sections in [Sections::default(), history_only] {
            let mut d = device(tracks.clone());
            d.record(event("b", 500));
            let read = files::read_files(d.path()).unwrap();
            let plan = engine::plan_restore(
                &snapshot,
                mode,
                &sections,
                &read,
                &mut d.library,
                &d.desktop,
            )
            .unwrap();
            // The player writes a listen after the restore read the log.
            d.record(event("b", 2_000));
            let raced = files::commit(d.path(), &read, &plan.writes, &mut |a, b| {
                std::fs::rename(a, b)
            });
            assert!(
                matches!(raced, Err(files::CommitError::Changed)),
                "{mode:?} {raced:?}"
            );
            let starts: Vec<i64> = d.events().iter().map(|e| e.started_at_ms).collect();
            assert_eq!(
                vec![500, 2_000],
                starts,
                "{mode:?}: nothing written over it"
            );

            // Computed again from the log as it is now: the listen recorded meanwhile stays
            // after a merge, and a replace makes the log the backup's, as asked.
            d.restore(&snapshot, mode, sections).unwrap();
            let starts: Vec<i64> = d.events().iter().map(|e| e.started_at_ms).collect();
            match mode {
                RestoreMode::Merge => assert_eq!(vec![500, 1_000, 2_000], starts),
                RestoreMode::Replace => assert_eq!(vec![1_000], starts),
            }
        }
    }
}
