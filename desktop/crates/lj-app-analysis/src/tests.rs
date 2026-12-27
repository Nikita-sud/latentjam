// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The scheduler and the analysis process's job logic with a fake engine (no models, no child
//! process): the process runs on a thread, and "crashing" is the backend reporting it gone.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lj_analysis::audio::{AudioError, EMBEDDING_DIM};
use lj_analysis::library::{Library, Track};
use lj_analysis::scheduler::{Options, Phase, Progress, TrackEvent};
use lj_analysis::text::ArtistKnowledge;
use lj_core::tag_saves::{Revision, TagSaves};
use lj_platform::power::Power;

use crate::backend::{Backend, Sink, WorkerEvent, WorkerHandle};
use crate::engine::{Engine, Pass};
use crate::protocol::{FromWorker, Job, JobTrack, ToWorker};
use crate::service::{Analysis, Config, FailureReason, FirstRows, State, Status, StopReason};
use crate::worker::{refusal, run_job, serve, Emit, JobEnd, Kept};

// ----- a scratch folder -----

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "lj-app-analysis-{}-{name}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Scratch(p)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// ----- the fake engine -----

/// What the fake saw, across every process the backend started.
#[derive(Default)]
struct Seen {
    prepared: AtomicUsize,
    /// The engine is one that makes text vectors (it makes none here).
    text: AtomicBool,
    started: Mutex<Vec<String>>,
    /// Worker counts of the passes started.
    pass_workers: Mutex<Vec<usize>>,
    /// The most tracks under way at once while playback was said active.
    max_busy_throttled: AtomicUsize,
    throttle_seen: AtomicBool,
    cancels: AtomicUsize,
    /// Pauses the passes took: from then on no track starts until a resume.
    pauses: AtomicUsize,
    /// "Processes" done with their input; they stay while `stays` is set.
    ending: AtomicUsize,
    stays: AtomicBool,
    /// Analysis "processes" whose thread has ended and said so.
    exits: AtomicUsize,
    /// Tracks after which nothing more starts until a cancel, 0 for all of them: a pass that is
    /// to be stopped half way does not end first, however late the test is on a busy machine.
    hold_after: AtomicUsize,
    /// Files named "hang" are read like any other from now on, and so are those named "bad" or
    /// "away".
    unhung: AtomicBool,
    /// `prepare` fails while this is set.
    no_models: AtomicBool,
    /// `prepare` makes a folder of this name: a file of the name can be neither read nor written.
    block: Mutex<Option<PathBuf>>,
}

struct FakeEngine {
    seen: Arc<Seen>,
    /// Per track.
    delay: Duration,
    /// Ends "the process" (the backend reports it gone).
    crash: Arc<dyn Fn() + Send + Sync>,
    /// It has ended: its thread may still be here, and must analyse and save nothing.
    dead: Arc<AtomicBool>,
}

struct Ctl {
    paused: bool,
    playback: bool,
}

struct FakePassShared {
    ctl: Mutex<Ctl>,
    wake: Condvar,
    cancelled: AtomicBool,
    crashed: AtomicBool,
    progress: Mutex<Progress>,
    busy: AtomicUsize,
    queue: Mutex<VecDeque<Track>>,
}

struct FakePass {
    shared: Arc<FakePassShared>,
    thread: Option<std::thread::JoinHandle<()>>,
    seen: Arc<Seen>,
}

fn vector_for(id: &str) -> Vec<f32> {
    let seed = id
        .bytes()
        .fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(u32::from(b)));
    (0..EMBEDDING_DIM)
        .map(|i| ((seed as usize + i * 13) % 97) as f32 / 97.0 + 0.01)
        .collect()
}

impl Engine for FakeEngine {
    fn knowledge(&mut self, _: &Path) -> Option<Arc<ArtistKnowledge>> {
        None
    }
    fn has_head(&self, _: &Path) -> bool {
        false
    }
    fn makes_text(&self) -> bool {
        self.seen.text.load(Ordering::SeqCst)
    }
    fn prepare(&mut self, _: &Path) -> Result<(), String> {
        self.seen.prepared.fetch_add(1, Ordering::SeqCst);
        if let Some(path) = self.seen.block.lock().unwrap().take() {
            std::fs::create_dir_all(path).unwrap();
        }
        if self.seen.no_models.load(Ordering::SeqCst) {
            return Err("no memory (test)".into());
        }
        Ok(())
    }
    fn start(
        &mut self,
        library: Arc<Mutex<Library>>,
        tracks: Vec<Track>,
        opts: Options,
    ) -> Box<dyn Pass> {
        self.seen.pass_workers.lock().unwrap().push(opts.workers);
        let dead = self.dead.load(Ordering::SeqCst);
        let shared = Arc::new(FakePassShared {
            ctl: Mutex::new(Ctl {
                paused: false,
                playback: false,
            }),
            wake: Condvar::new(),
            cancelled: AtomicBool::new(dead),
            crashed: AtomicBool::new(dead),
            progress: Mutex::new(Progress {
                total: tracks.len(),
                phase: Phase::Audio,
                ..Progress::default()
            }),
            busy: AtomicUsize::new(0),
            queue: Mutex::new(VecDeque::new()),
        });
        // A song asked for first is a pass of its own: `hold_after` does not hold it.
        let one = tracks.len() == 1;
        let plan = library.lock().unwrap().plan(&tracks);
        shared.queue.lock().unwrap().extend(plan.to_embed);
        let s = Arc::clone(&shared);
        let seen = Arc::clone(&self.seen);
        let delay = self.delay;
        let crash = Arc::clone(&self.crash);
        let thread = std::thread::spawn(move || {
            {
                let mut p = s.progress.lock().unwrap();
                for (id, o) in &plan.settled {
                    p.done += 1;
                    if let lj_analysis::library::TrackOutcome::Failed { .. } = o {
                        p.failed += 1;
                        p.errors.push((id.clone(), String::new()));
                    } else {
                        p.skipped += 1;
                    }
                }
            }
            let workers: Vec<_> = (0..opts.workers.max(1))
                .map(|w| {
                    let (s, library, seen, crash, opts) = (
                        Arc::clone(&s),
                        Arc::clone(&library),
                        Arc::clone(&seen),
                        Arc::clone(&crash),
                        opts.clone(),
                    );
                    std::thread::spawn(move || loop {
                        // Held while paused, and beyond the first worker while music plays. The
                        // next track is taken and counted as started under the same lock a
                        // pause or a cancel takes: once either has returned, nothing starts.
                        let t = {
                            let mut c = s.ctl.lock().unwrap();
                            let held = || {
                                let n = seen.hold_after.load(Ordering::SeqCst);
                                !one && n > 0 && seen.started.lock().unwrap().len() >= n
                            };
                            while !s.cancelled.load(Ordering::SeqCst)
                                && (c.paused || (c.playback && w >= 1) || held())
                            {
                                if c.playback && w >= 1 && s.queue.lock().unwrap().is_empty() {
                                    return;
                                }
                                c = s.wake.wait_timeout(c, Duration::from_millis(20)).unwrap().0;
                            }
                            if s.cancelled.load(Ordering::SeqCst) {
                                return;
                            }
                            let Some(t) = s.queue.lock().unwrap().pop_front() else {
                                return;
                            };
                            seen.started.lock().unwrap().push(t.id.clone());
                            t
                        };
                        if let Some(o) = &opts.observer {
                            (o.0)(TrackEvent::Started(&t.id));
                        }
                        let busy = s.busy.fetch_add(1, Ordering::SeqCst) + 1;
                        if s.ctl.lock().unwrap().playback {
                            seen.throttle_seen.store(true, Ordering::SeqCst);
                            seen.max_busy_throttled.fetch_max(busy, Ordering::SeqCst);
                        }
                        let path = t.path.clone().unwrap_or_default();
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if name.contains("crash") {
                            // The decoder ends the process: no result, no "finished".
                            // Nothing of this "process" goes on: no more tracks, no save.
                            s.crashed.store(true, Ordering::SeqCst);
                            s.cancelled.store(true, Ordering::SeqCst);
                            crash();
                            return;
                        }
                        // A decoder that never answers; only the end of its process ends it.
                        while name.contains("hang")
                            && !seen.unhung.load(Ordering::SeqCst)
                            && !s.cancelled.load(Ordering::SeqCst)
                        {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        // One on a drive that never answers: no cancel reaches it.
                        while name.contains("stuck") && !seen.unhung.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        let until = Instant::now() + delay;
                        while Instant::now() < until && !s.cancelled.load(Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        // A pause in the middle of a file, between two of its windows.
                        let paused = || s.ctl.lock().unwrap().paused;
                        if name.contains("rest") && paused() {
                            s.busy.fetch_sub(1, Ordering::SeqCst);
                            if let Some(o) = &opts.observer {
                                (o.0)(TrackEvent::Resting(&t.id));
                            }
                            while paused() && !s.cancelled.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(2));
                            }
                            if let Some(o) = &opts.observer {
                                (o.0)(TrackEvent::Working(&t.id));
                            }
                            s.busy.fetch_add(1, Ordering::SeqCst);
                        }
                        s.busy.fetch_sub(1, Ordering::SeqCst);
                        if let Some(o) = &opts.observer {
                            (o.0)(TrackEvent::Finished(&t.id));
                        }
                        if s.cancelled.load(Ordering::SeqCst) {
                            return;
                        }
                        let result = if name.contains("bad") && !seen.unhung.load(Ordering::SeqCst)
                        {
                            Err(AudioError::Invalid("broken file".into()))
                        } else if name.contains("away") && !seen.unhung.load(Ordering::SeqCst) {
                            Err(AudioError::Unavailable {
                                detail: "no such file".into(),
                                track_local: false,
                            })
                        } else {
                            Ok(vector_for(&t.id))
                        };
                        let outcome = library.lock().unwrap().install(&t, result);
                        let mut p = s.progress.lock().unwrap();
                        p.done += 1;
                        match outcome {
                            Some(lj_analysis::library::TrackOutcome::Indexed) => p.indexed += 1,
                            Some(lj_analysis::library::TrackOutcome::Failed { error, .. }) => {
                                p.failed += 1;
                                p.errors.push((t.id.clone(), error.to_string()));
                            }
                            _ => {}
                        }
                    })
                })
                .collect();
            for w in workers {
                let _ = w.join();
            }
            if s.crashed.load(Ordering::SeqCst) {
                // What a process held goes with it: its thread, still here, has nothing to save.
                let nowhere = std::env::temp_dir().join("lj-app-analysis-no-such-folder");
                *library.lock().unwrap() = Library::open_dir(&nowhere);
            } else {
                let _ = library.lock().unwrap().persist();
            }
            s.progress.lock().unwrap().phase = Phase::Done;
        });
        Box::new(FakePass {
            shared,
            thread: Some(thread),
            seen: Arc::clone(&self.seen),
        })
    }
}

impl Pass for FakePass {
    fn pause(&self) {
        self.shared.ctl.lock().unwrap().paused = true;
        self.shared.progress.lock().unwrap().paused = true;
        self.seen.pauses.fetch_add(1, Ordering::SeqCst);
    }
    fn resume(&self) {
        self.shared.ctl.lock().unwrap().paused = false;
        self.shared.progress.lock().unwrap().paused = false;
        self.shared.wake.notify_all();
    }
    fn set_playback_active(&self, active: bool) {
        self.shared.ctl.lock().unwrap().playback = active;
        self.shared.wake.notify_all();
    }
    fn cancel(&self) {
        {
            let _c = self.shared.ctl.lock().unwrap();
            self.shared.cancelled.store(true, Ordering::SeqCst);
        }
        self.seen.cancels.fetch_add(1, Ordering::SeqCst);
        self.shared.wake.notify_all();
    }
    fn take_out(&self, id: &str) -> bool {
        let mut queue = self.shared.queue.lock().unwrap();
        let at = queue.iter().position(|t| t.id == id);
        at.and_then(|at| queue.remove(at)).is_some()
    }
    fn progress(&self) -> Progress {
        self.shared.progress.lock().unwrap().clone()
    }
    fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }
    fn wait(mut self: Box<Self>) -> Progress {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.progress()
    }
}

// ----- the analysis process on a thread -----

#[derive(Clone)]
struct InProcess {
    seen: Arc<Seen>,
    delay: Duration,
    spawned: Arc<AtomicUsize>,
}

struct ThreadHandle {
    tx: Option<Sender<Option<ToWorker>>>,
    dead: Arc<AtomicBool>,
    sink: Arc<Mutex<Sink>>,
}

impl WorkerHandle for ThreadHandle {
    fn send(&mut self, message: &ToWorker) -> std::io::Result<()> {
        if self.dead.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("gone"));
        }
        self.tx
            .as_ref()
            .ok_or_else(|| std::io::Error::other("closed"))?
            .send(Some(message.clone()))
            .map_err(|_| std::io::Error::other("gone"))
    }
    fn close(&mut self) {
        self.tx = None;
    }
    fn kill(&mut self) {
        self.tx = None;
        if !self.dead.swap(true, Ordering::SeqCst) {
            (self.sink.lock().unwrap())(WorkerEvent::Exited { clean: false });
        }
    }
}

