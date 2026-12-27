// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::half;
use crate::store::FileStore;
use crate::testutil::TempDir;

fn track(id: &str, path: &str, duration: i64) -> Track {
    Track {
        id: id.into(),
        path: Some(PathBuf::from(path)),
        duration_ms: Some(duration),
        source_revision: Some("r1".into()),
        title: Some("Song".into()),
        artist: Some("Kino".into()),
        artists: vec!["Kino".into()],
        genre: Some("Rock".into()),
        year: Some(1988),
        ..Track::default()
    }
}

fn unit(seed: usize) -> Vec<f32> {
    let mut v: Vec<f32> = (0..EMBEDDING_DIM)
        .map(|i| ((i * 7 + seed * 13) % 17) as f32 - 8.0)
        .collect();
    crate::audio::l2_normalize_in_place(&mut v);
    v
}

#[test]
fn a_pass_stores_vectors_remembers_invalid_files_and_survives_a_restart() {
    let dir = TempDir::new("lib");
    let tracks = vec![
        track("a", "/m/a.flac", 200_000),
        track("b", "/m/b.mp3", 180_000),
        Track {
            path: None,
            ..track("c", "", 1000)
        },
        track("d", "/m/d.ogg", 5_000),
    ];
    let mut lib = Library::open_dir(dir.path());
    let plan = lib.plan(&tracks);
    let ids: Vec<&str> = plan.to_embed.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "d"]);
    assert_eq!(plan.settled.len(), 1);
    assert_eq!(
        lib.install(&tracks[0], Ok(unit(1))),
        Some(TrackOutcome::Indexed)
    );
    assert!(matches!(
        lib.install(&tracks[1], Err(AudioError::Invalid("broken".into()))),
        Some(TrackOutcome::Failed {
            remembered: true,
            ..
        })
    ));
    assert!(matches!(
        lib.install(
            &tracks[3],
            Err(AudioError::Unavailable {
                detail: "busy".into(),
                track_local: false
            })
        ),
        Some(TrackOutcome::Failed {
            remembered: false,
            ..
        })
    ));
    // A vector the engine refuses (zero norm) is a backend failure, not stored.
    assert!(matches!(
        lib.install(&tracks[3], Ok(vec![0.0; EMBEDDING_DIM])),
        Some(TrackOutcome::Failed {
            error: AudioError::Backend(_),
            ..
        })
    ));
    lib.persist().unwrap();
    // The phone's file names.
    let mut names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    // One segment of rows, one of failures, the manifest that commits them.
    assert_eq!(
        names,
        [
            "smart_index.mnv4-960-clean-a0-fma-v1-p50q4aq.manifest.bin",
            "smart_index.mnv4-960-clean-a0-fma-v1-p50q4aq.s000000.bin",
            "smart_index.mnv4-960-clean-a0-fma-v1-p50q4aq.s000001.bin",
        ]
    );
    let stored = lib.audio_vector("a").unwrap();
    // Normalized once more, then half precision.
    let mut again = unit(1);
    crate::index::index_normalize_in_place(&mut again);
    let halves: Vec<f32> = again.iter().map(|&c| half::round(c)).collect();
    assert_eq!(stored, halves);
    drop(lib);

    let mut lib = Library::open_dir(dir.path());
    assert_eq!(lib.audio_vector("a").unwrap(), {
        // A restart reads the halves and normalizes them again before storing them as halves.
        let mut r = halves.clone();
        crate::index::index_normalize_in_place(&mut r);
        r.iter().map(|&c| half::round(c)).collect::<Vec<_>>()
    });
    assert_eq!(lib.failed_ids(), ["c", "b"]);
    let plan = lib.plan(&tracks);
    let ids: Vec<&str> = plan.to_embed.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["d"]);
    // b changed on disk: its failure is forgotten and it is tried again.
    let mut b2 = tracks[1].clone();
    b2.source_revision = Some("r2".into());
    let library = vec![tracks[0].clone(), b2.clone(), tracks[3].clone()];
    assert_eq!(lib.synchronize(&library, true, None).unwrap(), 0);
    assert!(lib.failed_ids().is_empty());
    let plan = lib.plan(&library);
    let ids: Vec<&str> = plan.to_embed.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["b", "d"]);
    // a's file changed: its vector goes.
    let mut a2 = tracks[0].clone();
    a2.duration_ms = Some(200_001);
    assert_eq!(lib.synchronize(&[a2], true, None).unwrap(), 1);
    assert_eq!(lib.audio_vector("a"), None);
    assert_eq!(lib.counts(), [0, 0, 0, 0, 0]);
}

