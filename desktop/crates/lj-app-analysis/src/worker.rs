// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The analysis process: the app's own program started with [`WORKER_ARG`]. It reads jobs and
//! controls on its standard input, analyses with lj-analysis, and reports on its standard output
//! ([`crate::protocol`]). Its whole priority is lowered before any thread starts. A decoder that
//! panics ends this process (`panic = "abort"`), never the app; the track it was on was written
//! out before its decoder ran ([`FromWorker::Started`]). Standard input closing (the app quit or
//! died) cancels the job: the files are saved and the process ends.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use lj_analysis::audio::AudioError;
use lj_analysis::library::{Library, Track, TrackOutcome};
use lj_analysis::scheduler::{Observer, Options, Progress, TrackEvent};

use crate::engine::{Engine, ModelEngine};
use crate::limit::{limit_for, Clocks};
use crate::order::analysis_order;
use crate::protocol::{self, FromWorker, Job, ToWorker};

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
    let mut next: Option<Box<Job>> = None;
    loop {
        let job = match next.take() {
            Some(job) => job,
            None => match input.recv() {
                Ok(Some(ToWorker::Job(job))) => job,
                // Controls with no job under way mean nothing.
                Ok(Some(_)) => continue,
                Ok(None) | Err(_) => return,
            },
        };
        match run_job(&job, engine, input, emit) {
            JobEnd::Finished => {}
            JobEnd::Replaced(job) => next = Some(job),
            JobEnd::InputClosed => return,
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
struct Controls {
    paused: bool,
    throttled: bool,
    cancelled: bool,
    end: Option<JobEnd>,
}

impl Controls {
    /// Waits at most `wait` for a control on `input` and takes it.
    fn take(&mut self, input: &Receiver<Option<ToWorker>>, wait: Duration) {
        // One control at a time, applied at once by the caller.
        match input.recv_timeout(wait) {
            Ok(Some(ToWorker::Pause { on })) => self.paused = on,
            Ok(Some(ToWorker::Throttle { on })) => self.throttled = on,
            Ok(Some(ToWorker::Cancel)) => self.cancelled = true,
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

/// Runs one job: reconciles the store with the library, gives up the files named, and, when
/// anything is missing, loads the models and analyses it (the suspects of an earlier crash first,
/// one at a time).
pub fn run_job(
    job: &Job,
    engine: &mut dyn Engine,
    input: &Receiver<Option<ToWorker>>,
    emit: &Emit,
) -> JobEnd {
    let models_dir = PathBuf::from(&job.models_dir);
    let library = Arc::new(Mutex::new(Library::open_dir(&PathBuf::from(&job.data_dir))));
    let all: Vec<Track> = job.tracks.iter().map(|t| t.to_analysis()).collect();
    let mut visible: Vec<Track> = job
        .tracks
        .iter()
        .zip(&all)
        .filter(|(j, _)| !j.hidden)
        .map(|(_, t)| t.clone())
        .collect();
    analysis_order(&mut visible, |t| t.id.as_str());
    let knowledge = engine.knowledge(&models_dir);

    let (dropped, planned) = {
        let mut lib = lock(&library);
        if lib.audio_restore_failed() && !lib.retry_restore() {
            emit(&FromWorker::Note {
                text: "the stored analysis cannot be read now; nothing is analysed".into(),
            });
            emit(&FromWorker::Done { cancelled: false });
            return JobEnd::Finished;
        }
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
    let text_missing = engine.makes_text() && {
        let lib = lock(&library);
        visible.iter().any(|t| lib.text_vector(&t.id).is_none())
    };
    let energies_missing = {
        let c = lock(&library).counts();
        c[3] < c[0] && engine.has_head(&models_dir)
    };
    if to_do == 0 && !text_missing && !energies_missing {
        emit(&FromWorker::Done { cancelled: false });
        return JobEnd::Finished;
    }
    let mut controls = Controls {
        paused: job.paused,
        throttled: job.throttled,
        cancelled: false,
        end: None,
    };
    // Paused: the models are not loaded until the pause ends.
    while controls.paused && !controls.cancelled {
        controls.take(input, Duration::from_secs(1));
    }
    if controls.cancelled {
        emit(&FromWorker::Done { cancelled: true });
        return controls.end.take().unwrap_or(JobEnd::Finished);
    }
    emit(&FromWorker::Loading);
    if let Err(error) = engine.prepare(&models_dir) {
        emit(&FromWorker::ModelsFailed { error });
        emit(&FromWorker::Done { cancelled: false });
        return JobEnd::Finished;
    }

    let clocks = Arc::new(Mutex::new(Clocks::default()));
    let observer = {
        let (emit, clocks) = (Arc::clone(emit), Arc::clone(&clocks));
        Observer(Arc::new(move |e: TrackEvent<'_>| match e {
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
        }))
    };
    let watch = Watch {
        job,
        clocks,
        library: Arc::clone(&library),
    };
    let base = Options {
        workers: job.workers.max(1),
        observer: Some(observer),
        ..Options::default()
    };
    let base = match job.save_every_ms {
        Some(ms) => Options {
            save_every: Duration::from_millis(ms),
            ..base
        },
        None => base,
    };
    let mut reported = Reported::default();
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
        let pass = engine.start(Arc::clone(&library), alone, opts);
        drive(pass, &watch, &mut controls, input, emit, &mut reported);
    }
    if !controls.cancelled {
        let pass = engine.start(Arc::clone(&library), visible, base);
        drive(pass, &watch, &mut controls, input, emit, &mut reported);
    }
    emit(&FromWorker::Done {
        cancelled: controls.cancelled,
    });
    controls.end.take().unwrap_or(JobEnd::Finished)
}

/// What was reported of the passes of one job.
#[derive(Default)]
struct Reported {
    /// Sound vectors made by the passes before this one.
    indexed_before: usize,
    failures: usize,
    sent: Option<(usize, usize, bool)>,
}

impl Reported {
    fn report(&mut self, p: &Progress, emit: &Emit, last: bool) {
        let indexed = self.indexed_before + p.indexed;
        let finishing = matches!(p.phase, lj_analysis::scheduler::Phase::Finishing);
        let new_failures: Vec<(String, String)> = p
            .errors
            .iter()
            .skip(self.failures)
            .filter(|(_, reason)| !reason.is_empty())
            .cloned()
            .collect();
        let key = (indexed, p.errors.len(), finishing);
        if self.sent == Some(key) {
            return;
        }
        self.sent = Some(key);
        self.failures = p.errors.len();
        emit(&FromWorker::Progress {
            indexed,
            failed: new_failures,
            finishing,
        });
        if last {
            self.indexed_before = indexed;
            self.failures = 0;
            self.sent = None;
        }
    }
}

/// Watches over the time the tracks of a job take.
struct Watch<'a> {
    job: &'a Job,
    clocks: Arc<Mutex<Clocks>>,
    library: Arc<Mutex<Library>>,
}

impl Watch<'_> {
    /// `step` passed: reports the tracks over their limit, with what is done saved first (the app
    /// ends this process then).
    fn pass(&self, step: Duration, emit: &Emit) {
        let base = Duration::from_millis(self.job.track_limit_ms);
        let size = |id: &str| {
            let t = self.job.tracks.iter().find(|t| t.id == id);
            t.map_or(0, |t| t.size)
        };
        let over = lock(&self.clocks).pass(step, base, |id| limit_for(base, size(id)));
        if over.is_empty() {
            return;
        }
        if let Err(e) = lock(&self.library).persist() {
            emit(&FromWorker::Note {
                text: format!("a save failed: {e}"),
            });
        }
        for id in over {
            emit(&FromWorker::Overdue { id });
        }
    }
}

fn drive(
    pass: Box<dyn crate::engine::Pass>,
    watch: &Watch<'_>,
    controls: &mut Controls,
    input: &Receiver<Option<ToWorker>>,
    emit: &Emit,
    reported: &mut Reported,
) {
    let mut applied = (false, false);
    let mut looked = Instant::now();
    loop {
        let want = (controls.paused, controls.throttled);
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
        applied = want;
        if controls.cancelled {
            pass.cancel();
            break;
        }
        if pass.is_finished() {
            break;
        }
        reported.report(&pass.progress(), emit, false);
        controls.take(input, REPORT_EVERY);
        let now = Instant::now();
        watch.pass(now.saturating_duration_since(looked), emit);
        looked = now;
    }
    let p = pass.wait();
    if let Some(e) = &p.save_error {
        emit(&FromWorker::Note {
            text: format!("a save failed: {e}"),
        });
    }
    reported.report(&p, emit, true);
}