impl Backend for InProcess {
    fn spawn(&mut self, sink: Sink) -> std::io::Result<Box<dyn WorkerHandle>> {
        self.spawned.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel::<Option<ToWorker>>();
        let dead = Arc::new(AtomicBool::new(false));
        let sink = Arc::new(Mutex::new(sink));
        let emit: Emit = {
            let (dead, sink) = (Arc::clone(&dead), Arc::clone(&sink));
            Arc::new(move |m: &FromWorker| {
                if !dead.load(Ordering::SeqCst) {
                    if std::env::var_os("LJ_TEST_TRACE").is_some() {
                        eprintln!("<- {m:?}");
                    }
                    (sink.lock().unwrap())(WorkerEvent::Message(m.clone()));
                }
            })
        };
        let crash: Arc<dyn Fn() + Send + Sync> = {
            let (dead, sink) = (Arc::clone(&dead), Arc::clone(&sink));
            Arc::new(move || {
                if !dead.swap(true, Ordering::SeqCst) {
                    (sink.lock().unwrap())(WorkerEvent::Exited { clean: false });
                }
            })
        };
        let mut engine = FakeEngine {
            seen: Arc::clone(&self.seen),
            delay: self.delay,
            crash,
            dead: Arc::clone(&dead),
        };
        let (d, s, seen) = (Arc::clone(&dead), Arc::clone(&sink), Arc::clone(&self.seen));
        std::thread::spawn(move || {
            serve(&rx, &mut engine, &emit);
            seen.ending.fetch_add(1, Ordering::SeqCst);
            while seen.stays.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            if !d.swap(true, Ordering::SeqCst) {
                (s.lock().unwrap())(WorkerEvent::Exited { clean: true });
            }
            seen.exits.fetch_add(1, Ordering::SeqCst);
        });
        Ok(Box::new(ThreadHandle {
            tx: Some(tx),
            dead,
            sink,
        }))
    }
}

// ----- helpers -----

fn write_file(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, name.as_bytes()).unwrap();
    p
}

fn core_track(path: &Path, mtime_ms: i64) -> lj_core::Track {
    lj_core::Track {
        id: lj_core::track_key(path),
        path: path.to_path_buf(),
        title: path.file_stem().unwrap().to_string_lossy().into_owned(),
        artists: vec!["Artist".into()],
        credit: None,
        album: None,
        album_artist: None,
        track_number: None,
        disc_number: None,
        year: Some(2001),
        original_year: None,
        genre: Some("Rock".into()),
        duration_ms: 180_000,
        file_size: 100,
        mtime_ms,
        added_ms: mtime_ms,
    }
}

fn library(dir: &Path, names: &[&str]) -> Vec<lj_core::Track> {
    names
        .iter()
        .map(|n| core_track(&write_file(dir, n), 1))
        .collect()
}

struct Rig {
    seen: Arc<Seen>,
    spawned: Arc<AtomicUsize>,
    data: PathBuf,
    analysis: Analysis,
}

fn rig_with(
    data: &Path,
    delay: Duration,
    models: bool,
    power: Arc<Mutex<Option<Power>>>,
    seen: Arc<Seen>,
) -> Rig {
    rig_limited(data, delay, models, power, seen, crate::limit::TRACK_LIMIT)
}

fn rig_limited(
    data: &Path,
    delay: Duration,
    models: bool,
    power: Arc<Mutex<Option<Power>>>,
    seen: Arc<Seen>,
    limit: Duration,
) -> Rig {
    rig_tuned(data, delay, power, seen, |c| {
        c.models_dir = c.models_dir.take().filter(|_| models);
        c.track_limit = limit;
    })
}

fn rig_tuned(
    data: &Path,
    delay: Duration,
    power: Arc<Mutex<Option<Power>>>,
    seen: Arc<Seen>,
    tune: impl FnOnce(&mut Config),
) -> Rig {
    let spawned = Arc::new(AtomicUsize::new(0));
    let backend = InProcess {
        seen: Arc::clone(&seen),
        delay,
        spawned: Arc::clone(&spawned),
    };
    let mut config = Config {
        data_dir: data.to_path_buf(),
        models_dir: Some(data.join("models")),
        backend: Box::new(backend),
        workers: 3,
        memory: None,
        power: Box::new(move || *power.lock().unwrap()),
        power_every: Duration::from_millis(30),
        linger: Duration::from_millis(300),
        restart_delay: Duration::from_millis(20),
        save_every_ms: None,
        track_limit: crate::limit::TRACK_LIMIT,
    };
    tune(&mut config);
    Rig {
        seen,
        spawned,
        data: data.to_path_buf(),
        analysis: Analysis::start(config),
    }
}

fn rig(data: &Path, delay: Duration) -> Rig {
    rig_with(
        data,
        delay,
        true,
        Arc::new(Mutex::new(None)),
        Arc::new(Seen::default()),
    )
}

/// How long a test waits for the scheduler or the pass before it fails: the time after which
/// cargo's test runner reports a test as running too long. The waits seen on a laptop are well
/// under a second; a slow or busy machine may take many times that and still pass.
const SLOW_MACHINE: Duration = Duration::from_secs(60);

/// Returns once `done` holds, at most [`SLOW_MACHINE`].
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + SLOW_MACHINE;
    while !done() {
        assert!(Instant::now() < until, "waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_for(a: &Analysis, what: &str, ok: impl Fn(&Status) -> bool) -> Status {
    let until = Instant::now() + SLOW_MACHINE;
    loop {
        let s = a.status();
        if ok(&s) {
            return s;
        }
        assert!(Instant::now() < until, "waiting for {what}: {s:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn job(data: &Path, tracks: &[lj_core::Track], hidden: &[&str], prune: bool) -> Job {
    Job {
        data_dir: data.to_string_lossy().into_owned(),
        models_dir: data.join("models").to_string_lossy().into_owned(),
        tracks: tracks
            .iter()
            .map(|t| {
                let name = t.path.file_name().unwrap().to_string_lossy().into_owned();
                JobTrack::from_track(t, hidden.contains(&name.as_str()))
            })
            .collect(),
        prune: prune.into(),
        alone: Vec::new(),
        give_up: Vec::new(),
        retry: Vec::new(),
        workers: 2,
        paused: false,
        throttled: false,
        save_every_ms: None,
        track_limit_ms: 90_000,
    }
}

/// Runs one job on this thread and returns what the process said.
fn run_one(job: &Job, seen: &Arc<Seen>) -> Vec<FromWorker> {
    let out = Arc::new(Mutex::new(Vec::new()));
    let emit: Emit = {
        let out = Arc::clone(&out);
        Arc::new(move |m: &FromWorker| out.lock().unwrap().push(m.clone()))
    };
    let (_tx, rx): (Sender<Option<ToWorker>>, Receiver<Option<ToWorker>>) = mpsc::channel();
    let mut engine = FakeEngine {
        seen: Arc::clone(seen),
        delay: Duration::from_millis(1),
        crash: Arc::new(|| panic!("no crash here")),
        dead: Arc::default(),
    };
    assert!(matches!(
        run_job(job, &mut Kept::default(), &mut engine, &rx, &emit),
        JobEnd::Finished
    ));
    let v = out.lock().unwrap().clone();
    v
}

fn planned(messages: &[FromWorker]) -> (usize, usize, Vec<String>, usize, usize) {
    messages
        .iter()
        .find_map(|m| match m {
            FromWorker::Planned {
                total,
                analysed,
                failed,
                to_do,
                dropped,
            } => Some((*total, *analysed, failed.clone(), *to_do, *dropped)),
            _ => None,
        })
        .expect("a plan")
}

// ----- the job: the store reconciled with the library -----

/// A song without tags has no text vector and never will: nothing is left to do for it.
#[test]
fn a_song_that_tells_nothing_of_itself_loads_no_models_again() {
    let music = Scratch::new("untold-music");
    let data = Scratch::new("untold-data");
    let seen = Arc::new(Seen::default());
    seen.text.store(true, Ordering::SeqCst);
    let mut tracks = library(&music.0, &["a.mp3"]);
    (tracks[0].artists, tracks[0].year, tracks[0].genre) = (Vec::new(), None, None);
    run_one(&job(&data.0, &tracks, &[], true), &seen);
    let prepared = seen.prepared.load(Ordering::SeqCst);
    assert_eq!(prepared, 1);
    run_one(&job(&data.0, &tracks, &[], true), &seen);
    assert_eq!(seen.prepared.load(Ordering::SeqCst), prepared);
    // One that has an artist is missing its vector.
    tracks[0].artists = vec!["Artist".into()];
    run_one(&job(&data.0, &tracks, &[], true), &seen);
    assert_eq!(seen.prepared.load(Ordering::SeqCst), prepared + 1);
}

#[test]
fn new_changed_and_removed_files_are_reconciled_by_the_file_revision() {
    let music = Scratch::new("sync-music");
    let data = Scratch::new("sync-data");
    let seen = Arc::new(Seen::default());
    let mut tracks = library(&music.0, &["a.mp3", "b.mp3", "c.mp3"]);
    let first = run_one(&job(&data.0, &tracks, &[], true), &seen);
    assert_eq!(planned(&first), (3, 0, vec![], 3, 0));
    assert!(matches!(
        first.last(),
        Some(FromWorker::Done {
            cancelled: false,
            complete: true,
            saved: true
        })
    ));
    assert_eq!(Library::open_dir(&data.0).counts()[0], 3);

    // b's file changed (new modification time), c is gone, d is new.
    tracks[1].mtime_ms = 2;
    tracks.remove(2);
    tracks.extend(library(&music.0, &["d.mp3"]));
    let second = run_one(&job(&data.0, &tracks, &[], true), &seen);
    // a kept; b and d analysed; b's old row and c's row dropped.
    assert_eq!(planned(&second), (3, 1, vec![], 2, 2));
    let lib = Library::open_dir(&data.0);
    let mut ids = lib.audio_ids();
    ids.sort();
    let mut want: Vec<String> = tracks.iter().map(|t| t.id.0.clone()).collect();
    want.sort();
    assert_eq!(ids, want);

    // Nothing changed: nothing to do, and the models are not loaded for it.
    let prepared = seen.prepared.load(Ordering::SeqCst);
    let third = run_one(&job(&data.0, &tracks, &[], true), &seen);
    assert_eq!(planned(&third), (3, 3, vec![], 0, 0));
    assert_eq!(seen.prepared.load(Ordering::SeqCst), prepared);

    // A folder that could not be read (an incomplete list): rows of tracks not listed stay.
    let fewer = &tracks[..1];
    let fourth = run_one(&job(&data.0, fewer, &[], false), &seen);
    assert_eq!(planned(&fourth).4, 0);
    assert_eq!(Library::open_dir(&data.0).counts()[0], 3);
}

#[test]
fn hidden_tracks_keep_their_analysis_and_are_not_analysed() {
    let music = Scratch::new("hidden-music");
    let data = Scratch::new("hidden-data");
    let seen = Arc::new(Seen::default());
    let tracks = library(&music.0, &["a.mp3", "b.mp3"]);
    run_one(&job(&data.0, &tracks, &[], true), &seen);
    let more = [tracks.clone(), library(&music.0, &["c.mp3"])].concat();
    let m = run_one(&job(&data.0, &more, &["b.mp3", "c.mp3"], true), &seen);
    // Shown: a only; b keeps its row; c (hidden, new) is not analysed.
    assert_eq!(planned(&m), (1, 1, vec![], 0, 0));
    let lib = Library::open_dir(&data.0);
    assert!(lib.audio_vector(&tracks[1].id.0).is_some());
    assert!(lib.audio_vector(&more[2].id.0).is_none());
}

#[test]
fn a_broken_file_is_recorded_with_its_reason_and_skipped_afterwards() {
    let music = Scratch::new("bad-music");
    let data = Scratch::new("bad-data");
    let r = rig(&data.0, Duration::from_millis(2));
    let tracks = library(&music.0, &["a.mp3", "bad.mp3", "c.mp3"]);
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (2, 3));
    assert_eq!(s.failures.len(), 1, "{s:?}");
    assert!(s.failures[0].path.ends_with("bad.mp3"), "{s:?}");
    assert_eq!(s.failures[0].reason, FailureReason::Unusable, "{s:?}");
    drop(r);
    // The next run tries nothing: the failure is remembered (with its reason) until the file
    // changes.
    let seen = Arc::new(Seen::default());
    let r = rig_with(
        &data.0,
        Duration::from_millis(2),
        true,
        Arc::new(Mutex::new(None)),
        Arc::clone(&seen),
    );
    let mut changed = tracks.clone();
    changed[0].mtime_ms = 5; // a changed, so there is a job
    r.analysis.set_library(changed.clone().into(), [], true);
    let s = wait_for(&r.analysis, "done again", |s| s.state == State::Done);
    assert_eq!(s.failures.len(), 1);
    assert_eq!(s.failures[0].reason, FailureReason::Unusable, "{s:?}");
    assert_eq!(*seen.started.lock().unwrap(), vec![changed[0].id.0.clone()]);
}

// ----- the scheduler -----

#[test]
fn pause_holds_resume_continues_and_the_pause_survives_a_restart() {
    let music = Scratch::new("pause-music");
    let data = Scratch::new("pause-data");
    let names: Vec<String> = (0..40).map(|i| format!("t{i:02}.mp3")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let tracks = library(&music.0, &names);
    let r = rig(&data.0, Duration::from_millis(40));
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "running", |s| {
        s.state == State::Running && s.done >= 3
    });
    r.analysis.set_paused(true);
    let paused = wait_for(&r.analysis, "paused", |s| s.state == State::Paused);
    assert_eq!(paused.eta_minutes, None);
    // Once the pass has taken the pause, nothing starts (in-flight tracks finish).
    wait_until("the pass pausing", || {
        r.seen.pauses.load(Ordering::SeqCst) >= 1
    });
    let started = r.seen.started.lock().unwrap().len();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.seen.started.lock().unwrap().len(), started);
    // Quit while paused; the next start stays paused and loads no models.
    r.analysis.shutdown();
    drop(r);
    let stored = Library::open_dir(&data.0).counts()[0];
    assert!((3..40).contains(&stored), "{stored}");
    let seen = Arc::new(Seen::default());
    let r = rig_with(
        &data.0,
        Duration::from_millis(5),
        true,
        Arc::new(Mutex::new(None)),
        Arc::clone(&seen),
    );
    r.analysis.set_library(tracks.clone().into(), [], true);
    // The counts come with the plan, which is made while paused.
    wait_for(&r.analysis, "paused after restart", |s| {
        s.state == State::Paused && s.done == stored
    });
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(seen.prepared.load(Ordering::SeqCst), 0);
    r.analysis.set_paused(false);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (40, 40));
    // Resumed where it stopped: nothing stored before is analysed again.
    assert_eq!(seen.started.lock().unwrap().len(), 40 - stored);
}

