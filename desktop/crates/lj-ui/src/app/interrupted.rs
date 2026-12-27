// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Library → Interrupted saves (SettingsScreens.kt's `LibrarySettings`,
//! InterruptedSaves.kt, TagWriteCoordinator.kt): the files whose tag save was cut off — the
//! program closed, the machine went down — listed by name, with the phone's "Finish now" and,
//! per file, "Forget" after its question.
//!
//! As on the phone: the journal is read off the window's thread, when the program starts, when
//! the section opens and after every save, Finish or Forget, never on a timer. A save of a file
//! with an interrupted save finishes that one first (`tagform::save_and_tell`). One lock
//! ([`store`]) keeps saves, recovery and the sweep of the journal's folder apart
//! (`TagWriteStoreLock`).
//!
//! Unlike the phone, which marks only a file caught mid-replace: a file is under repair whenever
//! the save may have left it torn — mid-patch (`PatchPrepared`), mid-roll-back (`RollingBack`)
//! or mid-replace (`Replacing`) — unless its bytes prove it whole, its original or the edit
//! (`TagRecovery::condition`). Such a file is left out of the library until it is finished
//! (TagEditRefresh.kt `withoutFilesUnderRepair`) and can be forgotten only once a Finish could
//! not finish it. Its Forget tries Finish once more, and then never deletes the only whole copy
//! of the song: what the save kept is put beside the file as "<name> (original).<ext>" first, and
//! when that cannot be done nothing is forgotten.
//!
//! A backup restore a stop cut off is finished by the start before the window opens
//! (`lj_backup::device::recover`); the window says once, at the start, which way it went and which
//! files changed since stay as they are, with where their other versions were kept.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use iced::Task;
use lj_backup::device::{LeftRestore, Recovered};
use lj_core::tag_saves::{Revision, TagSaves};
use lj_tags::tag_io::RandomAccessSource;
use lj_tags::write::{
    sync_directory, FileRecoveryDirectory, FileTargetFile, JournalRecord, JournalState, Outcome,
    TagRecovery, TargetFile, TrackCondition,
};

use super::extra::{run_blocking, Dialog};
use super::{App, Message};
use crate::strings as s;

static STORE: Mutex<()> = Mutex::new(());

/// The one lock every tag save, recovery and sweep of the journal's folder holds. Whoever holds it
/// touches no music file but the one being saved or recovered: a drive may never answer.
pub fn store() -> MutexGuard<'static, ()> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The journal's folder in the data folder.
pub fn recovery_dir(data: &Path) -> PathBuf {
    data.join("tag-recovery")
}

/// The notes of the program's own tag saves, in the data folder `recovery` is in.
pub fn tag_saves(recovery: &Path) -> TagSaves {
    TagSaves::in_dir(recovery.parent().unwrap_or(recovery))
}

/// Whether a save caught in `state` may have left its track torn: the writer had begun writing
/// the track itself. `ReplacePrepared` never wrote a byte of it (the writer journals `Replacing`
/// first; an atomic replace is one rename).
pub fn may_be_torn(state: JournalState) -> bool {
    matches!(
        state,
        JournalState::PatchPrepared | JournalState::RollingBack | JournalState::Replacing
    )
}

/// A file whose save was interrupted, as Settings lists it (InterruptedSaves.kt:19).
/// `under_repair`: it may be torn and is not proven whole, so it is left out of the library.
/// `forgettable`: Settings offers Forget.
/// `missing`: the file is not there. `label` is `None` when nothing names the file.
#[derive(Clone, Debug, PartialEq)]
pub struct InterruptedSave {
    pub record: JournalRecord,
    pub label: Option<String>,
    pub under_repair: bool,
    pub forgettable: bool,
    pub missing: bool,
}

