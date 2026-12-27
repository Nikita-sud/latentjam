// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The analysis process: the app's own program started with [`WORKER_ARG`]. It reads jobs and
//! controls on its standard input, analyses with lj-analysis, and reports on its standard output
//! ([`crate::protocol`]). Its whole priority is lowered before any thread starts. A decoder that
//! panics ends this process (`panic = "abort"`), never the app; the track it was on was written
//! out before its decoder ran ([`FromWorker::Started`]). Standard input closing (the app quit or
//! died) cancels the job: the files are saved and the process ends.

use std::collections::HashSet;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use lj_analysis::audio::AudioError;
use lj_analysis::kotlin_is_blank;
use lj_analysis::library::{Library, Track, TrackOutcome};
use lj_analysis::scheduler::{Observer, Options, Progress, TrackEvent};
use lj_core::tag_saves::{Revision, TagSaves};

use crate::engine::{Engine, ModelEngine, Pass};
use crate::limit::{limit_for, Clocks};
use crate::order::analysis_order;
use crate::protocol::{self, source_revision, First, FromWorker, Job, JobTrack, ToWorker};
use crate::service::FailureReason;

/// The command-line switch that makes the program the analysis process.
pub const WORKER_ARG: &str = "--lj-analysis-worker";

/// How often counts are reported while a pass runs.
const REPORT_EVERY: Duration = Duration::from_millis(250);

/// Where the process's messages go: one line each, flushed at once (a line written before a
/// decoder runs must be out before the decoder can end the process).
pub type Emit = Arc<dyn Fn(&FromWorker) + Send + Sync>;

/// Standard output as an [`Emit`].
pub fn stdout_emit() -> Emit {
    let out = Arc::new(Mutex::new(std::io::stdout()));
    Arc::new(move |m: &FromWorker| {
        let line = protocol::encode(m);
        let out = out.lock().unwrap_or_else(PoisonError::into_inner);
        let mut lock = out.lock();
        let _ = writeln!(lock, "{line}");
        let _ = lock.flush();
    })
}

/// A line on the standard error, lost when no one takes it. The standard error is the pipe of the
/// app's log: when the app ended without closing this process down (a crash, a kill), it is
/// broken, and `eprintln!` would panic, ending the process in the middle of saving its work.
pub(crate) fn note(line: &str) {
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// The process's `main`: refuses to serve an app of another build (see [`refusal`]), lowers its
/// priority, then serves jobs until standard input closes.
pub fn worker_main() -> ExitCode {
    let app = std::env::var(protocol::APP_BUILD_ENV).ok();
    let exe = std::env::current_exe().ok();
    if let Some(refused) = refusal(app.as_deref(), exe.as_deref(), &stdout_emit()) {
        return refused;
    }
    lj_platform::prio::lower_this_process();
    let (tx, rx) = mpsc::channel::<Option<ToWorker>>();
    // This process has no window, and Windows can ask only programs with one to end: an installer
    // replacing the program could not have it closed but by force. Asked, it ends as when its
    // input closes; the answer is held back meanwhile, a few seconds at most.
    #[cfg(windows)]
    {
        let end = tx.clone();
        lj_platform::on_session_end(move || {
            let _ = end.send(None);
            std::thread::sleep(Duration::from_secs(4));
        });
    }
    std::thread::Builder::new()
        .name("lj-analysis-input".into())
        .spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                match protocol::decode::<ToWorker>(&line) {
                    Some(m) => {
                        if tx.send(Some(m)).is_err() {
                            return;
                        }
                    }
                    None => note(&format!("[analysis] ignored input: {line}")),
                }
            }
            let _ = tx.send(None);
        })
        .expect("spawn the input thread");
    serve(&rx, &mut ModelEngine::default(), &stdout_emit());
    ExitCode::SUCCESS
}