#[test]
fn playback_narrows_to_one_worker_and_widens_again() {
    let music = Scratch::new("play-music");
    let data = Scratch::new("play-data");
    let names: Vec<String> = (0..30).map(|i| format!("p{i:02}.mp3")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let tracks = library(&music.0, &names);
    let r = rig(&data.0, Duration::from_millis(30));
    r.analysis.set_playing(true);
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "running", |s| {
        s.state == State::Running && s.done >= 2
    });
    assert_eq!(s.slower, Some(crate::Slower::Playing));
    assert!(r.seen.throttle_seen.load(Ordering::SeqCst));
    assert_eq!(r.seen.max_busy_throttled.load(Ordering::SeqCst), 1);
    r.analysis.set_playing(false);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!(s.slower, None);
    assert_eq!(*r.seen.pass_workers.lock().unwrap(), vec![3]);
}

#[test]
fn quitting_cancels_the_pass_and_keeps_what_was_done() {
    let music = Scratch::new("quit-music");
    let data = Scratch::new("quit-data");
    let names: Vec<String> = (0..50).map(|i| format!("q{i:02}.mp3")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let tracks = library(&music.0, &names);
    let r = rig(&data.0, Duration::from_millis(30));
    r.seen.hold_after.store(20, Ordering::SeqCst);
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "running", |s| s.done >= 4);
    let t = Instant::now();
    r.analysis.shutdown();
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(r.seen.cancels.load(Ordering::SeqCst) >= 1);
    let stored = Library::open_dir(&r.data).counts()[0];
    assert!((4..50).contains(&stored), "{stored}");
}

#[test]
fn a_file_that_ends_the_process_is_tried_alone_then_given_up() {
    let music = Scratch::new("crash-music");
    let data = Scratch::new("crash-data");
    let names: Vec<String> = (0..12)
        .map(|i| {
            if i == 5 {
                "crash.mp3".into()
            } else {
                format!("c{i:02}.mp3")
            }
        })
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let tracks = library(&music.0, &names);
    let r = rig(&data.0, Duration::from_millis(5));
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (11, 12), "{s:?}");
    assert_eq!(s.failures.len(), 1);
    assert!(s.failures[0].path.ends_with("crash.mp3"));
    assert_eq!(s.failures[0].reason, FailureReason::Skipped);
    // Three processes: the first crashed with the file among others under way, the second ran
    // the suspects alone (one worker) and crashed on it, the third gave it up.
    assert_eq!(r.spawned.load(Ordering::SeqCst), 3);
    let workers = r.seen.pass_workers.lock().unwrap().clone();
    assert_eq!(workers[1], 1, "{workers:?}");
    // Remembered: a later run does not try it again.
    drop(r);
    let seen = Arc::new(Seen::default());
    let r = rig_with(
        &data.0,
        Duration::from_millis(1),
        true,
        Arc::new(Mutex::new(None)),
        Arc::clone(&seen),
    );
    let mut changed = tracks.clone();
    changed[0].mtime_ms = 9;
    r.analysis.set_library(changed.clone().into(), [], true);
    let s = wait_for(&r.analysis, "done again", |s| s.state == State::Done);
    assert_eq!(s.failures.len(), 1);
    assert!(!seen
        .started
        .lock()
        .unwrap()
        .iter()
        .any(|id| id.ends_with("crash.mp3")));
}

#[test]
fn without_models_nothing_starts_and_the_status_says_so() {
    let music = Scratch::new("nomodels-music");
    let data = Scratch::new("nomodels-data");
    let r = rig_with(
        &data.0,
        Duration::from_millis(1),
        false,
        Arc::new(Mutex::new(None)),
        Arc::new(Seen::default()),
    );
    assert_eq!(r.analysis.status().state, State::NoModels);
    r.analysis
        .set_library(library(&music.0, &["a.mp3"]).into(), [], true);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.analysis.status().state, State::NoModels);
    assert_eq!(r.spawned.load(Ordering::SeqCst), 0);
}

#[test]
fn an_unchanged_library_after_a_finished_pass_starts_no_process() {
    let music = Scratch::new("same-music");
    let data = Scratch::new("same-data");
    let tracks = library(&music.0, &["a.mp3", "b.mp3"]);
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "done", |s| s.state == State::Done);
    drop(r);
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (2, 2));
    assert_eq!(r.spawned.load(Ordering::SeqCst), 0);
}

#[test]
fn a_watcher_hears_the_status_now_and_each_change_until_done() {
    let music = Scratch::new("watch-music");
    let data = Scratch::new("watch-data");
    let r = rig(&data.0, Duration::from_millis(1));
    let heard: Arc<Mutex<Vec<State>>> = Arc::new(Mutex::new(Vec::new()));
    {
        let heard = Arc::clone(&heard);
        r.analysis.watch(Box::new(move |s| {
            heard.lock().unwrap().push(s.state.clone())
        }));
    }
    assert_eq!(
        heard.lock().unwrap().first(),
        Some(&State::WaitingForLibrary)
    );
    r.analysis
        .set_library(library(&music.0, &["a.mp3", "b.mp3"]).into(), [], true);
    wait_for(&r.analysis, "done", |s| s.state == State::Done);
    let heard = heard.lock().unwrap().clone();
    assert_eq!(heard.last(), Some(&State::Done));
    assert!(heard.contains(&State::Running), "{heard:?}");
}

#[test]
fn a_watcher_that_answers_false_hears_nothing_more_and_is_dropped() {
    let music = Scratch::new("watch-while-music");
    let data = Scratch::new("watch-while-data");
    let r = rig(&data.0, Duration::from_millis(1));
    let heard = Arc::new(Mutex::new(0usize));
    let kept = Arc::new(());
    {
        let heard = Arc::clone(&heard);
        let kept = Arc::clone(&kept);
        // Heard twice (the status now, then the first change), then it lets go.
        r.analysis.watch_while(Box::new(move |_| {
            let _kept = &kept;
            let mut n = heard.lock().unwrap();
            *n += 1;
            *n < 2
        }));
    }
    r.analysis
        .set_library(library(&music.0, &["a.mp3", "b.mp3"]).into(), [], true);
    wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!(*heard.lock().unwrap(), 2);
    // Dropped: nothing holds what it captured.
    assert_eq!(Arc::strong_count(&kept), 1);
}

#[test]
fn a_nearly_empty_battery_waits_and_power_resumes() {
    let music = Scratch::new("battery-music");
    let data = Scratch::new("battery-data");
    let names: Vec<String> = (0..20).map(|i| format!("b{i:02}.mp3")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let tracks = library(&music.0, &names);
    let power = Arc::new(Mutex::new(Some(Power {
        on_battery: true,
        percent: Some(10),
    })));
    let r = rig_with(
        &data.0,
        Duration::from_millis(20),
        true,
        Arc::clone(&power),
        Arc::new(Seen::default()),
    );
    std::thread::sleep(Duration::from_millis(60));
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "battery wait", |s| {
        s.state == State::WaitingBattery
    });
    assert_eq!(s.done, 0);
    // 18 %: still waiting (resumes above 20 %); plugged in: goes on, slower while on battery only.
    *power.lock().unwrap() = Some(Power {
        on_battery: true,
        percent: Some(18),
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.analysis.status().state, State::WaitingBattery);
    *power.lock().unwrap() = Some(Power {
        on_battery: false,
        percent: Some(18),
    });
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!(s.done, 20);
}

#[test]
fn at_rest_the_scheduler_reads_nothing_on_a_clock() {
    let music = Scratch::new("rest-music");
    let data = Scratch::new("rest-data");
    let seen = Arc::new(Seen::default());
    let reads = Arc::new(AtomicUsize::new(0));
    let spawned = Arc::new(AtomicUsize::new(0));
    let config = Config {
        data_dir: data.0.clone(),
        models_dir: Some(data.0.join("models")),
        backend: Box::new(InProcess {
            seen: Arc::clone(&seen),
            delay: Duration::from_millis(1),
            spawned: Arc::clone(&spawned),
        }),
        workers: 3,
        memory: None,
        power: Box::new({
            let reads = Arc::clone(&reads);
            move || {
                reads.fetch_add(1, Ordering::SeqCst);
                None
            }
        }),
        power_every: Duration::from_millis(30),
        linger: Duration::from_millis(100),
        restart_delay: Duration::from_millis(20),
        save_every_ms: None,
        track_limit: crate::limit::TRACK_LIMIT,
    };
    let analysis = Analysis::start(config);
    analysis.set_library(library(&music.0, &["a.mp3", "b.mp3"]).into(), [], true);
    wait_for(&analysis, "done", |s| s.state == State::Done);
    // The process lingers, then ends.
    wait_until("the process ending", || {
        seen.exits.load(Ordering::SeqCst) >= 1
    });
    // Its end reached the scheduler before an input sent now (one queue, in order); the status
    // the input brings shows it was handled. From then on nothing is due.
    analysis.set_enabled(false);
    wait_for(&analysis, "off", |s| s.state == State::Off);
    let before = reads.load(Ordering::SeqCst);
    assert!(before > 0);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(reads.load(Ordering::SeqCst), before);
    // An input wakes it, and the power supply is read before it is handled.
    analysis.set_playing(true);
    wait_until("a read after an input", || {
        reads.load(Ordering::SeqCst) > before
    });
}

#[test]
fn the_power_line_names_the_supply() {
    use crate::service::power_words;
    assert_eq!(power_words(None), "unknown");
    assert_eq!(
        power_words(Some(Power {
            on_battery: false,
            percent: Some(80),
        })),
        "mains"
    );
    assert_eq!(
        power_words(Some(Power {
            on_battery: true,
            percent: Some(57),
        })),
        "battery 57 %"
    );
    assert_eq!(
        power_words(Some(Power {
            on_battery: true,
            percent: None,
        })),
        "battery"
    );
}

#[test]
fn slower_names_its_reason() {
    use crate::Slower;
    assert_eq!(Slower::of(false, false), None);
    assert_eq!(Slower::of(true, false), Some(Slower::Playing));
    assert_eq!(Slower::of(false, true), Some(Slower::OnBattery));
    assert_eq!(Slower::of(true, true), Some(Slower::PlayingOnBattery));
    // On mains while music plays the log says so, not "playing or on battery".
    assert_eq!(Slower::Playing.log_words(), "slower while music plays");
}

#[test]
fn on_battery_the_pass_is_slower_for_the_battery() {
    let music = Scratch::new("onbat-music");
    let data = Scratch::new("onbat-data");
    let names: Vec<String> = (0..30).map(|i| format!("o{i:02}.mp3")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let tracks = library(&music.0, &names);
    let power = Arc::new(Mutex::new(Some(Power {
        on_battery: true,
        percent: Some(80),
    })));
    let r = rig_with(
        &data.0,
        Duration::from_millis(30),
        true,
        Arc::clone(&power),
        Arc::new(Seen::default()),
    );
    std::thread::sleep(Duration::from_millis(60));
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "running on battery", |s| {
        s.state == State::Running && s.done >= 1
    });
    assert_eq!(s.slower, Some(crate::Slower::OnBattery));
    r.analysis.set_playing(true);
    wait_for(&r.analysis, "playing on battery", |s| {
        s.slower == Some(crate::Slower::PlayingOnBattery) || s.state == State::Done
    });
    *power.lock().unwrap() = Some(Power {
        on_battery: false,
        percent: Some(80),
    });
    wait_for(&r.analysis, "playing on mains", |s| {
        s.slower == Some(crate::Slower::Playing) || s.state == State::Done
    });
}

#[test]
fn smart_off_stops_the_pass_keeps_its_work_and_on_goes_on() {
    let music = Scratch::new("off-music");
    let data = Scratch::new("off-data");
    let names: Vec<String> = (0..50).map(|i| format!("f{i:02}.mp3")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let tracks = library(&music.0, &names);
    let r = rig(&data.0, Duration::from_millis(30));
    r.seen.hold_after.store(20, Ordering::SeqCst);
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "running", |s| s.done >= 4);
    r.analysis.set_enabled(false);
    wait_for(&r.analysis, "off", |s| s.state == State::Off);
    // The service says "off" at once; the process hears of it in its own time.
    wait_until("the cancel", || r.seen.cancels.load(Ordering::SeqCst) >= 1);
    // The process saved what it did and ended; nothing more is analysed while off (a cancel
    // taken starts nothing more).
    wait_until("the saving of what was done", || {
        Library::open_dir(&r.data).counts()[0] > 0
    });
    let stored = Library::open_dir(&r.data).counts()[0];
    let started = r.seen.started.lock().unwrap().len();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(r.seen.started.lock().unwrap().len(), started);
    assert!((4..50).contains(&stored), "{stored}");
    // A new library while off starts nothing either.
    r.analysis.set_library(tracks.clone().into(), [], true);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(r.analysis.status().state, State::Off);
    assert_eq!(r.seen.started.lock().unwrap().len(), started);
    // On: the pass goes on from what is stored.
    r.seen.hold_after.store(0, Ordering::SeqCst);
    r.analysis.set_enabled(true);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (50, 50));
}