#[test]
fn a_result_for_a_track_that_changed_meanwhile_is_dropped() {
    let dir = TempDir::new("stale");
    let mut lib = Library::open_dir(dir.path());
    let t = track("a", "/m/a.flac", 200_000);
    lib.plan(std::slice::from_ref(&t));
    let mut moved = t.clone();
    moved.path = Some(PathBuf::from("/m/elsewhere.flac"));
    lib.plan(std::slice::from_ref(&moved));
    assert_eq!(lib.install(&t, Ok(unit(2))), None);
    assert_eq!(
        lib.install(&moved, Ok(unit(2))),
        Some(TrackOutcome::Indexed)
    );
}

#[test]
fn files_written_here_read_back_with_the_phones_layout() {
    let dir = TempDir::new("layout");
    let mut lib = Library::open_dir(dir.path());
    let ts: Vec<Track> = (0..5)
        .map(|i| track(&format!("t{i}"), &format!("/m/{i}.mp3"), 100_000 + i))
        .collect();
    lib.plan(&ts);
    for (i, t) in ts.iter().enumerate() {
        lib.install(t, Ok(unit(i))).unwrap();
    }
    lib.install(&ts[4], Err(AudioError::Invalid("x".into())))
        .unwrap();
    lib.persist().unwrap();
    // A segment is a plain LJIX half file, as the phone's FileIndexStore reads it.
    let mut plain = FileStore::new(
        dir.path(),
        "smart_index.mnv4-960-clean-a0-fma-v1-p50q4aq.s000000.bin",
        true,
    );
    let snap = plain
        .load_snapshot(AUDIO_MODEL_VERSION)
        .unwrap()
        .expect("a readable snapshot");
    let ids: Vec<&str> = snap.rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["t0", "t1", "t2", "t3", "t4"]);
    for r in &snap.rows {
        assert_eq!(Some(&r.vector), lib.audio_vector(&r.id).as_ref());
        let token = r.identity.as_deref().unwrap();
        assert!(token.starts_with("#d1:"), "{token}");
    }
    // t4 has a vector, so its failure is not kept.
    assert!(snap.failed.is_empty());
}

#[test]
fn text_vectors_follow_their_strings() {
    let Ok(model) = std::fs::read(crate::assets::models_dir().join(crate::assets::TEXT_MODEL))
    else {
        eprintln!("note: skipped: no text model");
        return;
    };
    let vocab =
        std::fs::read_to_string(crate::assets::models_dir().join(crate::assets::TEXT_VOCAB))
            .unwrap();
    let encoder = crate::text::TextEncoder::new(&model, &vocab).unwrap();
    let mut session = encoder.session();
    let dir = TempDir::new("text");
    let mut lib = Library::open_dir(dir.path());
    let a = track("a", "/m/a.mp3", 100_000);
    let mut b = track("b", "/m/b.mp3", 100_000);
    b.genre = None;
    b.year = None;
    b.artist = None;
    b.artists.clear();
    assert_eq!(b.text_string(None, true), "");
    assert_eq!(
        lib.index_text(&[a.clone(), b.clone()], &mut session, None),
        2
    );
    assert_eq!(lib.counts()[1..3], [1, 1]);
    let direct = session.encode(&a.text_string(None, true)).unwrap();
    let mut expected = direct.clone();
    crate::index::index_normalize_in_place(&mut expected);
    assert_eq!(lib.text_vector("a").unwrap(), expected);
    lib.persist().unwrap();
    drop(lib);
    let mut lib = Library::open_dir(dir.path());
    assert_eq!(lib.counts()[1..3], [1, 1]);
    // Retagged: both text rows go, the sound side is untouched.
    let mut a2 = a.clone();
    a2.genre = Some("Pop".into());
    lib.synchronize(std::slice::from_ref(&a2), false, None)
        .unwrap();
    assert_eq!(lib.counts()[1..3], [0, 0]);
    assert_eq!(lib.index_text(&[a2], &mut session, None), 2);
}