/// One row per waiting file (InterruptedSaves.kt:36 `interruptedSavesOf`): named by its song
/// where the library (as scanned, files under repair included) knows it (`label_of`, the
/// phone's `trackLabel`), else by the last part of the path its record kept, else of its key;
/// sorted by name, unnamed last.
pub fn interrupted_saves_of(
    records: &[JournalRecord],
    label_of: impl Fn(&str) -> Option<String>,
    could_not_finish: &HashSet<String>,
    missing: &HashSet<String>,
    whole: &HashSet<String>,
) -> Vec<InterruptedSave> {
    let mut order: Vec<&str> = Vec::new();
    let mut by_target: HashMap<&str, Vec<&JournalRecord>> = HashMap::new();
    for r in records {
        let same = by_target.entry(&r.target).or_default();
        if same.is_empty() {
            order.push(&r.target);
        }
        same.push(r);
    }
    let mut saves: Vec<InterruptedSave> = order
        .into_iter()
        .map(|target| {
            let same = &by_target[target];
            let under_repair = same.iter().any(|r| may_be_torn(r.state)) && !whole.contains(target);
            let label = label_of(target)
                .filter(|l| !l.is_empty())
                .or_else(|| {
                    same.iter()
                        .find_map(|r| r.path.as_deref())
                        .map(last_part)
                        .filter(|l| !l.is_empty())
                })
                .or_else(|| (!target.starts_with("content://")).then(|| last_part(target)));
            InterruptedSave {
                record: same[0].clone(),
                label,
                under_repair,
                forgettable: !under_repair || could_not_finish.contains(target),
                missing: missing.contains(target),
            }
        })
        .collect();
    saves.sort_by(|a, b| match (&a.label, &b.label) {
        (Some(x), Some(y)) => lj_tags::kt::lowercase(x).cmp(&lj_tags::kt::lowercase(y)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    saves
}

/// `substringAfterLast('/')`, and the system's own separator where it has another.
fn last_part(path: &str) -> String {
    let cut = path
        .rfind(|c| c == '/' || (cfg!(windows) && c == '\\'))
        .map_or(0, |i| i + 1);
    path[cut..].to_string()
}

/// How a Finish ended for one file (the phone's `FileWriteStatus`, as a recovery has them).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finished {
    /// The edit is in the file.
    Recovered,
    /// The file is its original again.
    Restored,
    /// Someone else changed the file; it was left as found.
    Foreign,
    /// It had nothing waiting any more.
    Unchanged,
    /// Neither finished nor undone: tried again by the next Finish.
    Waiting,
    /// The file is not there; its record stays.
    Missing,
    /// The file cannot be written.
    ReadOnly,
    /// The file could not be opened.
    Failed,
}

impl Finished {
    /// No interrupted save is left behind (TagWriteCoordinator.kt `FINISHED`).
    fn finished(self) -> bool {
        matches!(
            self,
            Finished::Recovered | Finished::Restored | Finished::Unchanged
        )
    }
}

/// What the journal says now, whether each waiting file is there (`None`: could not tell), and
/// which are proven whole.
#[derive(Clone, Debug, Default)]
pub struct Read {
    /// `None` when the journal could not be read.
    pub records: Option<Vec<JournalRecord>>,
    pub there: HashMap<String, bool>,
    /// The files every open record of which finds its track whole (`TagRecovery::condition`).
    pub whole: HashSet<String>,
}

/// The file at `path`, opened only for reading.
fn open_to_read(path: &Path) -> Option<FileTargetFile> {
    std::fs::File::open(path).and_then(FileTargetFile::new).ok()
}

/// Whether every one of `records` finds the track at `path` whole. `read` hears of each piece of
/// it that was read.
fn all_whole(
    tr: &TagRecovery,
    records: &[&JournalRecord],
    path: Option<&Path>,
    read: &Progress,
) -> bool {
    let track = path
        .and_then(open_to_read)
        .map(|track| Followed { track, read });
    records.iter().all(|r| {
        tr.condition(r, track.as_ref().map(|t| t as &dyn RandomAccessSource))
            == TrackCondition::Whole
    })
}

/// How long the drive of a waiting file may give no answer: until a file is opened, and from one
/// piece of it to the next. A sleeping disk, here or behind a share, takes some 10 seconds to
/// spin up; this is three times as long. A look at a big file on a slow share takes as long as it
/// needs while pieces of it come.
const NO_ANSWER: Duration = Duration::from_secs(30);

/// The most read at once, so that each step of a slow drive is seen: far below what the slowest
/// one gives in [`NO_ANSWER`].
const PIECE: usize = 64 * 1024;

/// Counts the pieces read of a file.
#[derive(Clone, Default)]
struct Progress(Arc<AtomicU64>);

impl Progress {
    fn step(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn steps(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

/// A track whose reads are counted.
struct Followed<'a> {
    track: FileTargetFile,
    read: &'a Progress,
}

impl RandomAccessSource for Followed<'_> {
    fn len(&self) -> u64 {
        self.track.len()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut at = offset;
        for piece in buf.chunks_mut(PIECE) {
            self.track.read_at(at, piece)?;
            at += piece.len() as u64;
            self.read.step();
        }
        Ok(())
    }
}

/// The files whose drives were asked something and have not answered yet, each with whether its
/// answer has been given up.
#[derive(Default)]
struct Out {
    files: Mutex<BTreeMap<PathBuf, Arc<AtomicBool>>>,
    changed: Condvar,
}

impl Out {
    fn files(&self) -> MutexGuard<'_, BTreeMap<PathBuf, Arc<AtomicBool>>> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `path` put on the list. While another waits for its answer this waits too, no longer than
    /// that one; `None` once that answer has been given up and is still out.
    fn ask(&'static self, path: &Path) -> Option<Asked> {
        let mut files = self.files();
        while let Some(given_up) = files.get(path) {
            if given_up.load(Ordering::Relaxed) {
                return None;
            }
            files = (self.changed.wait(files)).unwrap_or_else(PoisonError::into_inner);
        }
        let given_up = Arc::new(AtomicBool::new(false));
        files.insert(path.to_path_buf(), given_up.clone());
        Some(Asked {
            out: self,
            path: path.to_path_buf(),
            given_up,
        })
    }

    fn give_up(&self, given_up: &AtomicBool) {
        let _files = self.files();
        given_up.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }
}

/// Taken off the list however the asking ends.
struct Asked {
    out: &'static Out,
    path: PathBuf,
    given_up: Arc<AtomicBool>,
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.out.files().remove(&self.path);
        self.out.changed.notify_all();
    }
}

/// What `wait` brings, waited for again as long as something was read (`read`) in each wait.
fn wait_while_read<T>(
    read: &Progress,
    mut wait: impl FnMut() -> Result<T, RecvTimeoutError>,
) -> Option<T> {
    let mut steps = 0;
    loop {
        match wait() {
            Ok(answer) => return Some(answer),
            Err(RecvTimeoutError::Timeout) if read.steps() != steps => steps = read.steps(),
            Err(_) => return None,
        }
    }
}

/// How a waiting file is asked anything before [`store`] is taken. (A test has its own.)
#[derive(Clone)]
struct Drives {
    no_answer: Duration,
    out: &'static Out,
    look: Arc<LookAt>,
    touch: Arc<dyn Fn(&Path) + Send + Sync>,
}

type LookAt =
    dyn Fn(&TagRecovery, &[JournalRecord], Option<&Path>, &Progress) -> Look + Send + Sync;

impl Drives {
    fn real() -> Drives {
        static OUT: Out = Out {
            files: Mutex::new(BTreeMap::new()),
            changed: Condvar::new(),
        };
        Drives {
            no_answer: NO_ANSWER,
            out: &OUT,
            look: Arc::new(look),
            touch: Arc::new(touch),
        }
    }

    /// What `ask` finds out about the file at `path`; `None` when its drive does not answer. It is
    /// asked on a thread of its own, which is left alone then: it may never end. While that one is
    /// out the file is not asked again, so there is one such thread a file at most, and what it still
    /// says goes to no one.
    fn answer<T: Send + 'static>(
        &self,
        path: &Path,
        ask: impl FnOnce(&Progress) -> T + Send + 'static,
    ) -> Option<T> {
        let asked = self.out.ask(path)?;
        let given_up = Arc::clone(&asked.given_up);
        let read = Progress::default();
        let (tx, rx) = channel();
        std::thread::spawn({
            let read = read.clone();
            move || {
                let answer = ask(&read);
                // Before the answer is heard: the file may be asked again at once.
                drop(asked);
                let _ = tx.send(answer);
            }
        });
        let answer = wait_while_read(&read, || rx.recv_timeout(self.no_answer));
        if answer.is_none() {
            self.out.give_up(&given_up);
            eprintln!("[tags] no answer from the drive of {}", path.display());
        }
        answer
    }

    /// The look at `path`; one that says nothing when its drive does not answer.
    fn look(&self, recovery: &Path, records: &[JournalRecord], path: Option<&Path>) -> Look {
        let (look, recovery) = (Arc::clone(&self.look), recovery.to_path_buf());
        let (records, at) = (records.to_vec(), path.map(Path::to_path_buf));
        let ask = move |read: &Progress| {
            let dir = FileRecoveryDirectory::new(&recovery);
            look(&TagRecovery::new(&dir, None), &records, at.as_deref(), read)
        };
        match path {
            Some(path) => self.answer(path, ask).unwrap_or_default(),
            // No file to look at, only the journal's own folder.
            None => ask(&Progress::default()),
        }
    }

    /// Whether the drive of the file at `path` answers, whatever it says. For a Finish or a Forget,
    /// before it takes [`store`]: a drive that does not then holds up neither a save of a file on
    /// another drive nor the end of the program.
    fn answers(&self, path: &Path) -> bool {
        let (touch, at) = (Arc::clone(&self.touch), path.to_path_buf());
        self.answer(path, move |_| touch(&at)).is_some()
    }
}

/// Where `record`'s file is: the path its record kept, else the library's. A record keeps text, in
/// which a name that is no Unicode has U+FFFD for what it could not say: then the library's path
/// counts first, and the id's own while the library is not read yet.
fn path_of(record: &JournalRecord, paths: &HashMap<String, PathBuf>) -> Option<PathBuf> {
    let kept = record.path.as_ref().map(PathBuf::from);
    let exact = |text: &String| !text.contains(char::REPLACEMENT_CHARACTER);
    if record.path.as_ref().is_some_and(exact) {
        return kept;
    }
    (paths.get(&record.target).cloned())
        .or_else(|| {
            kept.as_ref()
                .and_then(|_| lj_core::pathcodec::decode(&record.target))
        })
        .or(kept)
}

/// What a read-only look at one waiting file found.
#[derive(Clone, Copy, Debug, Default)]
struct Look {
    /// Whether the file is there (`None`: could not tell).
    there: Option<bool>,
    /// Every open record of it finds its track whole.
    whole: bool,
}

/// Looks at the file at `path`, which `records` name. Waits as long as its drive does: only
/// through [`Drives::look`], and never under [`store`].
fn look(tr: &TagRecovery, records: &[JournalRecord], path: Option<&Path>, read: &Progress) -> Look {
    let whole = all_whole(tr, &records.iter().collect::<Vec<_>>(), path, read);
    let there = path.and_then(|path| match std::fs::metadata(path) {
        Ok(_) => Some(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    });
    Look { there, whole }
}

/// Reads the open records (TagWriteCoordinator.kt:334 `refreshRecovery`): first the sweep of
/// what finished saves left, when nothing is being saved, then a read-only look at each waiting
/// file at the path its record kept, else at the library's (`paths`). Of a file whose drive does not
/// answer it says only that a save waits.
pub fn read(recovery: &Path, sweep: bool, paths: &HashMap<String, PathBuf>) -> Read {
    read_asking(recovery, sweep, paths, &Drives::real())
}

/// [`read`], with how a file is looked at.
fn read_asking(
    recovery: &Path,
    mut sweep: bool,
    paths: &HashMap<String, PathBuf>,
    drives: &Drives,
) -> Read {
    if !recovery.is_dir() {
        return Read {
            records: Some(Vec::new()),
            ..Read::default()
        };
    }
    let dir = FileRecoveryDirectory::new(recovery);
    let tr = TagRecovery::new(&dir, None);
    // Each file's look, with the records it was made for.
    let mut looks: HashMap<String, (Vec<JournalRecord>, Look)> = HashMap::new();
    loop {
        let records = {
            let _lock = store();
            if std::mem::take(&mut sweep) {
                tr.sweep();
            }
            tr.pending().ok()
        };
        let mut open: HashMap<String, Vec<JournalRecord>> = HashMap::new();
        for r in records.iter().flatten() {
            open.entry(r.target.clone()).or_default().push(r.clone());
        }
        // The files are looked at without the lock: one on a drive that does not answer must not
        // hold up the save of another. A save or a Finish of a file between the journal's read
        // and the look would make the look a guess, so the journal is read again after it, and a
        // look counts only while the file's records are the ones it was made for.
        looks.retain(|target, (seen, _)| open.get(target) == Some(seen));
        open.retain(|target, _| !looks.contains_key(target));
        if open.is_empty() {
            let there = (looks.iter())
                .filter_map(|(target, (_, l))| Some((target.clone(), l.there?)))
                .collect();
            let whole = (looks.into_iter())
                .filter(|(_, (_, l))| l.whole)
                .map(|(target, _)| target)
                .collect();
            return Read {
                records,
                there,
                whole,
            };
        }
        for (target, same) in open {
            let path = path_of(&same[0], paths);
            let seen = drives.look(recovery, &same, path.as_deref());
            looks.insert(target, (same, seen));
        }
    }
}

/// Reads one byte of the file at `path`: returns once its drive has answered, whatever it says.
fn touch(path: &Path) {
    // Asked before it is opened: opening a pipe would wait for its other end.
    if std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
        let _ = std::fs::File::open(path).and_then(|mut f| io::Read::read(&mut f, &mut [0]));
    }
}

/// Finishes `key`'s interrupted saves on the file at `path`, and only those
/// (TagWriteCoordinator.kt:977 `recoverKey`, opened as `withOpened`). Unlike the phone, a patch
/// whose every write landed before its `Done` was journaled keeps the edit
/// (`TagRecovery::finish`). The caller holds [`store`].
pub fn recover_key(recovery: &Path, key: &str, path: &Path) -> Finished {
    finish_key(recovery, key, path, false)
}

/// [`recover_key`] for a new save of the file: a whole file is closed the way it already is, so
/// what the editor was filled from stays (`TagRecovery::settle`). The caller holds [`store`].
pub fn settle_key(recovery: &Path, key: &str, path: &Path) -> Finished {
    finish_key(recovery, key, path, true)
}

fn finish_key(recovery: &Path, key: &str, path: &Path, settle: bool) -> Finished {
    let dir = FileRecoveryDirectory::new(recovery);
    let tr = TagRecovery::new(&dir, None);
    let records: Vec<JournalRecord> = match tr.pending() {
        Ok(all) => all.into_iter().filter(|r| r.target == key).collect(),
        Err(_) => return Finished::Waiting,
    };
    if records.is_empty() {
        return Finished::Unchanged;
    }
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .and_then(FileTargetFile::new)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Finished::Missing,
        Err(e) if super::tagform::is_read_only(&e) => return Finished::ReadOnly,
        Err(_) => return Finished::Failed,
    };
    let outcomes: Vec<Outcome> = records
        .iter()
        .map(|r| {
            if settle {
                tr.settle(r, &file)
            } else {
                tr.finish(r, &file)
            }
        })
        .collect();
    // Windows tells the time of the last write only once the file is closed.
    drop(file);
    if outcomes.contains(&Outcome::Stuck) {
        return Finished::Waiting;
    }
    if outcomes.contains(&Outcome::Foreign) {
        return Finished::Foreign;
    }
    // The whole file is the edit or its original, seen to be so: a save of ours, late as it is,
    // which leaves the song's analysis and loudness as they were. Of a patch only the written
    // ranges are looked at, and the sound between them may be another program's by now: such a
    // song is analysed again.
    let whole = (records.iter()).all(|r| {
        matches!(
            r.state,
            JournalState::ReplacePrepared | JournalState::Replacing
        )
    });
    if let Some(now) = Revision::of(path).filter(|_| whole) {
        let sizes: Vec<u64> = (records.iter())
            .filter_map(|r| u64::try_from(r.original_length).ok())
            .collect();
        tag_saves(recovery).finished(key, &sizes, now);
    }
    if outcomes.contains(&Outcome::Completed) {
        Finished::Recovered
    } else {
        Finished::Restored
    }
}