#[test]
fn smart_off_from_the_start_analyses_nothing() {
    let music = Scratch::new("off0-music");
    let data = Scratch::new("off0-data");
    let tracks = library(&music.0, &["a.mp3", "b.mp3"]);
    let r = rig(&data.0, Duration::from_millis(5));
    r.analysis.set_enabled(false);
    r.analysis.set_library(tracks.into(), [], true);
    wait_for(&r.analysis, "off", |s| s.state == State::Off);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(r.spawned.load(Ordering::SeqCst), 0);
    // Switched on and off quickly: what runs in the end follows the last word.
    r.analysis.set_enabled(true);
    r.analysis.set_enabled(false);
    r.analysis.set_enabled(true);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!(s.done, 2);
}

/// "Rebuild SMART analysis": a pass under way is ended first, the stored analysis and the
/// failures remembered for it go, nothing else in the folder does, and the whole library is
/// analysed again, unpaused.
#[test]
fn rebuild_deletes_the_analysis_and_analyses_everything_again() {
    let music = Scratch::new("rebuild-music");
    let data = Scratch::new("rebuild-data");
    let names: Vec<String> = (0..30).map(|i| format!("f{i:02}.mp3")).collect();
    let mut names: Vec<&str> = names.iter().map(String::as_str).collect();
    names.push("bad.mp3");
    let tracks = library(&music.0, &names);
    // Files of the listener's that sit beside the analysis.
    let keep = [
        "listening_history.log",
        "smart_impressions.log",
        "smart_exclusions.txt",
    ];
    for k in keep {
        std::fs::write(data.0.join(k), "kept\n").unwrap();
    }
    let r = rig(&data.0, Duration::from_millis(2));
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.failures.len()), (30, 1));
    let before = r.seen.started.lock().unwrap().len();

    // Idle (no pass under way): deleted at once, analysed again from nothing.
    r.analysis.rebuild().unwrap();
    let s = wait_for(&r.analysis, "done again", |s| {
        s.state == State::Done && r.seen.started.lock().unwrap().len() >= before + 30
    });
    assert_eq!((s.done, s.total), (30, 31), "{s:?}");
    for k in keep {
        assert_eq!(
            std::fs::read_to_string(data.0.join(k)).unwrap(),
            "kept\n",
            "{k}"
        );
    }

    // Under way and paused: the process ends first, the pause goes with the rebuild.
    let r = {
        drop(r);
        rig(&data.0, Duration::from_millis(40))
    };
    let mut changed = tracks.clone();
    for t in changed.iter_mut() {
        t.mtime_ms += 7;
    }
    r.analysis.set_library(changed.into(), [], true);
    wait_for(&r.analysis, "running", |s| s.done >= 2);
    r.analysis.set_paused(true);
    wait_for(&r.analysis, "paused", |s| s.state == State::Paused);
    let cancels = r.seen.cancels.load(Ordering::SeqCst);
    r.analysis.rebuild().unwrap();
    assert!(r.seen.cancels.load(Ordering::SeqCst) > cancels);
    let s = wait_for(&r.analysis, "running again", |s| {
        matches!(
            s.state,
            State::Running | State::Syncing | State::Loading | State::Done
        )
    });
    assert_ne!(s.state, State::Paused);
    let s = wait_for(&r.analysis, "done after the rebuild", |s| {
        s.state == State::Done
    });
    assert_eq!(s.done, 30, "{s:?}");
}

// ----- an analysis program of another build -----

/// A backend whose processes are of another build than the app: each refuses at its start, as
/// `worker_main` does, and ends.
struct OtherBuild {
    spawned: Arc<AtomicUsize>,
}

struct Gone;

impl WorkerHandle for Gone {
    fn send(&mut self, _: &ToWorker) -> std::io::Result<()> {
        Err(std::io::Error::other("gone"))
    }
    fn close(&mut self) {}
    fn kill(&mut self) {}
}

impl Backend for OtherBuild {
    fn spawn(&mut self, sink: Sink) -> std::io::Result<Box<dyn WorkerHandle>> {
        self.spawned.fetch_add(1, Ordering::SeqCst);
        let sink = Arc::new(Mutex::new(sink));
        std::thread::spawn(move || {
            let emit: Emit = {
                let sink = Arc::clone(&sink);
                Arc::new(move |m: &FromWorker| {
                    (sink.lock().unwrap())(WorkerEvent::Message(m.clone()));
                })
            };
            let code = refusal(Some("0.0.0-older 1:1"), None, &emit);
            assert!(code.is_some());
            (sink.lock().unwrap())(WorkerEvent::Exited { clean: false });
        });
        Ok(Box::new(Gone))
    }
}

#[test]
fn a_process_of_the_same_build_is_not_refused() {
    let said = Arc::new(Mutex::new(Vec::new()));
    let emit: Emit = {
        let said = Arc::clone(&said);
        Arc::new(move |m: &FromWorker| said.lock().unwrap().push(m.clone()))
    };
    let exe = std::env::current_exe().unwrap();
    let app = crate::protocol::build_identity(Some(&exe));
    assert!(refusal(Some(&app), Some(&exe), &emit).is_none());
    assert!(said.lock().unwrap().is_empty());
    assert!(refusal(None, Some(&exe), &emit).is_some());
    assert!(matches!(
        said.lock().unwrap().as_slice(),
        [FromWorker::OtherBuild { .. }]
    ));
}

/// The program was updated while the app ran: the new analysis program refuses the old app, and
/// the app stops the analysis with the reason instead of starting it again and again.
#[test]
fn an_analysis_program_of_another_build_stops_the_analysis_once() {
    let music = Scratch::new("otherbuild-music");
    let data = Scratch::new("otherbuild-data");
    std::fs::create_dir_all(data.0.join("models")).unwrap();
    let spawned = Arc::new(AtomicUsize::new(0));
    let config = Config {
        data_dir: data.0.clone(),
        models_dir: Some(data.0.join("models")),
        backend: Box::new(OtherBuild {
            spawned: Arc::clone(&spawned),
        }),
        workers: 1,
        memory: None,
        power: Box::new(|| None),
        power_every: Duration::from_millis(30),
        linger: Duration::from_millis(300),
        restart_delay: Duration::from_millis(20),
        save_every_ms: None,
        track_limit: crate::limit::TRACK_LIMIT,
    };
    let analysis = Analysis::start(config);
    let tracks = library(&music.0, &["a.mp3", "b.mp3"]);
    analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&analysis, "the refusal", |s| {
        s.state == State::Stopped(StopReason::Updated)
    });
    // Many restart delays later: no second process, the same reason.
    std::thread::sleep(Duration::from_millis(300));
    analysis.set_library(tracks.into(), [], true);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(spawned.load(Ordering::SeqCst), 1);
    assert_eq!(analysis.status().state, State::Stopped(StopReason::Updated));
}

/// An analysis process that does as told: `None`: it cannot be started.
struct Fails(Option<fn(Sink)>);

impl Backend for Fails {
    fn spawn(&mut self, sink: Sink) -> std::io::Result<Box<dyn WorkerHandle>> {
        let Some(says) = self.0 else {
            return Err(std::io::Error::other("no such program (test)"));
        };
        std::thread::spawn(move || says(sink));
        Ok(Box::new(Gone))
    }
}

/// Each way the analysis can stop for good gives its kind, not the error's words.
#[test]
fn an_analysis_that_cannot_go_on_says_which_way() {
    let models: fn(Sink) = |mut sink| {
        sink(WorkerEvent::Message(FromWorker::ModelsFailed {
            error: "audio model: truncated (test)".into(),
        }));
        sink(WorkerEvent::Message(FromWorker::Done {
            cancelled: false,
            complete: false,
            saved: true,
        }));
    };
    let crash: fn(Sink) = |mut sink| sink(WorkerEvent::Exited { clean: false });
    for (name, says, reason) in [
        ("start", None, StopReason::NotStarted),
        ("models", Some(models), StopReason::Models),
        ("crash", Some(crash), StopReason::Crashes),
    ] {
        let music = Scratch::new(&format!("stops-{name}-music"));
        let data = Scratch::new(&format!("stops-{name}-data"));
        std::fs::create_dir_all(data.0.join("models")).unwrap();
        let analysis = Analysis::start(Config {
            data_dir: data.0.clone(),
            models_dir: Some(data.0.join("models")),
            backend: Box::new(Fails(says)),
            workers: 1,
            memory: None,
            power: Box::new(|| None),
            power_every: Duration::from_millis(30),
            linger: Duration::from_millis(300),
            restart_delay: Duration::from_millis(20),
            save_every_ms: None,
            track_limit: crate::limit::TRACK_LIMIT,
        });
        analysis.set_library(library(&music.0, &["a.mp3"]).into(), [], true);
        wait_for(&analysis, name, |s| s.state == State::Stopped(reason));
    }
}

/// What is kept of a failure is the analysis' own words; the kind is read off them, also off
/// those an earlier version kept.
#[test]
fn a_kept_reason_gives_its_kind() {
    let of = |e: AudioError| FailureReason::of(Some(&e.to_string()));
    let unavailable = |track_local| AudioError::Unavailable {
        detail: "invalid audio: gone".into(),
        track_local,
    };
    assert_eq!(of(unavailable(true)), FailureReason::Unreadable);
    assert_eq!(of(unavailable(false)), FailureReason::Unreadable);
    assert_eq!(
        of(AudioError::Invalid("No decoder for this format".into())),
        FailureReason::Unusable
    );
    assert_eq!(
        of(AudioError::Backend("width".into())),
        FailureReason::Other
    );
    assert_eq!(
        FailureReason::of(Some(
            "The analysis stopped on this file twice; it is skipped until the file changes"
        )),
        FailureReason::Skipped
    );
    assert_eq!(FailureReason::of(None), FailureReason::Earlier);
    assert_eq!(
        FailureReason::of(Some("The analysis of this file took too long")),
        FailureReason::TooLong
    );
}

// ----- a track that never ends, and trying again -----

fn limited(data: &Path, seen: &Arc<Seen>) -> Rig {
    rig_limited(
        data,
        Duration::from_millis(5),
        true,
        Arc::new(Mutex::new(None)),
        Arc::clone(seen),
        Duration::from_millis(400),
    )
}

/// The file is marked, the others are all analysed, and "Try again" analyses it once it can be.
#[test]
fn a_file_that_hangs_is_skipped_by_a_new_process_and_can_be_tried_again() {
    let music = Scratch::new("hang-music");
    let data = Scratch::new("hang-data");
    let names: Vec<String> = (0..12)
        .map(|i| match i {
            4 => "hang.mp3".into(),
            7 => "bad.mp3".into(),
            _ => format!("h{i:02}.mp3"),
        })
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let tracks = library(&music.0, &names);
    let seen = Arc::new(Seen::default());
    let r = limited(&data.0, &seen);
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (10, 12), "{s:?}");
    let why = |s: &Status, name: &str| {
        let f = s.failures.iter().find(|f| f.path.ends_with(name));
        f.map(|f| (f.id.clone(), f.reason))
    };
    let (hang, reason) = why(&s, "hang.mp3").expect("listed");
    assert_eq!(reason, FailureReason::TooLong);
    assert_eq!(why(&s, "bad.mp3").unwrap().1, FailureReason::Unusable);
    assert_eq!(r.spawned.load(Ordering::SeqCst), 2);
    let runs = |id: &str| {
        let started = seen.started.lock().unwrap();
        started.iter().filter(|s| *s == id).count()
    };
    assert_eq!(runs(&hang), 1);
    // Remembered over a restart.
    drop(r);
    let r = limited(&data.0, &seen);
    r.analysis.set_library(tracks.into(), [], true);
    let s = wait_for(&r.analysis, "done again", |s| s.state == State::Done);
    assert_eq!(why(&s, "hang.mp3").unwrap().1, FailureReason::TooLong);
    assert_eq!(runs(&hang), 1);
    // One, then all.
    seen.unhung.store(true, Ordering::SeqCst);
    r.analysis.retry_failed(Some(vec![hang.clone()]));
    let s = wait_for(&r.analysis, "the one", |s| {
        s.state == State::Done && s.done == 11
    });
    assert_eq!(s.failures.len(), 1);
    assert_eq!(runs(&hang), 2);
    r.analysis.retry_failed(None);
    let s = wait_for(&r.analysis, "the rest", |s| {
        s.state == State::Done && s.done == 12
    });
    assert!(s.failures.is_empty());
}