#[test]
fn energies_come_from_the_stored_halves_and_follow_their_vector() {
    let dir_models = crate::assets::models_dir();
    let Ok(bytes) = std::fs::read(dir_models.join(crate::assets::SEMANTIC_HEAD)) else {
        eprintln!("note: skipped: no semantic head");
        return;
    };
    let head = crate::semantic::SemanticHead::new(&bytes).unwrap();
    let mut session = head.session();
    let dir = TempDir::new("energy");
    let mut lib = Library::open_dir(dir.path());
    let ts: Vec<Track> = (0..3)
        .map(|i| track(&format!("t{i}"), &format!("/m/{i}.mp3"), 100_000))
        .collect();
    lib.plan(&ts);
    for (i, t) in ts.iter().enumerate() {
        lib.install(t, Ok(unit(i + 3))).unwrap();
    }
    lib.persist().unwrap();
    assert_eq!(lib.ensure_energies(&mut session), 3);
    assert_eq!(lib.ensure_energies(&mut session), 0);
    let out = session
        .classify(&[lib.audio_vector("t1").unwrap()])
        .unwrap();
    assert_eq!(lib.energy("t1"), crate::semantic::energy(&out[0]));
    drop(lib);
    let mut lib = Library::open_dir(dir.path());
    assert_eq!(lib.counts()[3], 3);
    // A changed file drops its energy with its vector.
    let mut t1 = ts[1].clone();
    t1.source_revision = Some("r9".into());
    lib.synchronize(&[ts[0].clone(), t1, ts[2].clone()], true, None)
        .unwrap();
    assert_eq!(lib.energy("t1"), None);
    assert_eq!(lib.counts()[3], 2);
    drop(lib);
    assert_eq!(Library::open_dir(dir.path()).counts()[3], 2);
}

struct NoTags;
impl lj_core::TagReader for NoTags {
    fn read(&self, _: &std::path::Path) -> lj_core::Result<lj_core::TagInfo> {
        Ok(lj_core::TagInfo::default())
    }
}

/// The analysis' view of a scan's tracks.
fn of_scan(r: &lj_core::library::ScanResult) -> Vec<Track> {
    r.tracks
        .iter()
        .map(|t| track(&t.id.0, &t.path.to_string_lossy(), 1000))
        .collect()
}

/// An unmounted drive leaves an empty mount point; the folder list's own check (`is_dir`) passed
/// it as readable and every vector of the drive went. The scan's reach keeps them, and a file
/// really deleted beside files still there loses its rows.
#[test]
fn rows_of_an_away_folder_stay_and_rows_of_a_deleted_file_go() {
    let dir = TempDir::new("reach");
    let music = dir.path().join("music");
    let mnt = music.join("mnt");
    std::fs::create_dir_all(&mnt).unwrap();
    std::fs::write(mnt.join("a.flac"), b"x").unwrap();
    std::fs::write(music.join("b.flac"), b"x").unwrap();
    std::fs::write(music.join("c.flac"), b"x").unwrap();
    let cache = dir.path().join("cache");
    let folders = std::slice::from_ref(&music);
    let r1 = lj_core::library::scan(folders, &cache, &NoTags, &mut |_| {});
    let all = of_scan(&r1);
    assert_eq!(all.len(), 3);
    let mut lib = Library::open_dir(&dir.path().join("analysis"));
    lib.plan(&all);
    for (i, t) in all.iter().enumerate() {
        lib.install(t, Ok(unit(i + 1)));
    }
    lib.persist().unwrap();

    // The drive goes (its mount point stays, empty) and c is deleted.
    std::fs::remove_file(mnt.join("a.flac")).unwrap();
    std::fs::remove_file(music.join("c.flac")).unwrap();
    let r2 = lj_core::library::scan(folders, &cache, &NoTags, &mut |_| {});
    let reach = &r2.reach;
    let dropped = lib
        .synchronize_vouched(&of_scan(&r2), &|id| reach.vouches_gone(id), None)
        .unwrap();
    assert_eq!(dropped, 1);
    let id = |name: &str| lj_core::track_key(&music.join(name)).0;
    let (a, b, c) = (&id("mnt/a.flac"), &id("b.flac"), &id("c.flac"));
    assert!(
        lib.audio_vector(a).is_some(),
        "the away drive's analysis stays"
    );
    assert!(lib.audio_vector(b).is_some());
    assert!(
        lib.audio_vector(c).is_none(),
        "a deleted file's analysis goes"
    );
    // And after a restart.
    drop(lib);
    let lib = Library::open_dir(&dir.path().join("analysis"));
    assert!(lib.audio_vector(a).is_some());
}

