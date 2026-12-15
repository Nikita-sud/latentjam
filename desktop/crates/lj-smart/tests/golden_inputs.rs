// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Every input file of the golden read with its strict reader and checked against what the
//! scenarios recorded. Skips (passes with a note) when the folder is absent.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use lj_smart::golden::inputs::{
    read_favourites, read_history_log, read_library_tsv, read_playlists, read_seeds,
    read_text_encoder, read_vectors, Jsonl, Listen, VectorFile,
};
use lj_smart::golden::stream::Library;
use lj_smart::golden::{Golden, Scenario, SmartHistoryEvent};

fn golden() -> Option<Golden> {
    let g = Golden::locate();
    if g.is_none() {
        eprintln!("note: the SMART golden folder is absent (set LJ_SMART_GOLDEN); skipped");
    }
    g
}

fn ok<T>(r: lj_smart::golden::Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("{e}"))
}

fn usable_audio(file: &VectorFile, library: &Library) -> usize {
    library.current_audio_rows(file).len()
}

fn folder_of(s: &Scenario) -> String {
    s.library_file
        .rsplit_once('/')
        .map(|(d, _)| d.to_string())
        .unwrap_or_default()
}

#[test]
fn vector_files_read_and_match_the_loaded_row_counts() {
    let Some(g) = golden() else { return };
    let mut seen = BTreeMap::new();
    for s in ok(g.scenarios()) {
        let library = ok(Library::read(&g, &s.library_file));
        let audio = ok(read_vectors(
            &g,
            &s.files.audio.path,
            &s.files.audio.version,
        ));
        let energy = ok(read_vectors(
            &g,
            &s.files.energy.path,
            &s.files.energy.version,
        ));
        let text = ok(read_vectors(&g, &s.files.text.path, &s.files.text.version));
        assert_eq!(audio.dim, 960, "{}", s.files.audio.path);
        assert_eq!(energy.dim, 1, "{}", s.files.energy.path);
        assert_eq!(text.dim, 384, "{}", s.files.text.path);
        for f in [&audio, &energy, &text] {
            for r in &f.rows {
                assert!(
                    library.contains(&r.id),
                    "{} row {} not in the library",
                    s.scenario,
                    r.id
                );
            }
        }
        assert_eq!(
            usable_audio(&audio, &library) as i64,
            s.loaded_rows.audio,
            "{}",
            s.scenario
        );
        assert_eq!(text.rows.len() as i64, s.loaded_rows.text, "{}", s.scenario);
        match &s.files.engine_b_text {
            Some(b) => {
                let bt = ok(read_vectors(&g, &b.path, &b.version));
                assert_eq!(bt.dim, 384, "{}", b.path);
                assert_eq!(
                    bt.rows.len() as i64,
                    s.loaded_rows.engine_b_text,
                    "{}",
                    s.scenario
                );
            }
            None => assert_eq!(s.loaded_rows.engine_b_text, 0, "{}", s.scenario),
        }
        seen.insert(
            s.files.audio.path.clone(),
            (
                audio.rows.len(),
                energy.rows.len(),
                text.rows.len(),
                library.tracks.len(),
            ),
        );
    }
    for (path, (a, e, t, l)) in &seen {
        eprintln!("{path}: library {l}, audio {a}, energy {e}, text {t}");
    }
}