/// The library changes while a song is stuck: the song still has its limit, and the new library is
/// analysed without it.
#[test]
fn a_file_that_is_stuck_has_its_limit_when_the_library_changes_too() {
    let music = Scratch::new("stuck-music");
    let data = Scratch::new("stuck-data");
    let all = library(&music.0, &["stuck.mp3", "a.mp3", "b.mp3"]);
    let seen = Arc::new(Seen::default());
    let r = limited(&data.0, &seen);
    /// Lets the stuck thread go before the rig waits for it, on a failure too.
    struct Free(Arc<Seen>);
    impl Drop for Free {
        fn drop(&mut self) {
            self.0.unhung.store(true, Ordering::SeqCst);
        }
    }
    let _free = Free(Arc::clone(&seen));
    r.analysis.set_library(all[..2].to_vec().into(), [], true);
    let stuck = all[0].id.0.clone();
    let until = Instant::now() + Duration::from_secs(20);
    while !seen.started.lock().unwrap().contains(&stuck) {
        assert!(Instant::now() < until, "it never began");
        std::thread::sleep(Duration::from_millis(1));
    }
    r.analysis.set_library(all.clone().into(), [], true);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (2, 3), "{s:?}");
    assert_eq!(s.failures.len(), 1);
    assert_eq!(s.failures[0].id, stuck);
    assert_eq!(s.failures[0].reason, FailureReason::TooLong);
}

/// The app ends the process at a file over its limit, and hears nothing more from it: by then it
/// has the reason of every failure in the files.
#[test]
fn failures_saved_before_the_process_is_ended_were_told_with_their_reason() {
    let music = Scratch::new("told-music");
    let data = Scratch::new("told-data");
    let tracks = library(&music.0, &["bad.mp3", "hang.mp3"]);
    let mut job = job(&data.0, &tracks, &[], true);
    // Over at the first look at the clock, a quarter of a second after the first report; the
    // broken file fails between the two.
    job.track_limit_ms = 100;
    let seen = Arc::new(Seen::default());
    let told = Arc::new(Mutex::new(Vec::<String>::new()));
    let untold = Arc::new(Mutex::new(None::<Vec<String>>));
    let emit: Emit = {
        let (seen, told, untold) = (Arc::clone(&seen), Arc::clone(&told), Arc::clone(&untold));
        let data = data.0.clone();
        Arc::new(move |m: &FromWorker| match m {
            FromWorker::Progress { failed, .. } => {
                let ids = failed.iter().map(|(id, _)| id.clone());
                told.lock().unwrap().extend(ids);
            }
            FromWorker::Overdue { .. } => {
                let mut stored = Library::open_dir(&data).failed_ids();
                stored.retain(|id| !told.lock().unwrap().contains(id));
                untold.lock().unwrap().get_or_insert(stored);
                // Lets the job end.
                seen.unhung.store(true, Ordering::SeqCst);
            }
            _ => {}
        })
    };
    let (_tx, rx) = mpsc::channel::<Option<ToWorker>>();
    let mut engine = FakeEngine {
        seen,
        delay: Duration::from_millis(50),
        crash: Arc::new(|| panic!("no crash here")),
        dead: Arc::default(),
    };
    run_job(&job, &mut Kept::default(), &mut engine, &rx, &emit);
    let untold = untold.lock().unwrap().take();
    assert_eq!(untold, Some(Vec::new()));
}

/// A file that cannot be analysed is back in the list after another try, with its reason.
#[test]
fn a_file_tried_again_in_vain_is_listed_again() {
    let music = Scratch::new("vain-music");
    let data = Scratch::new("vain-data");
    let r = rig(&data.0, Duration::from_millis(1));
    let tracks = library(&music.0, &["a.mp3", "bad.mp3"]);
    let bad = tracks[1].clone();
    r.analysis.set_library(tracks.into(), [], true);
    wait_for(&r.analysis, "done", |s| s.state == State::Done);
    r.analysis.retry_failed(None);
    wait_until("a second try", || starts(&r.seen, &bad) == 2);
    let s = wait_for(&r.analysis, "done again", |s| {
        s.state == State::Done && !s.failures.is_empty()
    });
    assert_eq!(s.failures[0].reason, FailureReason::Unusable);
}

/// A pause of any length is not the file's time.
#[test]
fn a_pause_is_not_counted_as_the_files_time() {
    let music = Scratch::new("rest-music");
    let data = Scratch::new("rest-data");
    let seen = Arc::new(Seen::default());
    // Slow enough that the pause comes while there is work left. The limit is thirty times a file's
    // time, for a busy machine that lets a process wait; the pause is longer than the limit.
    // The process stays through the pause.
    let r = rig_tuned(
        &data.0,
        Duration::from_millis(100),
        Arc::new(Mutex::new(None)),
        Arc::clone(&seen),
        |c| {
            c.track_limit = Duration::from_secs(3);
            c.linger = Duration::from_secs(600);
        },
    );
    let names: Vec<String> = (0..60).map(|i| format!("rest{i:02}.mp3")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    r.analysis
        .set_library(library(&music.0, &names).into(), [], true);
    wait_for(&r.analysis, "work", |s| s.done > 2);
    r.analysis.set_paused(true);
    wait_for(&r.analysis, "the pause", |s| s.state == State::Paused);
    std::thread::sleep(Duration::from_millis(4500));
    r.analysis.set_paused(false);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.failures.len()), (60, 0));
    assert_eq!(r.spawned.load(Ordering::SeqCst), 1);
}

/// A drive that does not answer stops the pass after three files; trying again goes on.
#[test]
fn three_files_in_a_row_that_hang_stop_the_analysis_until_it_is_tried_again() {
    let music = Scratch::new("dead-music");
    let data = Scratch::new("dead-data");
    let names: Vec<String> = (0..9).map(|i| format!("hang{i}.mp3")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let seen = Arc::new(Seen::default());
    let r = limited(&data.0, &seen);
    r.analysis
        .set_library(library(&music.0, &names).into(), [], true);
    let stopped = State::Stopped(StopReason::NoAnswer);
    let s = wait_for(&r.analysis, "the stop", |s| s.state == stopped);
    assert_eq!(s.failures.len(), 3, "{s:?}");
    assert_eq!(r.spawned.load(Ordering::SeqCst), 3);
    seen.unhung.store(true, Ordering::SeqCst);
    r.analysis.try_again();
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.failures.len()), (6, 3));
    r.analysis.retry_failed(None);
    wait_for(&r.analysis, "all", |s| s.done == 9);
}

/// Models that could not be loaded (no memory, say) are loaded by "Try again" once they can be.
#[test]
fn trying_again_loads_the_models_again() {
    let music = Scratch::new("again-music");
    let data = Scratch::new("again-data");
    let seen = Arc::new(Seen::default());
    seen.no_models.store(true, Ordering::SeqCst);
    let r = limited(&data.0, &seen);
    r.analysis
        .set_library(library(&music.0, &["a.mp3"]).into(), [], true);
    let stopped = State::Stopped(StopReason::Models);
    wait_for(&r.analysis, "the stop", |s| s.state == stopped);
    r.analysis.try_again();
    wait_until("a second load", || {
        seen.prepared.load(Ordering::SeqCst) == 2
    });
    wait_for(&r.analysis, "the same stop", |s| s.state == stopped);
    seen.no_models.store(false, Ordering::SeqCst);
    r.analysis.try_again();
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!(s.done, 1);
}

// ----- a note after the app is gone -----

const NOTE_CHILD_ENV: &str = "LJ_ANALYSIS_TEST_NOTE_CHILD";

/// Not a test of its own: the process the test below starts, whose standard error is broken by
/// the time it writes there.
#[test]
fn note_child_entry() {
    if std::env::var_os(NOTE_CHILD_ENV).is_none() {
        return;
    }
    // The other end is closed once the parent says so.
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).unwrap();
    crate::worker::note("no one takes this");
}

/// The app ended without closing the analysis process down, so the pipe its notes go to is
/// broken: a note is lost, and the process goes on to save its work instead of panicking.
#[test]
fn a_note_no_one_takes_does_not_end_the_process() {
    use std::process::{Command, Stdio};
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::note_child_entry", "--nocapture"])
        .env(NOTE_CHILD_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stderr.take());
    drop(child.stdin.take());
    assert!(child.wait().unwrap().success());
}

// ----- a song asked for first -----

/// Asks for `t`; the answer comes on the channel.
fn ask_first(r: &Rig, t: &lj_core::Track) -> Receiver<Option<FirstRows>> {
    let (tx, rx) = mpsc::channel();
    let reply = Box::new(move |rows| drop(tx.send(rows)));
    r.analysis.analyse_first(t.clone(), reply);
    rx
}

fn answer_of(rx: &Receiver<Option<FirstRows>>) -> Option<FirstRows> {
    rx.recv_timeout(SLOW_MACHINE).expect("an answer")
}

fn starts(seen: &Seen, t: &lj_core::Track) -> usize {
    let started = seen.started.lock().unwrap();
    started.iter().filter(|id| **id == t.id.0).count()
}

fn many(dir: &Path, n: usize) -> Vec<lj_core::Track> {
    let names: Vec<String> = (0..n).map(|i| format!("s{i:02}.mp3")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    library(dir, &names)
}

/// The track the pass takes last.
fn last_in_order(tracks: &[lj_core::Track]) -> lj_core::Track {
    let mut order: Vec<&lj_core::Track> = tracks.iter().collect();
    crate::order::analysis_order(&mut order, |t| &t.id.0);
    (*order.last().unwrap()).clone()
}

#[test]
fn a_song_asked_for_with_nothing_running_gets_a_process_that_ends_after_it() {
    let music = Scratch::new("first-idle-music");
    let data = Scratch::new("first-idle-data");
    let mut tracks = library(&music.0, &["a.mp3", "b.mp3", "new.mp3", "next.mp3"]);
    let next = tracks.pop().unwrap();
    let new = tracks.pop().unwrap();
    let r = rig(&data.0, Duration::from_millis(5));
    r.analysis.set_library(tracks.into(), [], true);
    wait_for(&r.analysis, "done", |s| s.state == State::Done);
    wait_until("the process ending", || {
        r.seen.exits.load(Ordering::SeqCst) == 1
    });
    let before = r.analysis.status();
    let rows = answer_of(&ask_first(&r, &new)).expect("rows");
    // A warm process takes the next one.
    assert!(answer_of(&ask_first(&r, &next)).is_some());
    assert_eq!(r.spawned.load(Ordering::SeqCst), 2);
    assert_eq!(r.analysis.status(), before, "the pass is what it was");
    wait_until("the process ending again", || {
        r.seen.exits.load(Ordering::SeqCst) == 2
    });
    // What was told is what is stored, and the other rows are still there.
    let lib = Library::open_dir(&data.0);
    assert_eq!(lib.audio_vector(&new.id.0), Some(rows.audio));
    assert_eq!(lib.counts()[0], 4);
    // Asked again, it is not analysed again.
    assert!(answer_of(&ask_first(&r, &new)).is_some());
    assert_eq!(starts(&r.seen, &new), 1);
}

#[test]
fn a_song_asked_for_in_a_pass_goes_ahead_of_it_and_is_counted_once() {
    let music = Scratch::new("first-pass-music");
    let data = Scratch::new("first-pass-data");
    let tracks = many(&music.0, 40);
    let seen = Arc::new(Seen::default());
    seen.hold_after.store(6, Ordering::SeqCst);
    let r = rig_with(
        &data.0,
        Duration::from_millis(5),
        true,
        Arc::new(Mutex::new(None)),
        Arc::clone(&seen),
    );
    r.analysis.set_playing(true);
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "the pass", |s| s.done == 6);
    let last = last_in_order(&tracks);
    assert!(answer_of(&ask_first(&r, &last)).is_some());
    let s = wait_for(&r.analysis, "the count", |s| s.done == 7);
    assert_eq!((s.state, s.total), (State::Running, 40));
    seen.hold_after.store(0, Ordering::SeqCst);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (40, 40));
    assert_eq!(starts(&seen, &last), 1);
    assert_eq!(seen.started.lock().unwrap().len(), 40);
    assert_eq!(r.spawned.load(Ordering::SeqCst), 1);
}