/// A folder removed from the list on purpose (or a lost list and one folder added): its tracks
/// are outside every folder walked and keep their analysis, as the phone keeps the analysis of a
/// folder it no longer shows; added back, nothing is analysed again.
#[test]
fn rows_outside_the_walked_folders_stay() {
    let dir = TempDir::new("reach-outside");
    let one = dir.path().join("one");
    let two = dir.path().join("two");
    std::fs::create_dir_all(&one).unwrap();
    std::fs::create_dir_all(&two).unwrap();
    std::fs::write(one.join("a.flac"), b"x").unwrap();
    std::fs::write(two.join("b.flac"), b"x").unwrap();
    let cache = dir.path().join("cache");
    let r1 = lj_core::library::scan(&[one.clone(), two.clone()], &cache, &NoTags, &mut |_| {});
    let all = of_scan(&r1);
    let mut lib = Library::open_dir(&dir.path().join("analysis"));
    lib.plan(&all);
    for (i, t) in all.iter().enumerate() {
        lib.install(t, Ok(unit(i + 1)));
    }
    // `one` removed from the list.
    let r2 = lj_core::library::scan(std::slice::from_ref(&two), &cache, &NoTags, &mut |_| {});
    let reach = &r2.reach;
    assert_eq!(
        lib.synchronize_vouched(&of_scan(&r2), &|id| reach.vouches_gone(id), None)
            .unwrap(),
        0
    );
    // Every folder removed: an empty scan vouches for nothing.
    let r3 = lj_core::library::scan(&[], &cache, &NoTags, &mut |_| {});
    let reach = &r3.reach;
    assert_eq!(
        lib.synchronize_vouched(&[], &|id| reach.vouches_gone(id), None)
            .unwrap(),
        0
    );
    let plan = lib.plan(&all);
    assert!(plan.to_embed.is_empty());
}

#[test]
fn a_saved_table_lends_each_rows_parts_as_its_row_holds_them() {
    for half_table in [true, false] {
        let mut table = crate::index::VectorTable::new(EMBEDDING_DIM, half_table);
        let mut identities = IdentityDigests::new();
        for i in 0..9 {
            table.upsert(&format!("t{i}"), &unit(i)).unwrap();
            if i % 3 != 0 {
                identities.put(&format!("t{i}"), &format!("file-{i}"));
            }
        }
        table.remove("t4");
        let rows = TableRows::new(&table, &identities);
        assert_eq!(rows.len(), 8);
        for i in 0..rows.len() {
            let r = rows.row(i);
            assert_eq!(rows.id(i), r.id);
            assert_eq!(rows.identity(i), r.identity);
            assert_eq!(rows.width(i), r.vector.len());
            match rows.halves(i) {
                Some(h) => {
                    assert!(half_table);
                    let widened: Vec<u32> =
                        h.iter().map(|&h| half::to_float(h).to_bits()).collect();
                    let row: Vec<u32> = r.vector.iter().map(|c| c.to_bits()).collect();
                    assert_eq!(widened, row, "{}", r.id);
                }
                None => assert!(!half_table),
            }
        }
    }
}

