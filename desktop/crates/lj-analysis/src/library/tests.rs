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