#[test]
fn a_song_asked_for_under_a_pause_is_analysed_and_the_pause_stays() {
    let music = Scratch::new("first-pause-music");
    let data = Scratch::new("first-pause-data");
    let tracks = many(&music.0, 20);
    let r = rig(&data.0, Duration::from_millis(5));
    let done = 4;
    r.seen.hold_after.store(done, Ordering::SeqCst);
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "running", |s| s.done == done);
    r.analysis.set_paused(true);
    wait_until("the pass pausing", || {
        r.seen.pauses.load(Ordering::SeqCst) >= 1
    });
    r.seen.hold_after.store(0, Ordering::SeqCst);
    let last = last_in_order(&tracks);
    assert!(answer_of(&ask_first(&r, &last)).is_some());
    let s = wait_for(&r.analysis, "the count", |s| s.done == done + 1);
    assert_eq!(s.state, State::Paused);
    drop(r);

    // Paused from the start, before a model is loaded; a low battery is the same wait.
    let r = rig(&data.0, Duration::from_millis(5));
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "paused again", |s| {
        s.state == State::Paused && s.done == done + 1
    });
    assert_eq!(r.seen.prepared.load(Ordering::SeqCst), 0);
    let stored = Library::open_dir(&data.0);
    let other = tracks
        .iter()
        .find(|t| stored.audio_vector(&t.id.0).is_none())
        .unwrap();
    assert!(answer_of(&ask_first(&r, other)).is_some());
    let s = wait_for(&r.analysis, "the count again", |n| n.done == s.done + 1);
    assert_eq!(s.state, State::Paused);
    r.analysis.set_paused(false);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (20, 20));
    assert_eq!(starts(&r.seen, other), 1);
}

#[test]
fn a_song_asked_for_on_a_low_battery_is_analysed_and_the_wait_stays() {
    let music = Scratch::new("first-battery-music");
    let data = Scratch::new("first-battery-data");
    let tracks = many(&music.0, 5);
    let low = Some(Power {
        on_battery: true,
        percent: Some(10),
    });
    let r = rig_with(
        &data.0,
        Duration::from_millis(5),
        true,
        Arc::new(Mutex::new(low)),
        Arc::new(Seen::default()),
    );
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "the battery wait", |s| {
        s.state == State::WaitingBattery
    });
    assert!(answer_of(&ask_first(&r, &tracks[0])).is_some());
    let s = wait_for(&r.analysis, "the count", |s| s.done == 1);
    assert_eq!(s.state, State::WaitingBattery);
    assert_eq!(r.seen.started.lock().unwrap().len(), 1);
}

#[test]
fn a_song_that_failed_is_answered_at_once_until_its_file_changes() {
    let music = Scratch::new("first-bad-music");
    let data = Scratch::new("first-bad-data");
    let mut bad = library(&music.0, &["bad.mp3"]).remove(0);
    let r = rig(&data.0, Duration::from_millis(5));
    assert!(answer_of(&ask_first(&r, &bad)).is_none());
    assert_eq!(starts(&r.seen, &bad), 1);
    assert!(answer_of(&ask_first(&r, &bad)).is_none());
    assert_eq!(starts(&r.seen, &bad), 1, "not tried again");
    r.seen.unhung.store(true, Ordering::SeqCst);
    bad.mtime_ms += 1;
    assert!(answer_of(&ask_first(&r, &bad)).is_some());

    // One the pass failed on.
    let mut listed = library(&music.0, &["bad2.mp3", "ok.mp3"]);
    r.seen.unhung.store(false, Ordering::SeqCst);
    r.analysis.set_library(listed.clone().into(), [], true);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!(s.failures.len(), 1);
    let bad2 = listed.remove(0);
    assert!(answer_of(&ask_first(&r, &bad2)).is_none());
    assert_eq!(starts(&r.seen, &bad2), 1);
}

#[test]
fn where_nothing_is_analysed_a_song_asked_for_is_refused_at_once() {
    let music = Scratch::new("first-off-music");
    let data = Scratch::new("first-off-data");
    let track = library(&music.0, &["a.mp3"]).remove(0);
    let power = || Arc::new(Mutex::new(None));
    let seen = Arc::new(Seen::default());
    let r = rig_with(&data.0, Duration::ZERO, false, power(), Arc::clone(&seen));
    assert!(answer_of(&ask_first(&r, &track)).is_none(), "no models");
    drop(r);
    let r = rig_with(&data.0, Duration::ZERO, true, power(), Arc::clone(&seen));
    r.analysis.set_enabled(false);
    assert!(answer_of(&ask_first(&r, &track)).is_none(), "SMART is off");
    r.analysis.set_enabled(true);
    assert_eq!(r.spawned.load(Ordering::SeqCst), 0);
    // The models do not load: said once, and no process is asked again.
    seen.no_models.store(true, Ordering::SeqCst);
    assert!(answer_of(&ask_first(&r, &track)).is_none());
    assert_eq!(
        r.analysis.status().state,
        State::Stopped(StopReason::Models)
    );
    assert!(answer_of(&ask_first(&r, &track)).is_none());
    assert_eq!(seen.prepared.load(Ordering::SeqCst), 1);
    r.analysis.shutdown();
    assert!(answer_of(&ask_first(&r, &track)).is_none(), "ended");
}

/// Off, a rebuild and quitting do not leave anyone waiting for a file that hangs.
#[test]
fn off_a_rebuild_and_quitting_end_the_wait_for_a_song() {
    let music = Scratch::new("first-end-music");
    let data = Scratch::new("first-end-data");
    let track = library(&music.0, &["hang.mp3"]).remove(0);
    let ends: [fn(&Analysis); 3] = [
        |a| a.set_enabled(false),
        |a| a.rebuild().unwrap(),
        |a| a.shutdown(),
    ];
    for end in ends {
        let r = rig(&data.0, Duration::ZERO);
        let answer = ask_first(&r, &track);
        wait_until("the song", || starts(&r.seen, &track) == 1);
        assert!(answer.try_recv().is_err());
        end(&r.analysis);
        assert!(answer_of(&answer).is_none());
        drop(r);
        assert_eq!(Library::open_dir(&data.0).counts()[0], 0);
    }
}

#[test]
fn the_newest_song_asked_for_is_next_and_a_scan_waits_for_the_one_under_way() {
    let music = Scratch::new("first-many-music");
    let data = Scratch::new("first-many-data");
    let tracks = library(&music.0, &["hang.mp3", "b.mp3", "c.mp3", "d.mp3"]);
    let r = rig(&data.0, Duration::from_millis(5));
    let one = ask_first(&r, &tracks[0]);
    wait_until("the first", || starts(&r.seen, &tracks[0]) == 1);
    let two = ask_first(&r, &tracks[1]);
    let three = ask_first(&r, &tracks[2]);
    assert!(answer_of(&two).is_none(), "its turn went to the newer one");
    r.analysis.set_library(tracks.clone().into(), [], true);
    std::thread::sleep(Duration::from_millis(50));
    r.seen.unhung.store(true, Ordering::SeqCst);
    assert!(answer_of(&one).is_some());
    // Begun, or left to the pass that takes it now.
    let _ = answer_of(&three);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (4, 4));
    assert_eq!(starts(&r.seen, &tracks[0]), 1);
    assert_eq!(r.spawned.load(Ordering::SeqCst), 1);
}

#[test]
fn a_song_asked_for_that_ends_the_process_or_hangs_is_given_up() {
    let music = Scratch::new("first-crash-music");
    let data = Scratch::new("first-crash-data");
    let tracks = library(&music.0, &["a.mp3", "crash.mp3", "hang.mp3"]);
    let seen = Arc::new(Seen::default());
    let r = limited(&data.0, &seen);
    // Hidden: no pass takes them.
    let hidden = [tracks[1].id.0.clone(), tracks[2].id.0.clone()];
    r.analysis.set_library(tracks.clone().into(), hidden, true);
    wait_for(&r.analysis, "done", |s| s.state == State::Done);
    for t in &tracks[1..] {
        assert!(answer_of(&ask_first(&r, t)).is_none());
        let again = ask_first(&r, t);
        assert!(answer_of(&again).is_none());
        // The pass after it gives the file up and ends as before.
        wait_until("it given up", || {
            Library::open_dir(&data.0).failed_ids().contains(&t.id.0)
        });
        let s = wait_for(&r.analysis, "done again", |s| s.state == State::Done);
        assert_eq!((s.done, s.total), (1, 1), "{s:?}");
        assert!(answer_of(&ask_first(&r, t)).is_none());
        assert_eq!(starts(&seen, t), 1);
    }
}

// ----- a pass that could not do all its work -----

/// The file the stored sound vectors are found by, in `data`.
fn vectors_file(data: &Path) -> PathBuf {
    let scratch = Scratch::new("names");
    let tracks = library(&scratch.0, &["a.mp3"]);
    run_one(&job(&scratch.0, &tracks, &[], true), &Arc::default());
    let name = std::fs::read_dir(&scratch.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .find(|n| n.starts_with("smart_index") && n.ends_with(".manifest.bin"))
        .unwrap();
    data.join(name)
}

/// A song that could not be read is no finished work: tried again at the next start and the next
/// scan, once each.
#[test]
fn a_song_whose_drive_was_away_is_tried_again_with_the_same_library() {
    let music = Scratch::new("away-music");
    let data = Scratch::new("away-data");
    let tracks = library(&music.0, &["a.mp3", "away.mp3"]);
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.failures.len()), (1, 1));
    assert_eq!(s.failures[0].reason, FailureReason::Unreadable);
    // Tried once: nothing starts by itself for a file that stays away.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(r.spawned.load(Ordering::SeqCst), 1);
    assert_eq!(starts(&r.seen, &tracks[1]), 1);
    drop(r);
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "done again", |s| s.state == State::Done);
    assert_eq!(starts(&r.seen, &tracks[1]), 1, "tried at the next start");
    assert_eq!(starts(&r.seen, &tracks[0]), 0);
    // The drive is back, and the library is scanned again in the same run.
    r.seen.unhung.store(true, Ordering::SeqCst);
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "all", |s| {
        s.state == State::Done && s.done == 2
    });
    assert!(s.failures.is_empty());
    drop(r);
    // Everything is done now: no process.
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis.set_library(tracks.into(), [], true);
    wait_for(&r.analysis, "still done", |s| s.state == State::Done);
    assert_eq!(r.spawned.load(Ordering::SeqCst), 0);
}

/// The stored vectors were cut short after the pass (a disk error, a power cut): the same library
/// is no reason to leave them so.
#[test]
fn a_damaged_analysis_is_repaired_at_the_next_start_with_the_same_library() {
    let music = Scratch::new("cut-music");
    let data = Scratch::new("cut-data");
    let tracks = library(&music.0, &["a.mp3", "b.mp3"]);
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "done", |s| s.state == State::Done);
    drop(r);
    let cut = std::fs::read_dir(&data.0)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with("smart_index") && !name.ends_with(".manifest.bin")
        })
        .unwrap();
    let whole = std::fs::read(&cut).unwrap();
    std::fs::write(&cut, &whole[..whole.len() / 2]).unwrap();
    assert!(Library::open_dir(&data.0).counts()[0] < 2);
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis.set_library(tracks.into(), [], true);
    wait_for(&r.analysis, "done again", |s| s.state == State::Done);
    assert_eq!(r.spawned.load(Ordering::SeqCst), 1);
    drop(r);
    assert_eq!(Library::open_dir(&data.0).counts()[0], 2);
}

#[test]
fn a_pass_whose_last_save_failed_is_done_again_at_the_next_start() {
    let music = Scratch::new("nosave-music");
    let data = Scratch::new("nosave-data");
    let tracks = library(&music.0, &["a.mp3"]);
    let r = rig(&data.0, Duration::from_millis(1));
    let file = vectors_file(&data.0);
    *r.seen.block.lock().unwrap() = Some(file.clone());
    r.analysis.set_library(tracks.clone().into(), [], true);
    let unsaved = State::Stopped(StopReason::NotSaved);
    wait_for(&r.analysis, "the end", |s| s.state == unsaved);
    drop(r);
    // There is room again.
    std::fs::remove_dir(&file).unwrap();
    assert_eq!(Library::open_dir(&data.0).counts()[0], 0);
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis.set_library(tracks.into(), [], true);
    wait_for(&r.analysis, "done again", |s| s.state == State::Done);
    drop(r);
    assert_eq!(Library::open_dir(&data.0).counts()[0], 1);
}

/// Hours of work that find no room wait for it: Try again saves them, and analyses nothing anew.
#[test]
fn what_could_not_be_saved_is_kept_and_saved_by_trying_again() {
    let music = Scratch::new("unsaved-music");
    let data = Scratch::new("unsaved-data");
    let tracks = library(&music.0, &["a.mp3"]);
    let r = rig(&data.0, Duration::from_millis(1));
    let file = vectors_file(&data.0);
    *r.seen.block.lock().unwrap() = Some(file.clone());
    r.analysis.set_library(tracks.clone().into(), [], true);
    let unsaved = State::Stopped(StopReason::NotSaved);
    assert!(StopReason::NotSaved.can_retry());
    wait_for(&r.analysis, "the end", |s| s.state == unsaved);
    std::fs::remove_dir(&file).unwrap();
    r.analysis.try_again();
    wait_for(&r.analysis, "saved", |s| s.state == State::Done);
    assert_eq!(starts(&r.seen, &tracks[0]), 1);
    drop(r);
    assert_eq!(Library::open_dir(&data.0).counts()[0], 1);
}

