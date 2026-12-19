// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Settings → Library → Interrupted saves (SettingsScreens.kt's `LibrarySettings`,
//! InterruptedSaves.kt, TagWriteCoordinator.kt): the files whose tag save was cut off — the
//! program closed, the machine went down — listed by name, with the phone's "Finish now" and,
//! per file, "Forget" after its question.
//!
//! As on the phone: the journal is read off the window's thread, when the program starts, when
//! the section opens and after every save, Finish or Forget, never on a timer. A save of a file
//! with an interrupted save finishes that one first (`tagform::save`). One lock ([`store`]) keeps
//! saves, recovery and the sweep of the journal's folder apart (`TagWriteStoreLock`).
//!
//! Unlike the phone, which marks only a file caught mid-replace: a file is under repair whenever
//! the save may have left it torn — mid-patch (`PatchPrepared`), mid-roll-back (`RollingBack`)
//! or mid-replace (`Replacing`) — unless its bytes prove it whole, its original or the edit
//! (`TagRecovery::condition`). Such a file is left out of the library until it is finished
//! (TagEditRefresh.kt `withoutFilesUnderRepair`) and can be forgotten only once a Finish could
//! not finish it. Only a file proven whole is said to stay exactly as it is.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use iced::Task;
use lj_tags::tag_io::RandomAccessSource;
use lj_tags::write::{
    FileRecoveryDirectory, FileTargetFile, JournalRecord, JournalState, Outcome, TagRecovery,
    TrackCondition,
};

use super::extra::{run_blocking, Dialog};
use super::{App, Message};
use crate::strings as s;

static STORE: Mutex<()> = Mutex::new(());

/// The one lock every tag save, recovery and sweep of the journal's folder holds.
pub fn store() -> MutexGuard<'static, ()> {
    STORE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The journal's folder in the data folder.
pub fn recovery_dir(data: &Path) -> PathBuf {
    data.join("tag-recovery")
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

/// Whether every one of `records` finds the track at `path` whole.
fn all_whole(tr: &TagRecovery, records: &[&JournalRecord], path: Option<&Path>) -> bool {
    let track = path.and_then(open_to_read);
    records.iter().all(|r| {
        tr.condition(r, track.as_ref().map(|t| t as &dyn RandomAccessSource))
            == TrackCondition::Whole
    })
}

/// Where `record`'s file is: the path its record kept, else the library's.
fn path_of(record: &JournalRecord, paths: &HashMap<String, PathBuf>) -> Option<PathBuf> {
    record
        .path
        .as_ref()
        .map(PathBuf::from)
        .or_else(|| paths.get(&record.target).cloned())
}

/// Reads the open records (TagWriteCoordinator.kt:334 `refreshRecovery`): first the sweep of
/// what finished saves left, when nothing is being saved, then a read-only look at each waiting
/// file at the path its record kept, else at the library's (`paths`).
pub fn read(recovery: &Path, sweep: bool, paths: &HashMap<String, PathBuf>) -> Read {
    if !recovery.is_dir() {
        return Read {
            records: Some(Vec::new()),
            ..Read::default()
        };
    }
    // Held through the looks too: a save between the journal's read and a look at the bytes
    // would make the look a guess.
    let _lock = store();
    let dir = FileRecoveryDirectory::new(recovery);
    let tr = TagRecovery::new(&dir, None);
    if sweep {
        tr.sweep();
    }
    let records = tr.pending().ok();
    let mut there = HashMap::new();
    let mut whole = HashSet::new();
    let mut looked = HashSet::new();
    for r in records.iter().flatten() {
        if !looked.insert(r.target.clone()) {
            continue;
        }
        let path = path_of(r, paths);
        let same: Vec<&JournalRecord> = records
            .iter()
            .flatten()
            .filter(|x| x.target == r.target)
            .collect();
        if all_whole(&tr, &same, path.as_deref()) {
            whole.insert(r.target.clone());
        }
        if let Some(path) = path {
            match std::fs::metadata(&path) {
                Ok(_) => {
                    there.insert(r.target.clone(), true);
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    there.insert(r.target.clone(), false);
                }
                Err(_) => {}
            }
        }
    }
    Read {
        records,
        there,
        whole,
    }
}

/// Finishes `key`'s interrupted saves on the file at `path`, and only those
/// (TagWriteCoordinator.kt:977 `recoverKey`, opened as `withOpened`). The caller holds [`store`].
pub fn recover_key(recovery: &Path, key: &str, path: &Path) -> Finished {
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
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Finished::ReadOnly,
        Err(_) => return Finished::Failed,
    };
    let outcomes: Vec<Outcome> = records.iter().map(|r| tr.recover(r, &file)).collect();
    if outcomes.contains(&Outcome::Stuck) {
        Finished::Waiting
    } else if outcomes.contains(&Outcome::Foreign) {
        Finished::Foreign
    } else if outcomes.contains(&Outcome::Completed) {
        Finished::Recovered
    } else {
        Finished::Restored
    }
}

/// "Finish now": every waiting file, one at a time, under the lock, then the sweep
/// (TagWriteCoordinator.kt `enqueueRecovery`, `complete`).
pub fn finish(recovery: &Path, files: &[(String, PathBuf)]) -> Vec<(String, Finished)> {
    let out = files
        .iter()
        .map(|(key, path)| {
            let _lock = store();
            (key.clone(), recover_key(recovery, key, path))
        })
        .collect();
    let _lock = store();
    TagRecovery::new(&FileRecoveryDirectory::new(recovery), None).sweep();
    out
}

/// "Forget": every open record of the file is given up, its saved bytes deleted
/// (TagWriteCoordinator.kt:417 `forget`, `TagRecovery.abandon`).
pub fn forget(recovery: &Path, records: &[JournalRecord]) {
    let _lock = store();
    let dir = FileRecoveryDirectory::new(recovery);
    let tr = TagRecovery::new(&dir, None);
    for r in records {
        tr.abandon(r);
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
    Forgotten(String),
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
                        let path = r
                            .path
                            .as_ref()
                            .map(PathBuf::from)
                            .or_else(|| paths.get(&r.target).cloned())?;
                        Some((r.target.clone(), path))
                    })
                    .collect();
                if files.is_empty() {
                    return Task::none();
                }
                self.interrupted.busy = true;
                run_blocking(
                    move || Arc::new(finish(&recovery, &files)),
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
                    tasks.push(self.show_snack(words));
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
                let records: Vec<JournalRecord> = self
                    .interrupted
                    .records
                    .iter()
                    .filter(|r| r.target == target)
                    .cloned()
                    .collect();
                self.interrupted.busy = true;
                run_blocking(
                    move || {
                        forget(&recovery, &records);
                        target
                    },
                    |t| is(Is::Forgotten(t)),
                )
            }
            Is::Forgotten(target) => {
                self.interrupted.busy = false;
                self.interrupted.could_not_finish.remove(&target);
                self.interrupted.missing.remove(&target);
                self.update_interrupted(Is::Refresh)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, target: &str, state: JournalState) -> JournalRecord {
        JournalRecord::new(id, target, state, 10, 10)
    }

    fn none() -> HashSet<String> {
        HashSet::new()
    }

    fn set(keys: &[&str]) -> HashSet<String> {
        keys.iter().map(|k| k.to_string()).collect()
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
}
