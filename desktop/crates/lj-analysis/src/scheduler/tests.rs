// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::audio::tests::{tone, write_wav};
use crate::testutil::TempDir;

#[test]
fn the_worker_count_leaves_room_for_playback_and_the_ui() {
    assert_eq!(workers_for(1), 1);
    assert_eq!(workers_for(2), 1);
    assert_eq!(workers_for(4), 2);
    assert_eq!(workers_for(8), 6);
    assert_eq!(workers_for(64), 8);
    assert!(default_workers() >= 1);
}

#[test]
fn memory_caps_the_worker_count() {
    const GIB: u64 = 1 << 30;
    // Unknown memory: the cores decide.
    assert_eq!(workers_within(6, None, 100_000), 6);
    // Plenty: the cores decide.
    assert_eq!(workers_within(8, Some(64 * GIB), 100_000), 8);
    // Half of 2 GiB less the base and 50,000 tracks' share leaves room for some workers only.
    let w = workers_within(8, Some(2 * GIB), 50_000);
    let expected = ((GIB - PASS_BASE_BYTES - 50_000 * TRACK_BYTES) / WORKER_BYTES) as usize;
    assert_eq!(w, expected);
    assert!((1..8).contains(&w), "{w}");
    // Not even room for one: still one.
    assert_eq!(workers_within(8, Some(GIB), 100_000), 1);
    assert_eq!(workers_within(0, Some(GIB), 0), 1);
    // More tracks never mean more workers.
    let mut last = usize::MAX;
    for tracks in (0..200_000).step_by(5_000) {
        let w = workers_within(8, Some(4 * GIB), tracks);
        assert!(w <= last);
        last = w;
    }
}

#[test]
fn a_file_written_while_it_was_analysed_leaves_no_result() {
    let at = |size, mtime_ms| Some(Revision { size, mtime_ms });
    let invalid = || Err(AudioError::Invalid("broken".into()));
    let kept = |r: &Result<Vec<f32>, AudioError>| !matches!(r, Err(AudioError::Unavailable { .. }));
    for result in [Ok(vec![1.0]), invalid()] {
        assert_eq!(of_one_file(result.clone(), at(1, 1), at(1, 1)), result);
        assert_eq!(of_one_file(result.clone(), None, None), result);
        for after in [at(2, 1), at(1, 2), None] {
            assert!(!kept(&of_one_file(result.clone(), at(1, 1), after)));
        }
    }
    let backend = Err(AudioError::Backend("width".into()));
    assert_eq!(of_one_file(backend.clone(), at(1, 1), at(2, 2)), backend);
}

/// Who hears that a track began and ended can hold it to a time: between the two lies every look
/// at its file, which on a dead drive may never end.
#[test]
fn the_file_is_not_looked_at_before_its_start_or_after_its_end() {
    let Some(models) = models() else { return };
    let dir = TempDir::new("looked-at");
    let path = dir.path().join("bad.flac");
    let rubbish = |n: usize| [&b"fLaC\0\0\0\x22"[..], &vec![b'x'; n]].concat();
    for at_start in [true, false] {
        std::fs::write(&path, rubbish(100)).unwrap();
        let track = Track {
            id: "bad".into(),
            path: Some(path.clone()),
            duration_ms: Some(200_000),
            ..Track::default()
        };
        let (file, other) = (path.clone(), rubbish(200));
        let observer = Observer(Arc::new(move |e: TrackEvent<'_>| {
            let now = match e {
                TrackEvent::Started(_) => at_start,
                TrackEvent::Finished(_) => !at_start,
                _ => false,
            };
            if now {
                std::fs::write(&file, &other).unwrap();
            }
        }));
        let data = TempDir::new("looked-at-data");
        let library = Arc::new(Mutex::new(Library::open_dir(data.path())));
        let opts = Options {
            workers: 1,
            observer: Some(observer),
            ..Options::default()
        };
        let p = Analyzer::start(library, models.clone(), vec![track], opts).wait();
        assert_eq!(p.errors.len(), 1);
        let error = &p.errors[0].1;
        assert!(error.starts_with("invalid audio"), "{at_start}: {error}");
    }
}