#[test]
fn every_file_a_table_saves_is_the_one_its_rows_as_floats_save() {
    use crate::store::{SegmentedStore, StoredRow, SEGMENT_BYTES};
    let root = TempDir::new("table-bytes");
    let files = |dir: &Path| -> Vec<(String, Vec<u8>)> {
        let mut names = list_names(dir).unwrap();
        names.sort();
        names
            .into_iter()
            .map(|n| (n.clone(), std::fs::read(dir.join(n)).unwrap()))
            .collect()
    };
    // Halves (the sound table's store), floats in segments and floats in one file.
    for (kind, half_table) in [("halves", true), ("segments", false), ("single", false)] {
        let store_in = |dir: &Path| {
            std::fs::create_dir_all(dir).unwrap();
            let (files, list) = (dir.to_path_buf(), dir.to_path_buf());
            let segment = Box::new(move |name: &str| -> Box<dyn IndexStore + Send> {
                Box::new(FileStore::new(&files, name, half_table))
            });
            let names = Box::new(move || list_names(&list));
            match kind {
                "halves" => SegmentedStore::with_limits("x.bin", segment, names, 8, SEGMENT_BYTES),
                "segments" => SegmentedStore::floats_with_limits(
                    "x.bin",
                    segment,
                    names,
                    8,
                    SEGMENT_BYTES,
                    4_000,
                ),
                _ => SegmentedStore::floats("x.bin", segment, names),
            }
        };
        let (lent, copied) = (
            root.path().join(format!("{kind}-lent")),
            root.path().join(format!("{kind}-copied")),
        );
        let (mut a, mut b) = (store_in(&lent), store_in(&copied));
        let mut table = crate::index::VectorTable::new(EMBEDDING_DIM, half_table);
        let mut identities = IdentityDigests::new();
        let put = |table: &mut crate::index::VectorTable,
                   ids: &mut IdentityDigests,
                   i: usize,
                   by: usize| {
            let id = format!("t{i}");
            let v: Vec<f32> = (0..EMBEDDING_DIM)
                .map(|d| ((i * 37 + d * by) % 101) as f32 - 50.0)
                .collect();
            table.upsert(&id, &v).unwrap();
            if !i.is_multiple_of(4) {
                ids.put(&id, &format!("file-{i}-{by}"));
            }
        };
        for step in [
            "first",
            "appended",
            "replaced",
            "removed",
            "unchanged",
            "reopened",
        ] {
            match step {
                "first" => (0..30).for_each(|i| put(&mut table, &mut identities, i, 7)),
                "appended" => put(&mut table, &mut identities, 30, 7),
                "replaced" => put(&mut table, &mut identities, 11, 13),
                "removed" => {
                    table.remove("t2");
                    identities.remove("t2");
                }
                "reopened" => {
                    // As a new pass: the store learns its segments from the files.
                    (a, b) = (store_in(&lent), store_in(&copied));
                    for s in [&mut a, &mut b] {
                        s.load_rows("v", &mut |_, _, _| {}).unwrap().unwrap();
                    }
                    put(&mut table, &mut identities, 31, 7);
                }
                _ => {}
            }
            let failed = [("gone".to_string(), "#d1:gone".to_string())];
            let rows = TableRows::new(&table, &identities);
            let floats: Vec<StoredRow> = (0..rows.len())
                .map(|i| {
                    let r = rows.row(i);
                    StoredRow {
                        id: r.id.to_string(),
                        vector: r.vector.into_owned(),
                        identity: r.identity.map(std::borrow::Cow::into_owned),
                    }
                })
                .collect();
            a.save_rows("v", &rows, &failed).unwrap();
            b.save_rows("v", &floats, &failed).unwrap();
            let written = files(&lent);
            assert_eq!(written.len() == 1, kind == "single", "{kind}, {step}");
            assert!(written == files(&copied), "{kind}, {step}: other bytes");
        }
    }
}