#[test]
fn history_favourites_and_playlists_match_the_scenarios() {
    let Some(g) = golden() else { return };
    let mut checked = BTreeSet::new();
    for s in ok(g.scenarios()) {
        let library = ok(Library::read(&g, &s.library_file));
        if let Some(events) = &s.history.listen_events {
            let parsed: Vec<_> = ok(Jsonl::<Listen>::open(&g, events))
                .map(|l| ok(l).0)
                .collect();
            let log = s.history.log.as_ref().expect("a log beside the events");
            let from_log = ok(read_history_log(&g, log));
            assert_eq!(parsed, from_log, "{events} is not {log} parsed");
            for e in &parsed {
                assert!(
                    library.contains(e.track_id.as_str()),
                    "{events}: {}",
                    e.track_id.as_str()
                );
            }
            checked.insert(events.clone());
        }
        match &s.history.smart_events {
            Some(f) => {
                let events: Vec<SmartHistoryEvent> = ok(g.smart_events(f));
                assert_eq!(events.len() as i64, s.history.smart_event_count, "{f}");
                checked.insert(f.clone());
            }
            None => assert_eq!(s.history.smart_event_count, 0, "{}", s.scenario),
        }
        let folder = folder_of(&s);
        if s.variant == "full" {
            let favourites = ok(read_favourites(&g, &format!("{folder}/full/favorites.txt")));
            assert_eq!(favourites, s.favourites, "{}", s.scenario);
            let raw = ok(read_playlists(&g, &format!("{folder}/full/playlists.txt")));
            let names: Vec<(&str, &[String])> = raw
                .iter()
                .map(|p| (p.name.as_str(), p.track_ids.as_slice()))
                .collect();
            let recorded: Vec<(&str, &[String])> = s
                .playlists
                .iter()
                .map(|p| (p.name.as_str(), p.track_ids.as_slice()))
                .collect();
            assert_eq!(names, recorded, "{}", s.scenario);
            // The scenario may mark the first playlist; the file is as written before that.
            for (i, (file, rec)) in raw.iter().zip(&s.playlists).enumerate() {
                let marked = s.settings.mark_first_playlist && i == 0;
                assert_eq!(
                    rec.include_in_smart,
                    file.include_in_smart || marked,
                    "{}",
                    s.scenario
                );
            }
            let groups: Vec<&Vec<String>> = s
                .playlists
                .iter()
                .filter(|p| p.include_in_smart)
                .map(|p| &p.track_ids)
                .collect();
            let personal: Vec<&Vec<String>> = s
                .playlists
                .iter()
                .filter(|p| !p.include_in_smart)
                .map(|p| &p.track_ids)
                .collect();
            // The scenario records each companion group's ids sorted, personal playlists in order.
            let sorted = |v: Vec<&Vec<String>>| {
                v.into_iter()
                    .map(|g| {
                        let mut g = g.clone();
                        g.sort();
                        g
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(sorted(groups), s.companion_groups, "{}", s.scenario);
            assert_eq!(
                personal,
                s.personal_playlists.iter().collect::<Vec<_>>(),
                "{}",
                s.scenario
            );
            checked.insert(format!("{folder}/full"));
        } else {
            assert!(
                s.favourites.is_empty() && s.playlists.is_empty(),
                "{}",
                s.scenario
            );
        }
    }
    eprintln!(
        "{} history and personal inputs agree with their scenarios",
        checked.len()
    );
}

#[test]
fn text_strings_seeds_and_stand_tables_read() {
    let Some(g) = golden() else { return };
    let mut folders = BTreeSet::new();
    for s in ok(g.scenarios()) {
        folders.insert(folder_of(&s));
    }
    let mut strings = 0;
    for folder in &folders {
        let library = ok(Library::read(&g, &format!("{folder}/library.jsonl")));
        let text = ok(read_text_encoder(&g, &format!("{folder}/text")));
        strings += text.strings.len();
        assert!(text.vectors.iter().all(|v| v.is_finite()), "{folder}");
        for seeds in ["seeds.tsv", "seeds_full.tsv"] {
            let path = format!("{folder}/{seeds}");
            if g.path(&path).map(|p| p.is_file()).unwrap_or(false) {
                for id in ok(read_seeds(&g, &path)) {
                    assert!(library.contains(&id), "{path}: {id}");
                }
            }
        }
        let tsv = format!("{folder}/library.tsv");
        if g.path(&tsv).map(|p| p.is_file()).unwrap_or(false) {
            let rows = ok(read_library_tsv(&g, &tsv));
            assert_eq!(rows.len(), library.tracks.len(), "{tsv}");
            for (row, track) in rows.iter().zip(&library.tracks) {
                assert_eq!(row.fields[0], track.id, "{tsv}");
            }
        }
    }
    eprintln!(
        "{} library folders, {strings} encoder strings",
        folders.len()
    );
}

#[test]
fn reading_the_whole_golden_takes_this_long() {
    let Some(g) = golden() else { return };
    let start = Instant::now();
    let mut calls = 0;
    let mut rows = 0;
    let mut vector_files = BTreeSet::new();
    for replay in ok(g.stream()) {
        let replay = ok(replay);
        calls += replay.calls.len();
        let s = &replay.scenario;
        for f in s.files.all() {
            if vector_files.insert(f.path.clone()) {
                rows += ok(read_vectors(&g, &f.path, &f.version)).rows.len();
            }
        }
    }
    eprintln!(
        "read 55 scenarios, {calls} calls and {} vector files ({rows} rows) in {:?}",
        vector_files.len(),
        start.elapsed()
    );
    assert_eq!(calls, 1468);
}