fn models() -> Option<Models> {
    let dir = crate::assets::models_dir();
    match Models::load(&dir) {
        Ok(m) => Some(m),
        Err(e) => {
            eprintln!("note: skipped: {e}");
            None
        }
    }
}

fn tracks(dir: &Path, n: usize) -> Vec<Track> {
    (0..n)
        .map(|i| {
            let path = dir.join(format!("t{i}.wav"));
            let rate = [44_100, 48_000, 32_000][i % 3];
            write_wav(
                &path,
                rate,
                2,
                (12 + i) * rate as usize,
                tone(rate + i as u32),
            );
            Track {
                id: format!("t{i}"),
                path: Some(path),
                duration_ms: Some((12_000 + i * 1000) as i64),
                source_revision: Some("1".into()),
                title: Some(format!("Song {i}")),
                artist: Some("ABBA".into()),
                artists: vec!["ABBA".into()],
                genre: Some("Pop".into()),
                year: Some(1976),
                ..Track::default()
            }
        })
        .collect()
}

#[test]
fn a_pass_survives_a_corrupt_file_and_stores_what_one_thread_would() {
    let Some(models) = models() else { return };
    let dir = TempDir::new("pass");
    let mut ts = tracks(dir.path(), 5);
    let bad = dir.path().join("bad.flac");
    std::fs::write(
        &bad,
        b"fLaC\0\0\0\x22garbage that is not a stream info block",
    )
    .unwrap();
    ts.insert(
        2,
        Track {
            id: "bad".into(),
            path: Some(bad),
            duration_ms: Some(200_000),
            ..Track::default()
        },
    );
    ts.push(Track {
        id: "gone".into(),
        path: Some(dir.path().join("missing.mp3")),
        duration_ms: Some(100_000),
        ..Track::default()
    });
    let data = TempDir::new("pass-data");
    let library = Arc::new(Mutex::new(Library::open_dir(data.path())));
    let opts = Options {
        workers: 3,
        ..Options::default()
    };
    let pass = Analyzer::start(Arc::clone(&library), models.clone(), ts.clone(), opts);
    let p = pass.wait();
    assert_eq!(p.phase, Phase::Done);
    assert_eq!(
        (p.total, p.done, p.indexed, p.failed),
        (7, 7, 5, 2),
        "{:?}",
        p.errors
    );
    assert_eq!(p.text_added, 2 * 5, "the two tagless tracks have no text");
    assert_eq!(p.energies_added, 5);
    let lib = lock(&library);
    assert_eq!(
        lib.failed_ids(),
        ["bad"],
        "only the file's own failure is remembered"
    );
    // The same vectors as one session on one thread.
    let mut session = models.audio.session();
    for t in ts.iter().filter(|t| t.id.starts_with('t')) {
        let v = session
            .embed(t.path.as_ref().unwrap(), t.duration_ms, &mut || true)
            .unwrap()
            .unwrap();
        let mut stored = v.clone();
        crate::index::index_normalize_in_place(&mut stored);
        let stored: Vec<f32> = stored.iter().map(|&c| crate::half::round(c)).collect();
        assert_eq!(lib.audio_vector(&t.id).unwrap(), stored, "{}", t.id);
    }
    drop(lib);
    // A second pass has nothing to do and does not load anything into the workers.
    let again = Analyzer::start(Arc::clone(&library), models, ts, Options::default()).wait();
    assert_eq!((again.indexed, again.skipped, again.failed), (0, 5, 2));
}

#[test]
fn pause_holds_resume_continues_and_cancel_stops() {
    let Some(models) = models() else { return };
    let dir = TempDir::new("control");
    let ts = tracks(dir.path(), 6);
    let data = TempDir::new("control-data");
    let library = Arc::new(Mutex::new(Library::open_dir(data.path())));
    let opts = Options {
        workers: 2,
        ..Options::default()
    };
    let pass = Analyzer::start(
        Arc::clone(&library),
        models.clone(),
        ts.clone(),
        opts.clone(),
    );
    pass.pause();
    std::thread::sleep(Duration::from_millis(400));
    let held = pass.progress();
    assert!(held.paused);
    std::thread::sleep(Duration::from_millis(400));
    // Nothing moves while paused (a window already running may finish: at most one per worker).
    assert!(pass.progress().indexed <= held.indexed + 2);
    pass.set_playback_active(true);
    pass.resume();
    let done = pass.wait();
    assert_eq!(done.indexed, 6);

    let data = TempDir::new("cancel-data");
    let library = Arc::new(Mutex::new(Library::open_dir(data.path())));
    let pass = Analyzer::start(Arc::clone(&library), models, ts, opts);
    pass.cancel();
    let p = pass.wait();
    assert!(p.cancelled && p.phase == Phase::Done);
    assert!(p.indexed < 6);
    // What was stored is saved.
    let stored = lock(&library).counts()[0];
    drop(library);
    assert_eq!(Library::open_dir(data.path()).counts()[0], stored);
}