/// "Finish now": every waiting file, one at a time, under the lock, then the sweep
/// (TagWriteCoordinator.kt `enqueueRecovery`, `complete`). Once `stop` says so no further file is
/// begun: those left wait on, and so does one whose drive does not answer.
pub fn finish_until(
    recovery: &Path,
    files: &[(String, PathBuf)],
    stop: &dyn Fn() -> bool,
) -> Vec<(String, Finished)> {
    finish_asking(recovery, files, stop, &Drives::real())
}

/// [`finish_until`], with what each file is asked before the lock is taken.
fn finish_asking(
    recovery: &Path,
    files: &[(String, PathBuf)],
    stop: &dyn Fn() -> bool,
    drives: &Drives,
) -> Vec<(String, Finished)> {
    let out = files
        .iter()
        .map(|(key, path)| {
            if stop() || !drives.answers(path) {
                return (key.clone(), Finished::Waiting);
            }
            let _lock = store();
            (key.clone(), recover_key(recovery, key, path))
        })
        .collect();
    let _lock = store();
    TagRecovery::new(&FileRecoveryDirectory::new(recovery), None).sweep();
    out
}

/// [`finish_until`] with nothing to stop it.
#[cfg(test)]
pub fn finish(recovery: &Path, files: &[(String, PathBuf)]) -> Vec<(String, Finished)> {
    finish_until(recovery, files, &|| false)
}