/// A rig whose pass over `tracks` ended with no room for the sound vectors, and what is in their
/// place: an empty folder, to be removed for room.
fn unsaved(data: &Path, tracks: &[lj_core::Track]) -> (Rig, PathBuf) {
    let r = rig(data, Duration::from_millis(1));
    let file = vectors_file(data);
    *r.seen.block.lock().unwrap() = Some(file.clone());
    r.analysis.set_library(tracks.to_vec().into(), [], true);
    let unsaved = State::Stopped(StopReason::NotSaved);
    wait_for(&r.analysis, "the end", |s| s.state == unsaved);
    (r, file)
}

/// However often it is tried in vain, no song is analysed twice, nor the models used again.
#[test]
fn trying_again_with_still_no_room_keeps_the_work_for_the_next_try() {
    let music = Scratch::new("still-full-music");
    let data = Scratch::new("still-full-data");
    let tracks = many(&music.0, 3);
    let (r, file) = unsaved(&data.0, &tracks);
    let states = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&states);
    r.analysis.watch(Box::new(move |s| {
        heard.lock().unwrap().push(s.state.clone());
    }));
    r.analysis.try_again();
    // The stop as it was, then the one after the second try.
    wait_until("the same stop", || {
        let states = states.lock().unwrap();
        let stop = State::Stopped(StopReason::NotSaved);
        states.iter().filter(|s| **s == stop).count() == 2
    });
    std::fs::remove_dir(&file).unwrap();
    r.analysis.try_again();
    let s = wait_for(&r.analysis, "saved", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (3, 3));
    assert!(tracks.iter().all(|t| starts(&r.seen, t) == 1));
    assert_eq!(r.seen.prepared.load(Ordering::SeqCst), 1);
    drop(r);
    assert_eq!(Library::open_dir(&data.0).counts()[0], 3);
}

#[test]
fn what_could_not_be_saved_is_saved_at_the_end_if_there_is_room_by_then() {
    let music = Scratch::new("end-room-music");
    let data = Scratch::new("end-room-data");
    let (r, file) = unsaved(&data.0, &many(&music.0, 3));
    std::fs::remove_dir(&file).unwrap();
    drop(r);
    assert_eq!(Library::open_dir(&data.0).counts()[0], 3);
}

/// A rebuild wants everything made anew, what was kept too.
#[test]
fn a_rebuild_does_not_bring_back_what_could_not_be_saved() {
    let music = Scratch::new("unsaved-rebuild-music");
    let data = Scratch::new("unsaved-rebuild-data");
    let tracks = many(&music.0, 3);
    let (r, file) = unsaved(&data.0, &tracks);
    std::fs::remove_dir(&file).unwrap();
    r.analysis.rebuild().unwrap();
    wait_for(&r.analysis, "done again", |s| s.state == State::Done);
    assert!(tracks.iter().all(|t| starts(&r.seen, t) == 2));
}

#[test]
fn a_pass_that_could_not_read_the_stored_analysis_is_done_at_the_next_start() {
    let music = Scratch::new("noread-music");
    let data = Scratch::new("noread-data");
    let tracks = library(&music.0, &["a.mp3", "b.mp3"]);
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis
        .set_library(tracks[..1].to_vec().into(), [], true);
    wait_for(&r.analysis, "the first song", |s| s.state == State::Done);
    drop(r);
    let file = vectors_file(&data.0);
    let aside = data.0.join("aside");
    std::fs::rename(&file, &aside).unwrap();
    std::fs::create_dir(&file).unwrap();
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "the end", |s| s.state == State::Done);
    assert_eq!(starts(&r.seen, &tracks[1]), 0);
    drop(r);
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&aside, &file).unwrap();
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!(s.done, 2);
    assert_eq!(starts(&r.seen, &tracks[0]), 0);
}

// ----- songs under way at a crash that are no longer analysed -----

/// The scheduler's file with `strikes` in it.
fn write_strikes(data: &Path, strikes: &[(&lj_core::Track, u32)]) {
    let path = data.join(crate::service::STATE_FILE);
    let mut kept: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    kept["strikes"] = strikes
        .iter()
        .map(|(t, n)| (t.id.0.clone(), serde_json::Value::from(*n)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    std::fs::write(&path, serde_json::to_vec(&kept).unwrap()).unwrap();
}

fn strikes_kept(data: &Path) -> usize {
    let kept = std::fs::read(data.join(crate::service::STATE_FILE)).unwrap();
    let kept: serde_json::Value = serde_json::from_slice(&kept).unwrap();
    kept["strikes"].as_object().unwrap().len()
}

#[test]
fn a_crash_on_a_song_no_longer_analysed_starts_no_process() {
    let music = Scratch::new("struck-music");
    let outside = library(&music.0, &["gone.mp3"]).remove(0);
    // (what the scan vouches for, a hidden song struck instead of one not listed, strikes left)
    for (name, reach, hidden, left) in [
        ("gone", true, false, 0),
        ("away", false, false, 1),
        ("hidden", true, true, 1),
    ] {
        let data = Scratch::new(&format!("struck-{name}"));
        let tracks = library(&music.0, &["a.mp3", "b.mp3"]);
        let hide = || hidden.then(|| tracks[1].id.0.clone());
        let r = rig(&data.0, Duration::from_millis(1));
        r.analysis.set_library(tracks.clone().into(), hide(), reach);
        wait_for(&r.analysis, "done", |s| s.state == State::Done);
        drop(r);
        let struck = if hidden { &tracks[1] } else { &outside };
        write_strikes(&data.0, &[(struck, 1)]);
        let r = rig(&data.0, Duration::from_millis(1));
        r.analysis.set_library(tracks.clone().into(), hide(), reach);
        wait_for(&r.analysis, "still done", |s| s.state == State::Done);
        assert_eq!(r.spawned.load(Ordering::SeqCst), 0, "{name}");
        drop(r);
        assert_eq!(strikes_kept(&data.0), left, "{name}");
    }
}

/// A song that is to be given up stays so while its folder is away, whatever passes run.
#[test]
fn a_song_given_up_in_a_folder_away_is_still_given_up_when_it_is_back() {
    let music = Scratch::new("struck-back-music");
    let data = Scratch::new("struck-back-data");
    let tracks = library(&music.0, &["a.mp3", "crash.mp3"]);
    let r = rig(&data.0, Duration::from_millis(1));
    r.analysis
        .set_library(tracks[..1].to_vec().into(), [], false);
    wait_for(&r.analysis, "done", |s| s.state == State::Done);
    drop(r);
    write_strikes(&data.0, &[(&tracks[1], 2)]);
    // A pass over a library that changed, then the folder is back.
    let r = rig(&data.0, Duration::from_millis(1));
    let mut changed = tracks.clone();
    changed[0].mtime_ms = 7;
    r.analysis
        .set_library(changed[..1].to_vec().into(), [], false);
    wait_for(&r.analysis, "done without it", |s| s.state == State::Done);
    r.analysis.set_library(changed.into(), [], false);
    let s = wait_for(&r.analysis, "done with it", |s| {
        s.state == State::Done && s.total == 2
    });
    assert_eq!(s.failures.len(), 1);
    assert_eq!(s.failures[0].reason, FailureReason::Skipped);
    assert_eq!(starts(&r.seen, &tracks[1]), 0);
}

// ----- after a stop, and between two processes -----

/// After a stop for a drive that did not answer, a new scan is a new start: again three files.
#[test]
fn a_scan_after_no_answer_gives_the_drive_three_files_again() {
    let music = Scratch::new("dead-again-music");
    let data = Scratch::new("dead-again-data");
    let names: Vec<String> = (0..9).map(|i| format!("hang{i}.mp3")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let tracks = library(&music.0, &names);
    let r = limited(&data.0, &Arc::new(Seen::default()));
    let stopped = State::Stopped(StopReason::NoAnswer);
    r.analysis.set_library(tracks.clone().into(), [], true);
    let s = wait_for(&r.analysis, "the stop", |s| s.state == stopped);
    assert_eq!(s.failures.len(), 3);
    r.analysis.set_library(tracks.into(), [], true);
    let s = wait_for(&r.analysis, "the next stop", |s| {
        s.state == stopped && s.failures.len() > 3
    });
    assert_eq!(s.failures.len(), 6);
}

/// Pause pressed after the process crashed and before the next one starts holds the pass.
#[test]
fn a_pause_between_a_crash_and_the_restart_is_kept() {
    let music = Scratch::new("gap-music");
    let data = Scratch::new("gap-data");
    let tracks = library(&music.0, &["crash.mp3", "b.mp3", "c.mp3"]);
    let r = rig_tuned(
        &data.0,
        Duration::from_millis(5),
        Arc::new(Mutex::new(None)),
        Arc::new(Seen::default()),
        |c| c.restart_delay = Duration::from_secs(5),
    );
    r.analysis.set_library(tracks.into(), [], true);
    // The crash is written down as it is handled.
    let kept = || std::fs::read_to_string(data.0.join(crate::service::STATE_FILE));
    wait_until("the crash", || {
        kept().is_ok_and(|k| k.contains("crash.mp3\":1") || k.contains("CRASH.MP3\":1"))
    });
    r.analysis.set_paused(true);
    let s = wait_for(&r.analysis, "the pause", |s| {
        matches!(s.state, State::Paused | State::Done)
    });
    assert_eq!(s.state, State::Paused);
    // Over the restart too.
    wait_until("the restart", || r.spawned.load(Ordering::SeqCst) == 2);
    wait_for(&r.analysis, "still paused", |s| s.state == State::Paused);
    r.analysis.set_paused(false);
    let s = wait_for(&r.analysis, "going on", |s| s.done > 0);
    assert_ne!(s.state, State::Paused);
}

// ----- a process that does not end -----

/// The first process takes everything, answers nothing and cannot be ended; the next ones work.
struct DeafFirst(InProcess);

struct Deaf;

impl WorkerHandle for Deaf {
    fn send(&mut self, _: &ToWorker) -> std::io::Result<()> {
        Ok(())
    }
    fn close(&mut self) {}
    fn kill(&mut self) {}
}

impl Backend for DeafFirst {
    fn spawn(&mut self, sink: Sink) -> std::io::Result<Box<dyn WorkerHandle>> {
        if self.0.spawned.load(Ordering::SeqCst) > 0 {
            return self.0.spawn(sink);
        }
        self.0.spawned.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Deaf))
    }
}

#[test]
fn smart_switched_on_again_does_not_wait_for_a_process_that_hangs() {
    let music = Scratch::new("deaf-music");
    let data = Scratch::new("deaf-data");
    let seen = Arc::new(Seen::default());
    let r = rig_tuned(
        &data.0,
        Duration::from_millis(1),
        Arc::new(Mutex::new(None)),
        Arc::clone(&seen),
        |c| {
            c.backend = Box::new(DeafFirst(InProcess {
                seen: Arc::clone(&seen),
                delay: Duration::from_millis(1),
                spawned: Arc::default(),
            }));
        },
    );
    r.analysis
        .set_library(library(&music.0, &["a.mp3"]).into(), [], true);
    wait_for(&r.analysis, "the pass", |s| s.state == State::Syncing);
    r.analysis.set_enabled(false);
    wait_for(&r.analysis, "off", |s| s.state == State::Off);
    r.analysis.set_enabled(true);
    let s = wait_for(&r.analysis, "the next pass", |s| s.state == State::Done);
    assert_eq!(s.done, 1);
}

/// The end of a pass is told once `hold` is over.
struct LateEnd(InProcess, Arc<AtomicBool>);

impl Backend for LateEnd {
    fn spawn(&mut self, mut sink: Sink) -> std::io::Result<Box<dyn WorkerHandle>> {
        let hold = Arc::clone(&self.1);
        self.0.spawn(Box::new(move |event| {
            if matches!(event, WorkerEvent::Message(FromWorker::Done { .. })) {
                while hold.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            sink(event);
        }))
    }
}

/// A library that comes with SMART off, before the last pass has told its end, is not taken for
/// the one that pass was of.
#[test]
fn a_library_given_with_smart_off_as_a_pass_ends_is_analysed() {
    let music = Scratch::new("late-end-music");
    let data = Scratch::new("late-end-data");
    let hold = Arc::new(AtomicBool::new(true));
    let seen = Arc::new(Seen::default());
    let r = rig_tuned(
        &data.0,
        Duration::from_millis(1),
        Arc::new(Mutex::new(None)),
        Arc::clone(&seen),
        |c| {
            let inner = InProcess {
                seen: Arc::clone(&seen),
                delay: Duration::from_millis(1),
                spawned: Arc::default(),
            };
            c.backend = Box::new(LateEnd(inner, Arc::clone(&hold)));
        },
    );
    let tracks = library(&music.0, &["a.mp3", "b.mp3"]);
    r.analysis.set_library(tracks[..1].into(), [], true);
    wait_until("the first song", || starts(&seen, &tracks[0]) == 1);
    // Its analysis is over and the pass waits to tell its end.
    std::thread::sleep(Duration::from_millis(300));
    r.analysis.set_enabled(false);
    r.analysis.set_library(tracks.clone().into(), [], true);
    hold.store(false, Ordering::SeqCst);
    wait_until("the end of the process", || {
        seen.exits.load(Ordering::SeqCst) == 1
    });
    r.analysis.set_enabled(true);
    wait_until("the second song", || starts(&seen, &tracks[1]) == 1);
}

/// A scan that ends while the idle process goes is not lost.
#[test]
fn a_library_given_while_the_idle_process_ends_is_analysed() {
    let music = Scratch::new("ending-music");
    let data = Scratch::new("ending-data");
    let mut tracks = library(&music.0, &["a.mp3"]);
    let r = rig(&data.0, Duration::from_millis(1));
    r.seen.stays.store(true, Ordering::SeqCst);
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "done", |s| s.state == State::Done);
    wait_until("the end of the idle time", || {
        r.seen.ending.load(Ordering::SeqCst) == 1
    });
    tracks[0].mtime_ms = 2;
    r.analysis.set_library(tracks.clone().into(), [], true);
    std::thread::sleep(Duration::from_millis(100));
    r.seen.stays.store(false, Ordering::SeqCst);
    wait_until("the changed file", || starts(&r.seen, &tracks[0]) == 2);
    wait_for(&r.analysis, "done again", |s| s.state == State::Done);
}

// ----- a long pause -----

/// Returns once the scheduler's loop stood still for longer than a second.
fn wait_for_rest(a: &Analysis) {
    wait_until("the scheduler at rest", || {
        let before = a.turns();
        std::thread::sleep(Duration::from_millis(1500));
        a.turns() == before
    });
}

/// A pause lets the process and its models go after a while, with all it did saved, and then
/// nothing runs on a clock; the pass goes on from there.
#[test]
fn a_long_pause_ends_the_process_and_loses_nothing() {
    let music = Scratch::new("long-pause-music");
    let data = Scratch::new("long-pause-data");
    let tracks = many(&music.0, 20);
    let r = rig(&data.0, Duration::from_millis(5));
    r.seen.hold_after.store(4, Ordering::SeqCst);
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "running", |s| s.done == 4);
    r.analysis.set_paused(true);
    wait_for_rest(&r.analysis);
    assert_eq!(r.seen.exits.load(Ordering::SeqCst), 1);
    let s = r.analysis.status();
    assert_eq!((s.state, s.done, s.total), (State::Paused, 4, 20));
    assert_eq!(Library::open_dir(&data.0).counts()[0], 4);
    // A song asked for first gets a process for itself and is counted; the pause stays.
    r.seen.hold_after.store(0, Ordering::SeqCst);
    let last = last_in_order(&tracks);
    assert!(answer_of(&ask_first(&r, &last)).is_some());
    let s = wait_for(&r.analysis, "the count", |s| s.done == 5);
    assert_eq!(s.state, State::Paused);
    wait_for_rest(&r.analysis);
    assert_eq!(r.seen.exits.load(Ordering::SeqCst), 2);
    // A pause pressed again changes nothing; its end goes on.
    r.analysis.set_paused(true);
    r.analysis.set_paused(false);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (20, 20));
    assert!(tracks.iter().all(|t| starts(&r.seen, t) == 1));
}