/// When this process (the program at `exe`) is not the build of the app that started it (`app`:
/// the app's [`protocol::APP_BUILD_ENV`]), as after an update installed under a running app: it
/// says so to the app (which then starts no other) and on stderr, and ends without reading a job
/// or touching a file. `None`: the same build, go on.
pub fn refusal(app: Option<&str>, exe: Option<&std::path::Path>, emit: &Emit) -> Option<ExitCode> {
    let own = protocol::build_identity(exe);
    if protocol::same_build(app, &own) {
        return None;
    }
    let app = app.unwrap_or("an older LatentJam").to_string();
    note(&format!(
        "[analysis] this analysis program ({own}) is not the build of the app that started it \
         ({app}): LatentJam was updated while it ran; quit it and start it again"
    ));
    emit(&FromWorker::OtherBuild { worker: own, app });
    Some(ExitCode::from(2))
}

/// Serves jobs from `input` (`None`: the input closed) until it closes.
pub fn serve(input: &Receiver<Option<ToWorker>>, engine: &mut dyn Engine, emit: &Emit) {
    let mut kept = Kept::default();
    let mut next: Option<Box<Job>> = None;
    loop {
        let end = match next.take() {
            Some(job) => run_job(&job, &mut kept, engine, input, emit),
            None => match input.recv() {
                Ok(Some(ToWorker::Job(job))) => run_job(&job, &mut kept, engine, input, emit),
                Ok(Some(ToWorker::First(first))) => {
                    run_first(first, &mut kept, engine, input, emit)
                }
                // Controls with no job under way mean nothing.
                Ok(Some(_)) => continue,
                Ok(None) | Err(_) => break,
            },
        };
        match end {
            JobEnd::Finished => {}
            JobEnd::Replaced(job) => next = Some(job),
            JobEnd::InputClosed => break,
        }
    }
    // There may be room by now.
    kept.save(emit);
}

/// The library of the last job, while it holds what could not be saved: hours of work that are
/// nowhere else. The next job goes on with it instead of the files.
#[derive(Default)]
pub struct Kept(Option<(PathBuf, Arc<Mutex<Library>>)>);

impl Kept {
    /// The library in `data_dir`: the one kept, else as its files have it.
    fn take(&mut self, data_dir: &str, emit: &Emit) -> Arc<Mutex<Library>> {
        let dir = Path::new(data_dir);
        match self.0.take() {
            Some((of, library)) if of == dir => library,
            other => {
                self.0 = other;
                self.save(emit);
                Arc::new(Mutex::new(Library::open_dir(dir)))
            }
        }
    }

    /// Keeps `library` if it holds anything unsaved. Nothing may run over it any more.
    fn keep(&mut self, data_dir: &str, library: Arc<Mutex<Library>>) {
        let unsaved = lock(&library).unsaved();
        self.0 = unsaved.then(|| (PathBuf::from(data_dir), library));
    }

    /// Tries once more to save what is kept, and lets it go.
    fn save(&mut self, emit: &Emit) {
        let Some((_, library)) = self.0.take() else {
            return;
        };
        let saved = lock(&library).persist();
        if let Err(e) = saved {
            emit(&FromWorker::Note {
                text: format!("what was kept could not be saved: {e}"),
            });
        }
    }
}

/// Before the library is compared with `tracks`: a song whose file is exactly what a tag save of
/// this program left keeps what was made of its sound before that save. The notes stay as they
/// are ([`lj_core::tag_saves`]).
fn carry_over_tag_saves(library: &mut Library, data_dir: &str, tracks: &[JobTrack]) {
    let saves = TagSaves::in_dir(Path::new(data_dir)).read();
    if saves.is_empty() {
        return;
    }
    for t in tracks {
        let now = Revision {
            size: t.size,
            mtime_ms: t.mtime_ms,
        };
        let earlier: Vec<String> = saves
            .before(&t.id, now)
            .into_iter()
            .map(|r| source_revision(r.size, r.mtime_ms))
            .collect();
        if !earlier.is_empty() {
            library.carry_over(&t.to_analysis(), &earlier);
        }
    }
}