/// How a Forget ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Forgot {
    /// Its records are closed: the file was whole, or nothing whole was left to keep.
    Forgotten,
    /// The Finish a Forget of a file that may be torn tries first finished it.
    Finished(Finished),
    /// A whole copy of the song was put beside the file at this path, then the records closed.
    Kept(PathBuf),
    /// Nothing was given up: the file may be torn and the whole copy its save kept could not be
    /// put beside it, or the file is not there to tell, or its drive does not answer.
    NotForgotten,
}

/// "Forget" (TagWriteCoordinator.kt:417 `forget`, `TagRecovery.abandon`): every open record of
/// the file `key`, at `path`, is given up and its saved bytes deleted, but only once nothing whole
/// goes with them. A file whose bytes are not proven whole is finished first if it can be; if not,
/// the whole copy its save kept (the original's backup, the original rebuilt from a patch's saved
/// bytes, else the new file) is put beside it under a free name, forced and read back, before
/// anything is deleted.
pub fn forget(recovery: &Path, key: &str, path: Option<&Path>) -> Forgot {
    forget_asking(recovery, key, path, &Drives::real())
}

/// [`forget`], with what the file is asked before the lock is taken.
fn forget_asking(recovery: &Path, key: &str, path: Option<&Path>, drives: &Drives) -> Forgot {
    if path.is_some_and(|path| !drives.answers(path)) {
        return Forgot::NotForgotten;
    }
    let _lock = store();
    let dir = FileRecoveryDirectory::new(recovery);
    let tr = TagRecovery::new(&dir, None);
    let open = |tr: &TagRecovery| -> Option<Vec<JournalRecord>> {
        Some(
            tr.pending()
                .ok()?
                .into_iter()
                .filter(|r| r.target == key)
                .collect(),
        )
    };
    let Some(mut records) = open(&tr) else {
        return Forgot::NotForgotten;
    };
    if records.is_empty() {
        return Forgot::Forgotten;
    }
    let now = &records.iter().collect::<Vec<_>>();
    if !all_whole(&tr, now, path, &Progress::default()) {
        if let Some(path) = path {
            let finished = recover_key(recovery, key, path);
            if finished.finished() {
                return Forgot::Finished(finished);
            }
        }
        records = match open(&tr) {
            Some(r) if !r.is_empty() => r,
            Some(_) => return Forgot::Finished(Finished::Unchanged),
            None => return Forgot::NotForgotten,
        };
    }
    let track = path.and_then(open_to_read);
    let track = track.as_ref().map(|t| t as &dyn RandomAccessSource);
    let mut kept = None;
    for r in &records {
        if tr.condition(r, track) == TrackCondition::Whole {
            continue;
        }
        match path.map(|p| keep_beside(&tr, r, track, p)) {
            Some(Ok(Some(copy))) => kept = Some(copy),
            // The store holds nothing whole: the file there is all there is.
            Some(Ok(None)) if track.is_some() => {}
            _ => return Forgot::NotForgotten,
        }
    }
    for r in &records {
        tr.abandon(r);
    }
    match kept {
        Some(copy) => Forgot::Kept(copy),
        None if open(&tr).is_some_and(|r| r.is_empty()) => Forgot::Forgotten,
        None => Forgot::NotForgotten,
    }
}