/// With no room to save what a paused pass did, the process stays with it until there is.
#[test]
fn a_long_pause_with_a_full_disk_loses_nothing() {
    let music = Scratch::new("full-pause-music");
    let data = Scratch::new("full-pause-data");
    let tracks = many(&music.0, 3);
    let r = rig(&data.0, Duration::from_millis(5));
    let file = vectors_file(&data.0);
    *r.seen.block.lock().unwrap() = Some(file.clone());
    r.seen.hold_after.store(1, Ordering::SeqCst);
    r.analysis.set_library(tracks.clone().into(), [], true);
    wait_for(&r.analysis, "running", |s| s.done == 1);
    r.analysis.set_paused(true);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(r.seen.exits.load(Ordering::SeqCst), 0);
    // There is room again: it is saved, and the process goes.
    std::fs::remove_dir(&file).unwrap();
    wait_until("the process ending", || {
        r.seen.exits.load(Ordering::SeqCst) == 1
    });
    assert_eq!(Library::open_dir(&data.0).counts()[0], 1);
    r.seen.hold_after.store(0, Ordering::SeqCst);
    r.analysis.set_paused(false);
    wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert!(tracks.iter().all(|t| starts(&r.seen, t) == 1));
}

/// A scan that finds one more song meanwhile starts a new pass, which has the unsaved work too.
#[test]
fn a_new_library_in_a_pause_with_a_full_disk_loses_nothing() {
    let music = Scratch::new("full-scan-music");
    let data = Scratch::new("full-scan-data");
    let tracks = many(&music.0, 4);
    let r = rig(&data.0, Duration::from_millis(5));
    let file = vectors_file(&data.0);
    *r.seen.block.lock().unwrap() = Some(file.clone());
    r.seen.hold_after.store(1, Ordering::SeqCst);
    r.analysis
        .set_library(tracks[..3].to_vec().into(), [], true);
    wait_for(&r.analysis, "running", |s| s.done == 1);
    r.analysis.set_paused(true);
    r.analysis.set_library(tracks.clone().into(), [], true);
    // Before there is room: the first pass saved nothing at its end.
    let s = wait_for(&r.analysis, "the new pass", |s| (s.done, s.total) == (1, 4));
    assert_eq!(s.state, State::Paused);
    assert_eq!(r.seen.exits.load(Ordering::SeqCst), 0);
    std::fs::remove_dir(&file).unwrap();
    wait_until("the process ending", || {
        r.seen.exits.load(Ordering::SeqCst) == 1
    });
    assert_eq!(Library::open_dir(&data.0).counts()[0], 1);
    r.seen.hold_after.store(0, Ordering::SeqCst);
    r.analysis.set_paused(false);
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!((s.done, s.total), (4, 4));
    assert!(tracks.iter().all(|t| starts(&r.seen, t) == 1));
    drop(r);
    assert_eq!(Library::open_dir(&data.0).counts()[0], 4);
}

#[test]
fn a_long_wait_for_power_ends_the_process_and_power_starts_it_again() {
    let music = Scratch::new("long-battery-music");
    let data = Scratch::new("long-battery-data");
    let power = Arc::new(Mutex::new(Some(Power {
        on_battery: true,
        percent: Some(10),
    })));
    let r = rig_with(
        &data.0,
        Duration::from_millis(1),
        true,
        Arc::clone(&power),
        Arc::new(Seen::default()),
    );
    r.analysis.set_library(many(&music.0, 5).into(), [], true);
    wait_until("the process ending", || {
        r.seen.exits.load(Ordering::SeqCst) == 1
    });
    assert_eq!(r.analysis.status().state, State::WaitingBattery);
    assert_eq!(r.seen.prepared.load(Ordering::SeqCst), 0);
    *power.lock().unwrap() = Some(Power {
        on_battery: false,
        percent: Some(10),
    });
    let s = wait_for(&r.analysis, "done", |s| s.state == State::Done);
    assert_eq!(s.done, 5);
    assert_eq!(r.spawned.load(Ordering::SeqCst), 2);
}

// ----- tags saved by the program -----

/// The file of `t` as a tag save of the program leaves it: another size and time, and a note.
fn save_tags(data: &Path, t: &mut lj_core::Track, size: u64, mtime_ms: i64) {
    let old = revision(t);
    (t.file_size, t.mtime_ms) = (size, mtime_ms);
    let saves = TagSaves::in_dir(data);
    saves.begin(&t.id.0, old);
    saves.saved(&t.id.0, old, revision(t));
}

fn revision(t: &lj_core::Track) -> Revision {
    Revision {
        size: t.file_size,
        mtime_ms: t.mtime_ms,
    }
}

fn row(data: &Path, t: &lj_core::Track) -> Vec<f32> {
    let row = Library::open_dir(data).audio_vector(&t.id.0);
    row.expect("a sound vector")
}

/// A row as the table takes it in when the files are read, which is what every save then holds.
fn read_again(row: &[f32]) -> Vec<f32> {
    let mut table = lj_analysis::index::VectorTable::new(EMBEDDING_DIM, true);
    table.upsert("x", row).unwrap();
    table.vector("x").unwrap()
}

/// Each run reads the files anew, as after a kill between the save and the pass.
#[test]
fn songs_whose_tags_were_saved_keep_their_analysis() {
    let music = Scratch::new("tags-music");
    let data = Scratch::new("tags-data");
    let seen = Arc::new(Seen::default());
    let mut tracks = library(&music.0, &["a.mp3", "b.mp3", "bad.mp3", "hidden.mp3"]);
    run_one(&job(&data.0, &tracks, &[], true), &seen);
    let bad = tracks[2].id.0.clone();
    let before = [row(&data.0, &tracks[0]), row(&data.0, &tracks[1])];
    let started = seen.started.lock().unwrap().len();

    save_tags(&data.0, &mut tracks[0], 130, 5);
    // Twice before the library is looked at.
    save_tags(&data.0, &mut tracks[1], 90, 6);
    save_tags(&data.0, &mut tracks[1], 95, 7);
    save_tags(&data.0, &mut tracks[2], 101, 8);
    save_tags(&data.0, &mut tracks[3], 102, 9);
    let hidden = ["hidden.mp3"];
    let m = run_one(&job(&data.0, &tracks, &hidden, true), &seen);
    // Only the one that failed is tried again.
    assert_eq!(planned(&m), (3, 2, vec![], 1, 0));
    assert_eq!(seen.started.lock().unwrap().len(), started + 1);
    assert_eq!(row(&data.0, &tracks[0]), read_again(&before[0]));
    assert_eq!(row(&data.0, &tracks[1]), read_again(&before[1]));

    // Saved again after that pass, the hidden one too, which is shown now.
    save_tags(&data.0, &mut tracks[1], 96, 10);
    save_tags(&data.0, &mut tracks[3], 103, 11);
    let m = run_one(&job(&data.0, &tracks, &[], true), &seen);
    assert_eq!(planned(&m), (4, 3, vec![bad], 0, 0));
    assert_eq!(seen.started.lock().unwrap().len(), started + 1);
}

#[test]
fn a_file_another_program_changed_is_analysed_again_whatever_was_saved() {
    let music = Scratch::new("tags-theirs-music");
    let data = Scratch::new("tags-theirs-data");
    let seen = Arc::new(Seen::default());
    let names = [
        "after.mp3",
        "between.mp3",
        "cut.mp3",
        "longer.mp3",
        "same.mp3",
    ];
    let mut tracks = library(&music.0, &names);
    run_one(&job(&data.0, &tracks, &[], true), &seen);
    // Changed after our save.
    save_tags(&data.0, &mut tracks[0], 130, 5);
    tracks[0].mtime_ms = 6;
    // Changed between two of them.
    save_tags(&data.0, &mut tracks[1], 130, 5);
    tracks[1].mtime_ms = 6;
    save_tags(&data.0, &mut tracks[1], 140, 7);
    // The program was killed before the save was known to have ended.
    TagSaves::in_dir(&data.0).begin(&tracks[2].id.0, revision(&tracks[2]));
    tracks[2].mtime_ms = 5;
    // The length is another one after the save.
    save_tags(&data.0, &mut tracks[3], 130, 5);
    tracks[3].duration_ms += 1;
    let m = run_one(&job(&data.0, &tracks, &[], true), &seen);
    assert_eq!(planned(&m), (5, 1, vec![], 4, 4));
}

#[test]
fn a_damaged_note_costs_only_the_analysis_of_its_song() {
    let music = Scratch::new("tags-damaged-music");
    let data = Scratch::new("tags-damaged-data");
    let seen = Arc::new(Seen::default());
    let mut tracks = library(&music.0, &["a.mp3", "b.mp3"]);
    run_one(&job(&data.0, &tracks, &[], true), &seen);
    save_tags(&data.0, &mut tracks[0], 130, 5);
    let path = data.0.join(lj_core::tag_saves::FILE_NAME);
    let mut bytes = std::fs::read(&path).unwrap();
    for b in bytes.iter_mut().filter(|b| **b == b'|') {
        *b = 0xFF;
    }
    std::fs::write(&path, bytes).unwrap();
    save_tags(&data.0, &mut tracks[1], 131, 6);
    let m = run_one(&job(&data.0, &tracks, &[], true), &seen);
    assert_eq!(planned(&m), (2, 1, vec![], 1, 1));
}

#[test]
fn a_song_asked_for_first_after_a_tag_save_is_answered_from_what_is_kept() {
    let music = Scratch::new("tags-first-music");
    let data = Scratch::new("tags-first-data");
    let mut tracks = library(&music.0, &["a.mp3"]);
    run_one(
        &job(&data.0, &tracks, &[], true),
        &Arc::new(Seen::default()),
    );
    save_tags(&data.0, &mut tracks[0], 130, 5);
    let r = rig(&data.0, Duration::from_millis(1));
    let rows = answer_of(&ask_first(&r, &tracks[0])).expect("its rows");
    assert_eq!(rows.audio.len(), EMBEDDING_DIM);
    assert_eq!(starts(&r.seen, &tracks[0]), 0);
}