/// Every table that found no room is written by a later save, and counts as unsaved until then.
#[test]
fn what_a_save_could_not_write_is_unsaved_until_a_later_one_does() {
    use crate::store::file_name_for;
    let dir = TempDir::new("unsaved");
    let mut lib = Library::open_dir(dir.path());
    assert!(!lib.unsaved());
    let t = track("a", "/m/a.flac", 200_000);
    lib.plan(std::slice::from_ref(&t));
    lib.install(&t, Ok(unit(1))).unwrap();
    let row = vec![1.0; TEXT_DIM];
    lib.text.upsert("a", &row).unwrap();
    lib.text_identities.put("a", "text");
    lib.text_dirty = true;
    lib.sem_text.upsert("a", &row).unwrap();
    lib.sem_text_identities.put("a", "sem");
    lib.sem_text_dirty = true;
    let token = lib.audio_identities.token_for("a").unwrap();
    lib.energies.insert("a".into(), 0.5);
    lib.energy_identities.insert("a".into(), token);
    lib.energies_dirty = true;
    // A folder in a file's place: the file cannot be written.
    let audio = file_name_for("smart_index", AUDIO_MODEL_VERSION);
    let blocked = [
        audio.replace(".bin", ".manifest.bin"),
        "smart_text_index.bin".to_string(),
        file_name_for("smart_semantic_text", SEM_TEXT_INDEX_VERSION),
        file_name_for("smart_energy", &energy_version(AUDIO_MODEL_VERSION)),
    ]
    .map(|name| dir.path().join(name));
    for path in &blocked {
        std::fs::create_dir(path).unwrap();
    }
    for path in &blocked {
        assert!(lib.persist().is_err(), "{}", path.display());
        assert!(lib.unsaved(), "{}", path.display());
        std::fs::remove_dir(path).unwrap();
    }
    lib.persist().unwrap();
    assert!(!lib.unsaved());
    assert_eq!(Library::open_dir(dir.path()).counts(), [1, 1, 1, 1, 0]);
}

/// A tag save gives the file another revision and leaves its sound: what was made of it stays.
#[test]
fn what_was_made_of_a_file_is_kept_under_its_revision_after_a_tag_save() {
    let dir = TempDir::new("carry");
    let ts: Vec<Track> = ["a", "b", "bad"]
        .iter()
        .map(|id| track(id, &format!("/m/{id}.mp3"), 100_000))
        .collect();
    let mut lib = Library::open_dir(dir.path());
    lib.plan(&ts);
    lib.install(&ts[0], Ok(unit(1))).unwrap();
    lib.install(&ts[1], Ok(unit(2))).unwrap();
    lib.install(&ts[2], Err(AudioError::Invalid("broken".into())))
        .unwrap();
    for (id, energy) in [("a", 0.25), ("b", 0.5)] {
        let token = lib.audio_identities.token_for(id).unwrap();
        lib.energies.insert(id.into(), energy);
        lib.energy_identities.insert(id.into(), token);
    }
    lib.energies_dirty = true;
    lib.persist().unwrap();
    let rows = [lib.audio_vector("a"), lib.audio_vector("b")];

    let saved: Vec<Track> = ts
        .iter()
        .map(|t| Track {
            source_revision: Some("r3".into()),
            ..t.clone()
        })
        .collect();
    let earlier = ["r2".to_string(), "r1".to_string()];
    // Not under any of these, or of another length: not kept.
    assert!(!lib.carry_over(&saved[0], &earlier[..1]));
    let longer = Track {
        duration_ms: Some(100_001),
        ..saved[0].clone()
    };
    assert!(!lib.carry_over(&longer, &earlier));
    assert!(!lib.unsaved());
    for t in &saved[..2] {
        assert!(lib.carry_over(t, &earlier), "{}", t.id);
        assert!(!lib.carry_over(t, &earlier), "{}: once", t.id);
    }
    // One that failed is tried again.
    assert!(!lib.carry_over(&saved[2], &earlier));
    assert_eq!(lib.synchronize(&saved, true, None).unwrap(), 0);
    assert!(!lib.unsaved());
    // The rows are the same to the bit.
    assert_eq!([lib.audio_vector("a"), lib.audio_vector("b")], rows);
    drop(lib);

    let mut lib = Library::open_dir(dir.path());
    assert_eq!(lib.synchronize(&saved, true, None).unwrap(), 0);
    let again: Vec<String> = (lib.plan(&saved).to_embed.iter())
        .map(|t| t.id.clone())
        .collect();
    assert_eq!(again, ["bad"]);
    assert_eq!((lib.energy("a"), lib.energy("b")), (Some(0.25), Some(0.5)));
    // The file as it was is another one now.
    assert_eq!(lib.synchronize(&ts, true, None).unwrap(), 2);
}