/// "<name> (original).<ext>" beside `path`, else "<name> (original 2).<ext>" and on: the first
/// name not taken, created here so that no file is ever overwritten.
fn new_copy_beside(path: &Path) -> io::Result<(PathBuf, std::fs::File)> {
    let folder = path.parent().ok_or(io::ErrorKind::NotFound)?;
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 1..=999 {
        let mark = if n == 1 {
            "original".to_string()
        } else {
            format!("original {n}")
        };
        let copy = folder.join(format!("{stem} ({mark}){ext}"));
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&copy)
        {
            Ok(f) => return Ok((copy, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Writes the whole copy `record`'s save kept beside the track at `path`, durably; `Ok(None)` when
/// the store holds none that verifies. A copy that could not be finished is removed again: it is
/// this function's own new file, never the user's.
fn keep_beside(
    tr: &TagRecovery,
    record: &JournalRecord,
    track: Option<&dyn RandomAccessSource>,
    path: &Path,
) -> io::Result<Option<PathBuf>> {
    let (copy, file) = new_copy_beside(path)?;
    let made = FileTargetFile::new(file).and_then(|out| {
        let kept = tr.keep_whole_copy(record, track, &out)?;
        if kept.is_some() {
            out.force()?;
            sync_directory(copy.parent().unwrap_or(Path::new(".")))?;
        }
        Ok(kept)
    });
    match made {
        Ok(Some(_)) => Ok(Some(copy)),
        Ok(None) => {
            let _ = std::fs::remove_file(&copy);
            Ok(None)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&copy);
            Err(e)
        }
    }
}

/// The snackbar after a Forget, when there is something to say.
pub fn forget_words(forgot: &Forgot) -> Option<String> {
    match forgot {
        Forgot::Forgotten | Forgot::Finished(Finished::Unchanged) => None,
        Forgot::Finished(f) => finish_words(&[(String::new(), *f)]),
        Forgot::Kept(copy) => Some(s::interrupted_forget_kept(
            &copy
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )),
        Forgot::NotForgotten => Some(s::interrupted_forget_refused().to_string()),
    }
}

/// The snackbar after a Finish (TagEditRefresh.kt `tagReportNotices` for a recovery): how many
/// were finished, undone, left as found, and still waiting.
pub fn finish_words(results: &[(String, Finished)]) -> Option<String> {
    let count = |f: Finished| results.iter().filter(|(_, x)| *x == f).count();
    let recovered = count(Finished::Recovered);
    let undone = count(Finished::Restored);
    let left = count(Finished::Foreign);
    let waiting = results.len() - recovered - undone - left;
    let parts: Vec<String> = [
        (recovered, s::tag_recovery_done as fn(usize) -> String),
        (undone, s::tag_recovery_undone),
        (left, s::tag_recovery_left),
        (waiting, s::tag_recovery_waiting),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, words)| words(n))
    .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// The snackbar at the start after a restore a stop had cut off: finished, undone, or left for
/// now (the restore's own "stopped part-way"), then a line for each file written after the stop,
/// which stays as it is, with the names its other versions were kept under beside it.
pub fn left_restore_words(left: &LeftRestore) -> String {
    let head = match left.way {
        Some(Recovered::RolledBack) => s::backup_cut_off_undone(),
        Some(_) => s::backup_cut_off_done(),
        None => s::backup_partial(),
    };
    let mut lines = vec![head.to_string()];
    for k in &left.kept {
        let names: Vec<String> = k
            .copies
            .iter()
            .map(|c| {
                c.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
            .collect();
        lines.push(crate::i18n::fmt(
            crate::i18n::tmpl::backup_cut_off_kept(),
            &[&k.file.display(), &names.join(", ")],
        ));
    }
    lines.join("\n")
}

/// The section's state.
#[derive(Debug, Default)]
pub struct Interrupted {
    /// The open records as last read.
    pub records: Vec<JournalRecord>,
    /// Files a Finish of this session tried and could not finish (`couldNotFinish`).
    pub could_not_finish: HashSet<String>,
    /// Files found not there (`missingAtFinish`).
    pub missing: HashSet<String>,
    /// Files the last read proved whole.
    pub whole: HashSet<String>,
    /// A read, Finish or Forget is under way.
    pub busy: bool,
    /// Another read was asked for while one ran.
    again: bool,
}

impl Interrupted {
    /// The keys of the files under repair, which the library leaves out: those that may be torn
    /// and were not proven whole.
    pub fn repairing(&self) -> HashSet<String> {
        self.records
            .iter()
            .filter(|r| may_be_torn(r.state) && !self.whole.contains(&r.target))
            .map(|r| r.target.clone())
            .collect()
    }
}

/// The section's messages.
#[derive(Clone, Debug)]
pub enum Is {
    /// Read the journal again.
    Refresh,
    Read(Arc<Read>),
    Finish,
    Finished(Arc<Vec<(String, Finished)>>),
    /// A row's Forget: the question.
    AskForget(Box<InterruptedSave>),
    /// The question's Forget.
    Forget,
    Forgotten(String, Arc<Forgot>),
}

fn is(i: Is) -> Message {
    Message::Interrupted(i)
}

impl App {
    /// The rows Settings shows, named from the library as scanned.
    pub fn interrupted_saves(&self) -> Vec<InterruptedSave> {
        let by_id: HashMap<&str, &lj_core::Track> = self
            .x
            .scanned
            .iter()
            .map(|t| (t.id.0.as_str(), t))
            .collect();
        let label_of = |key: &str| {
            let t = by_id.get(key)?;
            Some(if !lj_tags::kt::is_blank(&t.title) {
                t.title.clone()
            } else {
                t.path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            })
        };
        let i = &self.interrupted;
        interrupted_saves_of(
            &i.records,
            label_of,
            &i.could_not_finish,
            &i.missing,
            &i.whole,
        )
    }

    /// What the finishing of a restore the last stop cut off came to, said once: at the start,
    /// and after each message for one a later write finished (`lj_backup::device::lock_data`).
    pub(super) fn tell_left_restore(&mut self) -> Task<Message> {
        match lj_backup::device::take_left_restore(&self.deps.dirs.data) {
            Some(left) => self.tell(left_restore_words(&left)),
            None => Task::none(),
        }
    }

    /// A tag save is on its way: its file has an open record that is no interruption.
    fn saving_tags(&self) -> bool {
        matches!(
            self.x.dialog,
            Some(Dialog::Tags { saving: true, .. }) | Some(Dialog::Bulk { saving: true, .. })
        )
    }

    fn library_paths(&self) -> HashMap<String, PathBuf> {
        let keys: HashSet<&str> = self
            .interrupted
            .records
            .iter()
            .map(|r| r.target.as_str())
            .collect();
        self.x
            .scanned
            .iter()
            .filter(|t| keys.contains(t.id.0.as_str()))
            .map(|t| (t.id.0.clone(), t.path.clone()))
            .collect()
    }

    pub(super) fn update_interrupted(&mut self, m: Is) -> Task<Message> {
        let recovery = recovery_dir(&self.deps.dirs.data);
        match m {
            Is::Refresh => {
                if self.interrupted.busy || self.saving_tags() {
                    self.interrupted.again = true;
                    return Task::none();
                }
                self.interrupted.busy = true;
                let paths = self.library_paths();
                run_blocking(
                    move || Arc::new(read(&recovery, true, &paths)),
                    |r| is(Is::Read(r)),
                )
            }
            Is::Read(r) => {
                self.interrupted.busy = false;
                let mut tasks = Vec::new();
                if let Some(records) = &r.records {
                    let before = self.interrupted.repairing();
                    let i = &mut self.interrupted;
                    let open: HashSet<String> = records.iter().map(|r| r.target.clone()).collect();
                    i.records = records.clone();
                    i.whole = r.whole.clone();
                    i.could_not_finish.retain(|k| open.contains(k));
                    // Only what a look positively saw changes a note.
                    for (key, there) in &r.there {
                        if *there {
                            i.missing.remove(key);
                        } else {
                            i.missing.insert(key.clone());
                        }
                    }
                    i.missing.retain(|k| open.contains(k));
                    // Before the first scan of this session the scan's own build leaves them out.
                    if self.interrupted.repairing() != before && self.x.scanned_once {
                        tasks.push(self.rebuild_library());
                    }
                }
                if std::mem::take(&mut self.interrupted.again) {
                    tasks.push(self.update_interrupted(Is::Refresh));
                }
                Task::batch(tasks)
            }
            Is::Finish => {
                if self.interrupted.busy || self.saving_tags() {
                    return Task::none();
                }
                let paths = self.library_paths();
                let mut seen = HashSet::new();
                let files: Vec<(String, PathBuf)> = self
                    .interrupted
                    .records
                    .iter()
                    .filter(|r| seen.insert(r.target.clone()))
                    .filter_map(|r| {
                        let path = path_of(r, &paths)?;
                        Some((r.target.clone(), path))
                    })
                    .collect();
                if files.is_empty() {
                    return Task::none();
                }
                self.interrupted.busy = true;
                let moved = self.reread();
                self.run_writing(
                    move |writing| {
                        let done = finish_until(&recovery, &files, &|| writing.ending());
                        for ((_, path), (_, f)) in files.iter().zip(&done) {
                            if !matches!(f, Finished::Unchanged | Finished::Missing) {
                                moved(path);
                            }
                        }
                        Arc::new(done)
                    },
                    |done| finish_words(done),
                    |r| is(Is::Finished(r)),
                )
            }
            Is::Finished(results) => {
                self.interrupted.busy = false;
                let i = &mut self.interrupted;
                for (key, f) in results.iter() {
                    if f.finished() {
                        i.could_not_finish.remove(key);
                    } else {
                        i.could_not_finish.insert(key.clone());
                    }
                    if *f == Finished::Missing {
                        i.missing.insert(key.clone());
                    } else {
                        i.missing.remove(key);
                    }
                }
                let changed = results
                    .iter()
                    .any(|(_, f)| matches!(f, Finished::Recovered | Finished::Restored));
                let mut tasks = vec![self.update_interrupted(Is::Refresh)];
                if changed && !self.library.folders().is_empty() {
                    tasks.push(self.start_scan());
                }
                if let Some(words) = finish_words(&results) {
                    tasks.push(self.tell_result(words));
                }
                Task::batch(tasks)
            }
            Is::AskForget(save) => {
                if save.forgettable {
                    self.x.dialog = Some(Dialog::ForgetSave(save));
                }
                Task::none()
            }
            Is::Forget => {
                let Some(Dialog::ForgetSave(save)) = self.x.dialog.take() else {
                    return Task::none();
                };
                if self.interrupted.busy || self.saving_tags() {
                    return Task::none();
                }
                // A file can hold more than one open record; the row stands for all of them.
                let target = save.record.target.clone();
                let paths = self.library_paths();
                let path = self
                    .interrupted
                    .records
                    .iter()
                    .filter(|r| r.target == target)
                    .find_map(|r| path_of(r, &paths));
                self.interrupted.busy = true;
                let moved = self.reread();
                self.run_writing(
                    move |_| {
                        let forgot = forget(&recovery, &target, path.as_deref());
                        // It may have been finished on the way.
                        if let Some(path) = &path {
                            moved(path);
                        }
                        (target, Arc::new(forgot))
                    },
                    |(_, forgot)| forget_words(forgot),
                    |(t, f)| is(Is::Forgotten(t, f)),
                )
            }
            Is::Forgotten(target, forgot) => {
                self.interrupted.busy = false;
                if *forgot != Forgot::NotForgotten {
                    self.interrupted.could_not_finish.remove(&target);
                    self.interrupted.missing.remove(&target);
                }
                let mut tasks = vec![self.update_interrupted(Is::Refresh)];
                // A file finished, or a copy put beside it: the library reads its folders again.
                if matches!(*forgot, Forgot::Finished(_) | Forgot::Kept(_))
                    && !self.library.folders().is_empty()
                {
                    tasks.push(self.start_scan());
                }
                if let Some(words) = forget_words(&forgot) {
                    tasks.push(self.tell_result(words));
                }
                Task::batch(tasks)
            }
        }
    }
}

#[cfg(all(test, unix))]
#[path = "interrupted_lock_tests.rs"]
mod lock_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use lj_backup::device::KeptBeside;

    fn record(id: &str, target: &str, state: JournalState) -> JournalRecord {
        JournalRecord::new(id, target, state, 10, 10)
    }

    fn none() -> HashSet<String> {
        HashSet::new()
    }

    fn set(keys: &[&str]) -> HashSet<String> {
        keys.iter().map(|k| k.to_string()).collect()
    }

    /// A name that is no Unicode (an old disk on Linux): the record's text of it names no file.
    #[test]
    fn a_file_is_looked_for_by_its_real_name_when_the_record_could_not_write_it() {
        let real = PathBuf::from("/m/as the library has it.mp3");
        let library: HashMap<String, PathBuf> = [("/m/id.mp3".to_string(), real.clone())].into();
        let mut r = record("w1", "/m/id.mp3", JournalState::PatchPrepared);
        r.path = Some("/m/caf\u{FFFD}.mp3".into());
        assert_eq!(path_of(&r, &library), Some(real.clone()));
        // At the start, before the library is read.
        let by_id = lj_core::pathcodec::decode("/m/id.mp3");
        assert_eq!(path_of(&r, &HashMap::new()), by_id);
        r.path = Some("/m/whole.mp3".into());
        assert_eq!(path_of(&r, &library), Some("/m/whole.mp3".into()));
        r.path = None;
        assert_eq!(path_of(&r, &library), Some(real));
        assert_eq!(path_of(&r, &HashMap::new()), None);
    }

    // InterruptedSavesTest.kt: eachWaitingFileIsNamedOnceAndMarkedWhenItIsBeingRepaired. Unlike
    // the phone's, a file caught mid-patch is under repair too, unless its bytes prove it whole.
    #[test]
    fn each_waiting_file_is_named_once_and_marked_when_it_is_being_repaired() {
        let titles: HashMap<&str, &str> = [("1", "Zebra"), ("2", "Apple"), ("3", "Mango")].into();
        let saves = interrupted_saves_of(
            &[
                record("w1", "1", JournalState::PatchPrepared),
                record("w2", "2", JournalState::Replacing),
                record("w3", "2", JournalState::Replacing),
                record("w4", "Music/gone.flac", JournalState::ReplacePrepared),
                record("w5", "3", JournalState::PatchPrepared),
            ],
            |k| titles.get(k).map(|t| t.to_string()),
            &none(),
            &none(),
            &set(&["3"]),
        );
        let labels: Vec<_> = saves.iter().map(|s| s.label.clone().unwrap()).collect();
        assert_eq!(labels, ["Apple", "gone.flac", "Mango", "Zebra"]);
        let repair: Vec<_> = saves.iter().map(|s| s.under_repair).collect();
        assert_eq!(repair, [true, false, false, true]);
    }

    // aFileUnderRepairCanBeForgottenOnlyAfterAFinishCouldNotFinishIt, with every state in which
    // the track may be torn.
    #[test]
    fn a_file_under_repair_can_be_forgotten_only_after_a_finish_could_not_finish_it() {
        let records = [
            record("w1", "patching", JournalState::PatchPrepared),
            record("w2", "rolling back", JournalState::RollingBack),
            record("w3", "replacing", JournalState::Replacing),
            record("w4", "prepared", JournalState::ReplacePrepared),
            record("w5", "patched whole", JournalState::PatchPrepared),
        ];
        let whole = set(&["patched whole"]);
        let before: HashMap<String, bool> =
            interrupted_saves_of(&records, |_| None, &none(), &none(), &whole)
                .into_iter()
                .map(|s| (s.label.unwrap(), s.forgettable))
                .collect();
        assert_eq!(
            before,
            [
                ("patching".to_string(), false),
                ("rolling back".to_string(), false),
                ("replacing".to_string(), false),
                ("prepared".to_string(), true),
                ("patched whole".to_string(), true),
            ]
            .into()
        );
        let tried = set(&["patching", "rolling back", "replacing"]);
        let after = interrupted_saves_of(&records, |_| None, &tried, &none(), &whole);
        assert!(after.iter().all(|s| s.forgettable));
    }

    // aFileAFinishFoundNotThereSaysSo
    #[test]
    fn a_file_a_finish_found_not_there_says_so() {
        let records = [
            record("w1", "gone", JournalState::PatchPrepared),
            record("w2", "here", JournalState::PatchPrepared),
        ];
        let saves = interrupted_saves_of(
            &records,
            |_| None,
            &set(&["gone", "here"]),
            &set(&["gone"]),
            &none(),
        );
        let missing: HashMap<String, bool> = saves
            .into_iter()
            .map(|s| (s.label.unwrap(), s.missing))
            .collect();
        assert_eq!(
            missing,
            [("gone".to_string(), true), ("here".to_string(), false)].into()
        );
    }

    // aFileTheLibraryNoLongerHoldsIsNamedByWhereItWasNeverByItsId
    #[test]
    fn a_file_the_library_no_longer_holds_is_named_by_where_it_was_never_by_its_id() {
        let mut with_path = record(
            "w1",
            "content://media/external/audio/media/339",
            JournalState::PatchPrepared,
        );
        with_path.path = Some("/storage/emulated/0/Music/rec2.flac".into());
        let records = [
            with_path,
            record(
                "w2",
                "content://media/external/audio/media/340",
                JournalState::PatchPrepared,
            ),
        ];
        let saves = interrupted_saves_of(&records, |_| None, &none(), &none(), &none());
        let labels: Vec<_> = saves.into_iter().map(|s| s.label).collect();
        assert_eq!(labels, [Some("rec2.flac".to_string()), None]);
    }

    // aSongTheLibraryStillHoldsKeepsItsTitleOverThePath
    #[test]
    fn a_song_the_library_still_holds_keeps_its_title_over_the_path() {
        let mut r = record("w1", "1", JournalState::PatchPrepared);
        r.path = Some("/Music/01.flac".into());
        let saves = interrupted_saves_of(
            &[r],
            |k| (k == "1").then(|| "Daddy Cool".to_string()),
            &none(),
            &none(),
            &none(),
        );
        assert_eq!(saves[0].label.as_deref(), Some("Daddy Cool"));
    }

    #[test]
    fn a_finish_says_what_became_of_each_file() {
        let r = |f: &[Finished]| -> Vec<(String, Finished)> {
            f.iter()
                .enumerate()
                .map(|(i, x)| (i.to_string(), *x))
                .collect()
        };
        assert_eq!(finish_words(&[]), None);
        assert_eq!(
            finish_words(&r(&[Finished::Recovered, Finished::Recovered])),
            Some(s::tag_recovery_done(2))
        );
        assert_eq!(
            finish_words(&r(&[
                Finished::Restored,
                Finished::Missing,
                Finished::Waiting
            ])),
            Some(format!(
                "{}\n{}",
                s::tag_recovery_undone(1),
                s::tag_recovery_waiting(2)
            ))
        );
        assert_eq!(
            finish_words(&r(&[Finished::Foreign])),
            Some(s::tag_recovery_left(1))
        );
    }

    #[test]
    fn a_cut_off_restore_is_told_by_the_way_it_went_and_what_stays() {
        let left = |way, kept| LeftRestore { way, kept };
        assert_eq!(
            left_restore_words(&left(Some(Recovered::RolledForward), Vec::new())),
            s::backup_cut_off_done()
        );
        assert_eq!(
            left_restore_words(&left(Some(Recovered::RolledBack), Vec::new())),
            s::backup_cut_off_undone()
        );
        assert_eq!(
            left_restore_words(&left(None, Vec::new())),
            s::backup_partial()
        );
        let data = Path::new("data");
        let kept = vec![KeptBeside {
            file: data.join("hidden_tracks.txt"),
            copies: vec![
                data.join("hidden_tracks.txt.bad"),
                data.join("hidden_tracks.txt.bad.2"),
            ],
        }];
        assert_eq!(
            left_restore_words(&left(Some(Recovered::RolledBack), kept)),
            format!(
                "{}\n{} changed after the restore stopped, so it stays as it is. Its other \
                 versions are kept beside it: hidden_tracks.txt.bad, hidden_tracks.txt.bad.2",
                s::backup_cut_off_undone(),
                data.join("hidden_tracks.txt").display()
            )
        );
    }

    /// The program's parts as `main` joins them, over a silent output and no analysis models.
    fn deps(root: &Path) -> crate::Deps {
        let dirs = lj_core::AppDirs {
            data: root.join("data"),
            cache: root.join("cache"),
        };
        let mut core = lj_player::PlayerCore::new(
            lj_player::PlayerConfig {
                data_dir: Some(dirs.data.clone()),
                ..lj_player::PlayerConfig::default()
            },
            Arc::new(lj_audio::AppDecoders),
            Box::new(lj_audio::NullOutput::new(None)),
        );
        let smart = Arc::new(lj_smart_service::SmartService::start(
            lj_smart_service::ServiceConfig::new(dirs.data.clone()),
        ));
        core.set_smart_planner(smart.planner());
        let player = Arc::new(lj_player::Player::start(core));
        smart.connect(player.sender());
        let mut config = lj_app_analysis::Config::for_app(dirs.data.clone());
        config.models_dir = Some(root.join("models"));
        let analysis = Arc::new(lj_app_analysis::Analysis::start(config));
        crate::Deps {
            dirs,
            tag_reader: Arc::new(lj_audio::OwnTagReader),
            player,
            analysis,
            smart,
            outside: Default::default(),
            writing: Default::default(),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("lj-ui-left-restore-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::test_wait::gone_after_test(&root);
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::create_dir_all(root.join("cache")).unwrap();
        root
    }

    struct Killed;

    /// A restore of favourites "a" → "b", recent searches none → "s", hidden "h0" → "h" into
    /// `data`, the program killed at the `die_at`-th swap of a file into place.
    fn restore_killed(data: &Path, die_at: usize) {
        static QUIET: std::sync::Once = std::sync::Once::new();
        QUIET.call_once(|| {
            let default = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                if info.payload().downcast_ref::<Killed>().is_none() {
                    default(info);
                }
            }));
        });
        std::fs::write(data.join("favorites.txt"), "a").unwrap();
        std::fs::write(data.join("hidden_tracks.txt"), "h0").unwrap();
        let read = lj_backup::device::read_files(data).unwrap();
        let writes = vec![
            ("favorites.txt", b"b".to_vec()),
            ("recent_searches.txt", b"s".to_vec()),
            ("hidden_tracks.txt", b"h".to_vec()),
        ];
        let mut swaps = 0;
        let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            lj_backup::device::commit(data, &read, &writes, &mut |from, to| {
                swaps += 1;
                if swaps == die_at {
                    std::panic::panic_any(Killed);
                }
                std::fs::rename(from, to)
            })
        }));
        assert!(killed.is_err());
        assert!(lj_backup::device::restore_unfinished(data));
    }

    /// A start as `main` makes it, the cut-off restore finished before the window opens: what
    /// the window says at once.
    fn start(root: &Path) -> Option<String> {
        let _ = lj_backup::device::recover(&root.join("data"));
        let (a, _) = App::boot(deps(root));
        let said = a.x.snack.as_ref().map(|s| s.text.clone());
        a.deps.player.shutdown();
        said
    }

    fn read_data(root: &Path, name: &str) -> String {
        std::fs::read_to_string(root.join("data").join(name)).unwrap()
    }

    #[test]
    fn the_start_after_a_restore_was_cut_off_says_once_which_way_it_went() {
        // Killed before each swap: finished.
        for die_at in 1..=3 {
            let root = scratch(&format!("forward{die_at}"));
            restore_killed(&root.join("data"), die_at);
            assert_eq!(
                start(&root).as_deref(),
                Some(s::backup_cut_off_done()),
                "{die_at}"
            );
            assert_eq!(read_data(&root, "favorites.txt"), "b");
            assert_eq!(read_data(&root, "hidden_tracks.txt"), "h");
            assert_eq!(start(&root), None, "{die_at}: told again");
            let _ = std::fs::remove_dir_all(&root);
        }
        // A restored file lost: undone.
        let root = scratch("back");
        restore_killed(&root.join("data"), 3);
        std::fs::remove_file(root.join("data").join("hidden_tracks.txt.ljbackup-new")).unwrap();
        assert_eq!(start(&root).as_deref(), Some(s::backup_cut_off_undone()));
        assert_eq!(read_data(&root, "favorites.txt"), "a");
        assert_eq!(read_data(&root, "hidden_tracks.txt"), "h0");
        assert_eq!(start(&root), None);
        let _ = std::fs::remove_dir_all(&root);
        // A heart given after the stop: the file stays, and where its other versions went is
        // said.
        let root = scratch("kept");
        let data = root.join("data");
        restore_killed(&data, 2);
        std::fs::write(data.join("favorites.txt"), "b\nheart").unwrap();
        let said = start(&root).expect("told");
        assert_eq!(
            said,
            left_restore_words(&LeftRestore {
                way: Some(Recovered::RolledForward),
                kept: vec![KeptBeside {
                    file: data.join("favorites.txt"),
                    copies: vec![data.join("favorites.txt.bad")],
                }],
            })
        );
        assert!(said.contains(&data.join("favorites.txt").display().to_string()));
        assert!(said.ends_with("favorites.txt.bad"), "{said}");
        assert_eq!(read_data(&root, "favorites.txt"), "b\nheart");
        assert_eq!(read_data(&root, "favorites.txt.bad"), "a");
        assert_eq!(start(&root), None);
        let _ = std::fs::remove_dir_all(&root);
        // Neither way can be done now: said at each start while it is so.
        let root = scratch("left");
        let data = root.join("data");
        restore_killed(&data, 2);
        std::fs::remove_file(data.join("hidden_tracks.txt.ljbackup-new")).unwrap();
        std::fs::remove_file(data.join("favorites.txt.ljbackup-old")).unwrap();
        for _ in 0..2 {
            assert_eq!(start(&root).as_deref(), Some(s::backup_partial()));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The start's read of the journal has not ended (its thread waits on a drive that does not
    /// answer): however often a read is asked for, no other thread is started for it.
    #[test]
    fn a_read_of_the_journal_that_does_not_end_is_not_joined_by_others() {
        let root = scratch("one-read");
        let (mut a, _) = App::boot(deps(&root));
        assert!(a.interrupted.busy);
        for _ in 0..3 {
            assert_eq!(a.update_interrupted(Is::Refresh).units(), 0);
        }
        // Once it has ended, the ones asked for meanwhile are one.
        let read = Is::Read(Arc::new(Read::default()));
        assert!(a.update_interrupted(read).units() > 0);
        assert!(a.interrupted.busy && !a.interrupted.again);
        a.deps.player.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_start_s_word_on_a_merge_left_part_way_does_not_hide_its_word_on_a_cut_off_restore() {
        use super::super::duplicates::{Dp, Leftover};
        let root = scratch("and-merge");
        restore_killed(&root.join("data"), 1);
        let _ = lj_backup::device::recover(&root.join("data"));
        let (mut a, _) = App::boot(deps(&root));
        // The merge's finishing ends on its thread while the restore's words still show.
        let _ = a.update(Message::Duplicates(Dp::Leftover(Leftover::Stopped)));
        let said = a.x.snack.as_ref().map(|s| s.text.clone());
        assert_eq!(
            said,
            Some(format!(
                "{}\n{}",
                s::backup_cut_off_done(),
                s::dup_stopped()
            ))
        );
        // The same words again are not said twice.
        let _ = a.update(Message::Duplicates(Dp::Leftover(Leftover::Stopped)));
        assert_eq!(a.x.snack.as_ref().map(|s| s.text.clone()), said);
        a.deps.player.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cut_off_restore_the_start_could_not_finish_is_told_when_a_later_write_finishes_it() {
        let root = scratch("later");
        let data = root.join("data");
        restore_killed(&data, 2);
        // Neither way can be done at the start.
        let staged = data.join("hidden_tracks.txt.ljbackup-new");
        std::fs::remove_file(&staged).unwrap();
        std::fs::remove_file(data.join("favorites.txt.ljbackup-old")).unwrap();
        assert!(lj_backup::device::recover(&data).is_err());
        let (mut a, _) = App::boot(deps(&root));
        assert_eq!(
            a.x.snack.as_ref().map(|s| s.text.as_str()),
            Some(s::backup_partial())
        );
        a.x.snack = None;
        // The restored file is back (a drive returned): the next write of the data folder
        // finishes the restore (another test's commit under way leaves it for a later one).
        std::fs::write(&staged, "h").unwrap();
        let mut tries = 0;
        while lj_backup::device::restore_unfinished(&data) {
            drop(lj_backup::device::lock_data());
            tries += 1;
            assert!(tries < 2_000, "never finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(read_data(&root, "hidden_tracks.txt"), "h");
        // The window's next message, whatever it is, says so; once.
        let _ = a.update(Message::Nothing);
        assert_eq!(
            a.x.snack.as_ref().map(|s| s.text.as_str()),
            Some(s::backup_cut_off_done())
        );
        a.x.snack = None;
        let _ = a.update(Message::Nothing);
        assert!(a.x.snack.is_none());
        a.deps.player.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
}