#[test]
fn a_track_taken_out_is_left_to_whoever_took_it() {
    let Some(models) = models() else { return };
    let dir = TempDir::new("take-out");
    let ts = tracks(dir.path(), 4);
    let data = TempDir::new("take-out-data");
    let library = Arc::new(Mutex::new(Library::open_dir(data.path())));
    let opts = Options {
        workers: 1,
        ..Options::default()
    };
    let pass = Analyzer::start(Arc::clone(&library), models, ts.clone(), opts);
    pass.pause();
    // The last of the queue: the one worker cannot have begun it.
    assert!(pass.take_out(&ts[3].id));
    assert!(!pass.take_out(&ts[3].id), "only once");
    assert!(!pass.take_out("unknown"));
    pass.resume();
    assert_eq!(pass.wait().indexed, 3);
    assert!(lock(&library).audio_vector(&ts[3].id).is_none());
}

#[test]
fn a_wait_between_two_windows_closes_the_file() {
    let dir = TempDir::new("hold");
    let path = dir.path().join("t.wav");
    write_wav(&path, 32_000, 2, 30 * 32_000, tone(32_000));
    let windows = RefCell::new(TrackWindows::new(&path, SAMPLE_RATE, WINDOW_SAMPLES));
    let (first, second) = (4_000, 10_000);
    windows.borrow_mut().window(first).unwrap();
    assert!(windows.borrow().holds_the_file());
    let shared = Shared {
        control: Mutex::new(Control {
            paused: false,
            playback: false,
            planned: true,
        }),
        wake: Condvar::new(),
        cancelled: AtomicBool::new(false),
        queue: Mutex::new(VecDeque::new()),
        progress: Mutex::new(Progress::default()),
    };
    let opts = Options {
        playback_rest: Duration::from_millis(1),
        ..Options::default()
    };
    // No wait: it stays open for the next window.
    assert!(shared.checkpoint(0, &opts, false, &mut || windows.borrow_mut().release()));
    assert!(windows.borrow().holds_the_file());

    // A rest while music plays closes it, once, before the rest begins (the length of this one
    // is measured from there).
    lock(&shared.control).playback = true;
    let resting = Options {
        playback_rest: Duration::from_millis(100),
        ..Options::default()
    };
    let mut let_go = None;
    assert!(shared.checkpoint(0, &resting, false, &mut || {
        windows.borrow_mut().release();
        assert!(let_go.replace(Instant::now()).is_none(), "let go twice");
    }));
    assert!(let_go.expect("let go").elapsed() >= Duration::from_millis(90));
    assert!(!windows.borrow().holds_the_file());

    // So does a pause; the rest that follows it does not ask again.
    windows.borrow_mut().window(first).unwrap();
    assert!(windows.borrow().holds_the_file());
    lock(&shared.control).paused = true;
    let mut held = 0;
    let go = shared.checkpoint(0, &opts, false, &mut || {
        windows.borrow_mut().release();
        held += 1;
        // Resumed while the worker lets the file go.
        lock(&shared.control).paused = false;
        shared.wake.notify_all();
    });
    assert!(go);
    assert_eq!(held, 1);
    assert!(!windows.borrow().holds_the_file());
    // The next window opens the file again and is the same.
    let again = windows.borrow_mut().window(second).unwrap();
    let fresh = crate::audio::decode_window(&path, second, SAMPLE_RATE, WINDOW_SAMPLES).unwrap();
    assert_eq!(again, fresh);
}