/// How a job ended.
pub enum JobEnd {
    Finished,
    /// A new job came; it runs next.
    Replaced(Box<Job>),
    /// The input closed: the process ends.
    InputClosed,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The controls of the job under way.
#[derive(Default)]
struct Controls {
    paused: bool,
    throttled: bool,
    cancelled: bool,
    /// A save was asked for.
    save: bool,
    end: Option<JobEnd>,
    /// The song to analyse next, whatever the other controls say.
    first: Option<Box<First>>,
}

impl Controls {
    /// Waits at most `wait` for a control on `input` and takes it.
    fn take(&mut self, input: &Receiver<Option<ToWorker>>, wait: Duration, emit: &Emit) {
        // One control at a time, applied at once by the caller.
        match input.recv_timeout(wait) {
            Ok(Some(ToWorker::Pause { on })) => self.paused = on,
            Ok(Some(ToWorker::Throttle { on })) => self.throttled = on,
            Ok(Some(ToWorker::Cancel)) => self.cancelled = true,
            Ok(Some(ToWorker::Save)) => self.save = true,
            Ok(Some(ToWorker::First(first))) => {
                if let Some(older) = self.first.replace(first) {
                    emit(&no_rows(older.track.id, None));
                }
            }
            Ok(Some(ToWorker::Job(job))) => {
                self.cancelled = true;
                self.end = Some(JobEnd::Replaced(job));
            }
            Ok(None) | Err(RecvTimeoutError::Disconnected) => {
                self.cancelled = true;
                self.end = Some(JobEnd::InputClosed);
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

fn no_rows(id: String, failed: Option<String>) -> FromWorker {
    FromWorker::First {
        id,
        rows: None,
        failed,
        counted: false,
    }
}

/// Analyses one song with no job under way.
fn run_first(
    first: Box<First>,
    kept: &mut Kept,
    engine: &mut dyn Engine,
    input: &Receiver<Option<ToWorker>>,
    emit: &Emit,
) -> JobEnd {
    let data_dir = first.data_dir.clone();
    let library = kept.take(&data_dir, emit);
    let mut run = Run::new(
        Arc::clone(&library),
        &first.models_dir,
        first.track_limit_ms,
        engine,
        input,
        emit,
    );
    run.controls.first = Some(first);
    run.drive(None);
    let end = run.controls.end.take().unwrap_or(JobEnd::Finished);
    kept.keep(&data_dir, library);
    end
}

/// Runs one job: reconciles the store with the library, gives up the files named, and, when
/// anything is missing, loads the models and analyses it (the suspects of an earlier crash first,
/// one at a time). It goes on with the library in `kept`, and leaves there what it could not save.
pub fn run_job(
    job: &Job,
    kept: &mut Kept,
    engine: &mut dyn Engine,
    input: &Receiver<Option<ToWorker>>,
    emit: &Emit,
) -> JobEnd {
    let library = kept.take(&job.data_dir, emit);
    let end = run_job_over(Arc::clone(&library), job, engine, input, emit);
    kept.keep(&job.data_dir, library);
    end
}

/// [`run_job`] over its library. Every pass it starts has ended when it returns.
fn run_job_over(
    library: Arc<Mutex<Library>>,
    job: &Job,
    engine: &mut dyn Engine,
    input: &Receiver<Option<ToWorker>>,
    emit: &Emit,
) -> JobEnd {
    let mut run = Run::new(
        Arc::clone(&library),
        &job.models_dir,
        job.track_limit_ms,
        engine,
        input,
        emit,
    );
    run.tracks = &job.tracks;
    let all: Vec<Track> = job.tracks.iter().map(|t| t.to_analysis()).collect();
    let mut visible: Vec<Track> = job
        .tracks
        .iter()
        .zip(&all)
        .filter(|(j, _)| !j.hidden)
        .map(|(_, t)| t.clone())
        .collect();
    analysis_order(&mut visible, |t| t.id.as_str());
    let knowledge = run.engine.knowledge(&run.models_dir);

    let (dropped, planned) = {
        let mut lib = lock(&library);
        if lib.audio_restore_failed() && !lib.retry_restore() {
            emit(&FromWorker::Note {
                text: "the stored analysis cannot be read now; nothing is analysed".into(),
            });
            emit(&FromWorker::Done {
                cancelled: false,
                complete: false,
                saved: true,
            });
            return JobEnd::Finished;
        }
        carry_over_tag_saves(&mut lib, &job.data_dir, &job.tracks);
        // Hidden tracks are in the list: they keep their rows.
        let dropped = match lib.synchronize_vouched(
            &all,
            &|id| job.prune.vouches_gone(id),
            knowledge.as_deref(),
        ) {
            Ok(n) => n,
            Err(e) => {
                emit(&FromWorker::Note {
                    text: format!("saving after the library sync failed: {e}"),
                });
                0
            }
        };
        for (id, reason) in &job.give_up {
            if let Some(t) = all.iter().find(|t| &t.id == id) {
                let _ = lib.plan(std::slice::from_ref(t));
                let _ = lib.install(t, Err(AudioError::Invalid(reason.clone())));
            }
        }
        let retried = lib.retry_failed(&job.retry);
        if !job.give_up.is_empty() || retried > 0 {
            if let Err(e) = lib.persist() {
                emit(&FromWorker::Note {
                    text: format!("saving the files given up or tried again failed: {e}"),
                });
            }
        }
        (dropped, lib.plan(&visible))
    };
    let analysed = planned
        .settled
        .iter()
        .filter(|(_, o)| matches!(o, TrackOutcome::Indexed | TrackOutcome::Skipped))
        .count();
    let failed: Vec<String> = planned
        .settled
        .iter()
        .filter(|(_, o)| matches!(o, TrackOutcome::Failed { .. }))
        .map(|(id, _)| id.clone())
        .collect();
    let to_do = planned.to_embed.len();
    emit(&FromWorker::Planned {
        total: visible.len(),
        analysed,
        failed,
        to_do,
        dropped,
    });

    // Text vectors and energies are work too, cheap but needing the models.
    let text_missing = run.engine.makes_text() && {
        let lib = lock(&library);
        // A song that tells nothing of itself never has one.
        visible.iter().any(|t| {
            lib.text_vector(&t.id).is_none()
                && !kotlin_is_blank(&t.text_string(knowledge.as_deref(), true))
        })
    };
    let energies_missing = {
        let c = lock(&library).counts();
        c[3] < c[0] && run.engine.has_head(&run.models_dir)
    };
    if to_do == 0 && !text_missing && !energies_missing {
        let (complete, saved) = run.complete();
        emit(&FromWorker::Done {
            cancelled: false,
            complete,
            saved,
        });
        return JobEnd::Finished;
    }
    run.controls.paused = job.paused;
    run.controls.throttled = job.throttled;
    if job.paused {
        run.waiting = planned.to_embed.iter().map(|t| t.id.clone()).collect();
    }
    // Paused: the models are not loaded until the pause ends, or for a song asked for first.
    while run.controls.paused && !run.controls.cancelled {
        if run.controls.first.is_some() {
            run.drive(None);
        } else {
            run.controls.take(input, Duration::from_secs(1), emit);
            run.save_asked();
        }
    }
    run.waiting = HashSet::new();
    if run.controls.cancelled {
        emit(&FromWorker::Done {
            cancelled: true,
            complete: false,
            saved: true,
        });
        return run.controls.end.take().unwrap_or(JobEnd::Finished);
    }
    emit(&FromWorker::Loading);
    if let Err(error) = run.engine.prepare(&run.models_dir) {
        emit(&FromWorker::ModelsFailed { error });
        // An earlier job may have left it what it could not save.
        let (_, saved) = run.complete();
        emit(&FromWorker::Done {
            cancelled: false,
            complete: false,
            saved,
        });
        return JobEnd::Finished;
    }

    let base = Options {
        workers: job.workers.max(1),
        ..run.options()
    };
    let base = match job.save_every_ms {
        Some(ms) => Options {
            save_every: Duration::from_millis(ms),
            ..base
        },
        None => base,
    };
    // The suspects of an earlier crash, one at a time.
    let alone: Vec<Track> = planned
        .to_embed
        .iter()
        .filter(|t| job.alone.contains(&t.id))
        .cloned()
        .collect();
    if !alone.is_empty() {
        let opts = Options {
            workers: 1,
            ..base.clone()
        };
        let pass = run.engine.start(Arc::clone(&library), alone, opts);
        run.alone = true;
        run.drive(Some(pass));
        run.alone = false;
    }
    if !run.controls.cancelled {
        let pass = run.engine.start(Arc::clone(&library), visible, base);
        run.drive(Some(pass));
    }
    if let Some(first) = run.controls.first.take() {
        // Asked for beside the suspects, and the job was cancelled before its turn.
        emit(&no_rows(first.track.id, None));
    }
    let (complete, saved) = if run.controls.cancelled {
        (false, true)
    } else {
        run.complete()
    };
    emit(&FromWorker::Done {
        cancelled: run.controls.cancelled,
        complete,
        saved,
    });
    run.controls.end.take().unwrap_or(JobEnd::Finished)
}

/// What was reported of the passes of one job.
#[derive(Default)]
struct Reported {
    /// Sound vectors made by the passes before this one.
    indexed_before: usize,
    /// Tracks of the job analysed first, out of its passes.
    firsts: usize,
    /// …and by the pass under way, as last reported.
    now: usize,
    failures: usize,
    sent: Option<(usize, usize, bool)>,
}

impl Reported {
    fn report(&mut self, p: &Progress, emit: &Emit, last: bool) {
        let indexed = self.indexed_before + self.firsts + p.indexed;
        let finishing = matches!(p.phase, lj_analysis::scheduler::Phase::Finishing);
        let new_failures: Vec<(String, String)> = p
            .errors
            .iter()
            .skip(self.failures)
            .filter(|(_, reason)| !reason.is_empty())
            .cloned()
            .collect();
        let key = (indexed, p.errors.len(), finishing);
        if self.sent != Some(key) {
            self.sent = Some(key);
            self.now = p.indexed;
            self.failures = p.errors.len();
            emit(&FromWorker::Progress {
                indexed,
                failed: new_failures,
                finishing,
            });
        }
        if last {
            self.indexed_before += p.indexed;
            self.now = 0;
            self.failures = 0;
            self.sent = None;
        }
    }
}

/// How often a song analysed first is looked at: someone waits for it.
const FIRST_LOOK: Duration = Duration::from_millis(5);

/// A song asked for first, analysed by a pass of its own over the job's library.
struct FirstPass {
    id: String,
    size: u64,
    pass: Box<dyn Pass>,
    /// It was taken out of the job's work.
    counted: bool,
    /// Its rows, or its failure, were told.
    told: bool,
}

/// The process at work on one library: a job, a song asked for first, or both at once. The store
/// has one owner, `library`, whatever runs over it.
struct Run<'a> {
    engine: &'a mut dyn Engine,
    input: &'a Receiver<Option<ToWorker>>,
    emit: &'a Emit,
    models_dir: PathBuf,
    library: Arc<Mutex<Library>>,
    /// The job's tracks.
    tracks: &'a [JobTrack],
    limit: Duration,
    clocks: Arc<Mutex<Clocks>>,
    controls: Controls,
    reported: Reported,
    /// The job's tracks whose file could not be read when last tried.
    unread: HashSet<String>,
    first: Option<FirstPass>,
    /// The job's tracks to do, while no pass has them (a job that starts paused).
    waiting: HashSet<String>,
    /// The suspects of a crash are analysed one at a time: nothing beside them.
    alone: bool,
}

impl<'a> Run<'a> {
    fn new(
        library: Arc<Mutex<Library>>,
        models_dir: &str,
        track_limit_ms: u64,
        engine: &'a mut dyn Engine,
        input: &'a Receiver<Option<ToWorker>>,
        emit: &'a Emit,
    ) -> Run<'a> {
        Run {
            engine,
            input,
            emit,
            models_dir: PathBuf::from(models_dir),
            library,
            tracks: &[],
            limit: Duration::from_millis(track_limit_ms),
            clocks: Arc::default(),
            controls: Controls::default(),
            reported: Reported::default(),
            unread: HashSet::new(),
            first: None,
            waiting: HashSet::new(),
            alone: false,
        }
    }

    /// Options that report every track a worker begins and ends.
    fn options(&self) -> Options {
        let (emit, clocks) = (Arc::clone(self.emit), Arc::clone(&self.clocks));
        let observer = Observer(Arc::new(move |e: TrackEvent<'_>| match e {
            TrackEvent::Started(id) => {
                emit(&FromWorker::Started { id: id.into() });
                lock(&clocks).begin(id);
            }
            TrackEvent::Resting(id) => lock(&clocks).rest(id),
            TrackEvent::Working(id) => lock(&clocks).begin(id),
            TrackEvent::Finished(id) => {
                lock(&clocks).end(id);
                emit(&FromWorker::Finished { id: id.into() });
            }
        }));
        Options {
            observer: Some(observer),
            ..Options::default()
        }
    }

    /// `step` passed: reports the tracks over their limit, with what is done saved first (the app
    /// ends this process then).
    fn watch(&mut self, step: Duration, main: Option<&dyn Pass>) {
        let size = |id: &str| match &self.first {
            Some(f) if f.id == id => f.size,
            _ => {
                let t = self.tracks.iter().find(|t| t.id == id);
                t.map_or(0, |t| t.size)
            }
        };
        let limit = |id: &str| limit_for(self.limit, size(id));
        let over = lock(&self.clocks).pass(step, self.limit, limit);
        if over.is_empty() {
            return;
        }
        if let Err(e) = lock(&self.library).persist() {
            (self.emit)(&FromWorker::Note {
                text: format!("a save failed: {e}"),
            });
        }
        // The save may hold failures not told yet. Nothing said after the next message counts,
        // and the files do not say why a track failed.
        if let Some(pass) = main {
            self.reported.report(&pass.progress(), self.emit, false);
        }
        for id in over {
            (self.emit)(&FromWorker::Overdue { id });
        }
    }

    /// Runs `main` to its end under the controls, and the songs asked for first beside it; with
    /// no `main`, those songs alone. A new job stops `main`, and waits for the song under way.
    fn drive(&mut self, main: Option<Box<dyn Pass>>) {
        let mut applied = (false, false);
        let mut looked = Instant::now();
        // Between two looks at a stopped pass: soon after it was stopped, then ever longer, for
        // one whose drive never answers.
        let mut rest = FIRST_LOOK;
        loop {
            let want = (self.controls.paused, self.controls.throttled);
            if let Some(pass) = &main {
                if want.0 != applied.0 {
                    if want.0 {
                        pass.pause();
                    } else {
                        pass.resume();
                    }
                }
                if want.1 != applied.1 {
                    pass.set_playback_active(want.1);
                }
            }
            applied = want;
            let cancelled = self.controls.cancelled;
            if cancelled {
                if let Some(pass) = &main {
                    pass.cancel();
                }
            }
            self.step_first(main.as_deref());
            // A stopped one is waited for here, where its song under way still has its limit: the
            // drive that song is on may never answer.
            let ended = main.as_ref().is_none_or(|p| p.is_finished());
            if ended && self.first.is_none() {
                break;
            }
            if let Some(pass) = &main {
                self.reported.report(&pass.progress(), self.emit, false);
            }
            let wait = if self.first.is_some() {
                FIRST_LOOK
            } else {
                REPORT_EVERY
            };
            if cancelled {
                // What comes after the end of this job is for the next.
                std::thread::sleep(rest.min(wait));
                rest = (rest * 2).min(REPORT_EVERY);
            } else {
                self.controls.take(self.input, wait, self.emit);
                self.save_asked();
            }
            let now = Instant::now();
            self.watch(now.saturating_duration_since(looked), main.as_deref());
            looked = now;
        }
        if let Some(pass) = main {
            let p = pass.wait();
            self.note_save(&p);
            self.note_unread(&p.errors);
            self.reported.report(&p, self.emit, true);
        }
    }

    /// Saves what is done, when the app asked for it, and answers.
    fn save_asked(&mut self) {
        if !std::mem::take(&mut self.controls.save) {
            return;
        }
        let saved = lock(&self.library).persist();
        if let Err(e) = &saved {
            (self.emit)(&FromWorker::Note {
                text: format!("a save failed: {e}"),
            });
        }
        (self.emit)(&FromWorker::Saved { ok: saved.is_ok() });
    }

    /// Remembers which of the failures may be another day's success: the file could not be read.
    fn note_unread(&mut self, errors: &[(String, String)]) {
        for (id, why) in errors {
            if FailureReason::of(Some(why)) == FailureReason::Unreadable {
                self.unread.insert(id.clone());
            } else {
                self.unread.remove(id);
            }
        }
    }

    /// Whether the job did all there is to do: every file was read, and everything is saved (what
    /// an earlier save could not write is tried once more); and whether it is saved.
    fn complete(&self) -> (bool, bool) {
        let mut lib = lock(&self.library);
        let read = self.unread.iter().all(|id| lib.audio_vector(id).is_some());
        let saved = lib.persist();
        if let Err(e) = &saved {
            (self.emit)(&FromWorker::Note {
                text: format!("the last save failed: {e}"),
            });
        }
        let whole = read && saved.is_ok() && !lib.audio_restore_failed();
        (whole, saved.is_ok())
    }

    fn note_save(&self, p: &Progress) {
        if let Some(e) = &p.save_error {
            (self.emit)(&FromWorker::Note {
                text: format!("a save failed: {e}"),
            });
        }
    }

    /// Looks after the song asked for first: tells its rows as soon as the library has them, lets
    /// its pass save, then begins the next one asked for.
    fn step_first(&mut self, main: Option<&dyn Pass>) {
        // A new job lets the song under way end; quitting, "Use SMART" off and a rebuild do not.
        let stop =
            self.controls.cancelled && !matches!(self.controls.end, Some(JobEnd::Replaced(_)));
        if let Some(mut f) = self.first.take() {
            if stop {
                f.pass.cancel();
            }
            let ended = f.pass.is_finished();
            if !f.told && (ended || f.pass.progress().done > 0) {
                f.told = true;
                self.tell_first(&f);
            }
            if !ended {
                self.first = Some(f);
                return;
            }
            self.note_save(&f.pass.wait());
        }
        if self.alone {
            return;
        }
        if let Some(first) = self.controls.first.take() {
            if self.controls.cancelled {
                (self.emit)(&no_rows(first.track.id, None));
            } else {
                self.begin_first(&first, main);
            }
        }
    }

    fn begin_first(&mut self, first: &First, main: Option<&dyn Pass>) {
        let id = first.track.id.clone();
        let track = first.track.to_analysis();
        let settled = {
            let mut lib = lock(&self.library);
            if lib.is_outdated(&track) {
                // As a job keeps the row of a file whose tags were saved, and drops the row of
                // one that changed.
                carry_over_tag_saves(
                    &mut lib,
                    &first.data_dir,
                    std::slice::from_ref(&first.track),
                );
                let knowledge = self.engine.knowledge(&self.models_dir);
                let one = std::slice::from_ref(&track);
                let _ = lib.synchronize_vouched(one, &|_| false, knowledge.as_deref());
            }
            let plan = lib.plan(std::slice::from_ref(&track));
            if plan.to_embed.is_empty() {
                let failed = match plan.settled.first() {
                    Some((_, TrackOutcome::Failed { error, .. })) => Some(error.to_string()),
                    _ => None,
                };
                Some(match rows_of(&lib, &id) {
                    Some(rows) => FromWorker::First {
                        id: id.clone(),
                        rows: Some(rows),
                        failed: None,
                        counted: false,
                    },
                    None => no_rows(id.clone(), failed),
                })
            } else {
                None
            }
        };
        if let Some(answer) = settled {
            (self.emit)(&answer);
            return;
        }
        if let Err(error) = self.engine.prepare(&self.models_dir) {
            (self.emit)(&FromWorker::ModelsFailed { error });
            (self.emit)(&no_rows(id, None));
            return;
        }
        let counted = match main {
            Some(pass) => pass.take_out(&id),
            None => self.waiting.remove(&id),
        };
        let opts = Options {
            workers: 1,
            ..self.options()
        };
        let pass = (self.engine).start(Arc::clone(&self.library), vec![track], opts);
        self.first = Some(FirstPass {
            id,
            size: first.track.size,
            pass,
            counted,
            told: false,
        });
    }

    fn tell_first(&mut self, f: &FirstPass) {
        let rows = rows_of(&lock(&self.library), &f.id);
        let failed = match &rows {
            Some(_) => None,
            None => f.pass.progress().errors.first().map(|(_, why)| why.clone()),
        };
        let counted = f.counted && (rows.is_some() || failed.is_some());
        if counted {
            let errors: Vec<_> = failed.iter().map(|w| (f.id.clone(), w.clone())).collect();
            self.note_unread(&errors);
            self.reported.firsts += usize::from(rows.is_some());
            (self.emit)(&FromWorker::Progress {
                indexed: self.reported.indexed_before + self.reported.firsts + self.reported.now,
                failed: failed.iter().map(|w| (f.id.clone(), w.clone())).collect(),
                finishing: false,
            });
        }
        (self.emit)(&FromWorker::First {
            id: f.id.clone(),
            rows,
            failed,
            counted,
        });
    }
}

/// The rows `lib` holds for `id`, once it has its sound vector.
fn rows_of(lib: &Library, id: &str) -> Option<protocol::Rows> {
    let bits = |v: Vec<f32>| v.into_iter().map(f32::to_bits).collect();
    Some(protocol::Rows {
        audio: bits(lib.audio_vector(id)?),
        text: lib.text_vector(id).map(bits),
        sem_text: lib.semantic_text_vector(id).map(bits),
    })
}

#[cfg(test)]
mod tests {
    use lj_analysis::scheduler::Phase;

    use super::*;

    /// The last look at a pass may find what the one before it told.
    #[test]
    fn a_pass_told_whole_before_its_end_still_counts_in_the_next() {
        let told = Arc::new(Mutex::new(Vec::new()));
        let emit: Emit = {
            let told = Arc::clone(&told);
            Arc::new(move |m: &FromWorker| {
                if let FromWorker::Progress {
                    indexed, failed, ..
                } = m
                {
                    lock(&told).push((*indexed, failed.len()));
                }
            })
        };
        let of = |indexed, phase, failed: usize| Progress {
            indexed,
            phase,
            errors: vec![("a".into(), "broken".into()); failed],
            ..Progress::default()
        };
        let mut reported = Reported::default();
        reported.report(&of(1, Phase::Audio, 1), &emit, false);
        reported.report(&of(1, Phase::Done, 1), &emit, true);
        reported.report(&of(2, Phase::Audio, 1), &emit, false);
        assert_eq!(*lock(&told), [(1, 1), (3, 1)]);
    }
}
