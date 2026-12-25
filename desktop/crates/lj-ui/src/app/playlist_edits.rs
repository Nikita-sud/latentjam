// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listener's changes of the playlists, written off the window's thread.
//!
//! `playlists.txt` is read, changed and written whole, which takes long for a playlist of tens of
//! thousands of songs or on a slow disk. The window makes each change in its own list at once
//! ([`Edit::apply`]) and leaves the file to one thread ([`Writer`]): it takes the changes in the
//! order they were made, those that wait together in one write, each time on what the file holds
//! then, so a change made meanwhile by anyone else is kept. The window hears how each went
//! ([`Written`]), with the list as the file has it now when that is not what the window shows.
//!
//! What must see every change on the disk (the end of the program, a duplicate merge, a backup)
//! waits for them first ([`wait_until_written`]). One that failed once the window is gone is said
//! at the next start ([`take_untold`]).

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use iced::futures::channel::mpsc;
use lj_library::playlist::{ids_in_unread, now_millis, PlaylistStore};
use lj_library::{kt, DefaultPlaylists, FilePlaylistStore, Playlist, PlaylistTrackChange, TrackId};

/// One change of the playlists.
#[derive(Clone, Debug)]
pub enum Edit {
    /// New playlists, each put first in its turn: one named by hand (`named`), or one per
    /// imported file.
    Create {
        new: Vec<Playlist>,
        named: bool,
    },
    Rename {
        id: String,
        name: String,
    },
    Delete {
        id: String,
        /// It was open when it was deleted.
        open: bool,
    },
    /// A deleted playlist put back in its place.
    Restore(Box<Playlist>, usize),
    /// Another cover, or none of its own; `previous`: the one before.
    Artwork {
        id: String,
        reference: Option<String>,
        previous: Option<String>,
    },
    Add {
        id: String,
        tracks: Vec<String>,
    },
    Remove {
        id: String,
        tracks: Vec<String>,
    },
    /// Removed tracks put back, only while nothing else changed since.
    PutBack(String, Box<PlaylistTrackChange>),
    /// The track at `from` moved to `to`.
    MoveTrack {
        id: String,
        track: String,
        from: usize,
        to: usize,
    },
    /// Another place in the list of playlists.
    Move {
        id: String,
        to: usize,
    },
    Smart {
        id: String,
        on: bool,
    },
}

/// What a change did to a list of playlists.
#[derive(Clone, Debug, PartialEq)]
pub enum Done {
    Yes,
    /// Nothing: its playlist is gone, or no longer as the change needs it.
    No,
    Removed(Box<PlaylistTrackChange>),
    Deleted(Box<Playlist>, usize),
}

fn trimmed(name: &str) -> String {
    // The words of `DefaultPlaylists` for a playlist left without a name.
    match kt::trim(name) {
        "" => "Untitled playlist".to_string(),
        name => name.to_string(),
    }
}

fn track_ids(ids: &[String]) -> Vec<TrackId> {
    ids.iter().map(TrackId::new).collect()
}

fn holds(ids: &[String], expected: &[TrackId]) -> bool {
    ids.len() == expected.len() && ids.iter().zip(expected).all(|(a, b)| *a == b.0)
}

impl Edit {
    /// Makes the change in `list`, as `lj_library::DefaultPlaylists` makes it in its store. Made
    /// a second time on a list that has it already it changes nothing, except that a track taken
    /// off and added again since goes to the end again.
    pub fn apply(&self, list: &mut Vec<Playlist>) -> Done {
        let at = |list: &[Playlist], id: &str| list.iter().position(|p| p.id == id);
        match self {
            Edit::Create { new, .. } => {
                if new.iter().any(|p| at(list, &p.id).is_some()) {
                    return Done::No;
                }
                for p in new {
                    list.insert(0, p.clone());
                }
            }
            Edit::Rename { id, name } => match at(list, id) {
                Some(i) => list[i].name = trimmed(name),
                None => return Done::No,
            },
            Edit::Delete { id, .. } => match at(list, id) {
                Some(i) => return Done::Deleted(Box::new(list.remove(i)), i),
                None => return Done::No,
            },
            Edit::Restore(playlist, index) => {
                if at(list, &playlist.id).is_none() {
                    list.insert((*index).min(list.len()), (**playlist).clone());
                }
            }
            Edit::Artwork { id, reference, .. } => match at(list, id) {
                Some(i) => list[i].custom_artwork_ref.clone_from(reference),
                None => return Done::No,
            },
            Edit::Add { id, tracks } => {
                let Some(i) = at(list, id) else {
                    return Done::No;
                };
                let new: Vec<String> = {
                    let mut seen: HashSet<&str> =
                        list[i].track_ids.iter().map(String::as_str).collect();
                    (tracks.iter())
                        .filter(|t| !kt::is_blank(t) && seen.insert(t))
                        .cloned()
                        .collect()
                };
                list[i].track_ids.extend(new.iter().cloned());
                list[i].added_track_ids.extend(new);
            }
            Edit::Remove { id, tracks } => {
                let Some(i) = at(list, id) else {
                    return Done::No;
                };
                let p = &mut list[i];
                let (before, added_before) =
                    (track_ids(&p.track_ids), track_ids(&p.added_track_ids));
                let off: HashSet<&str> = tracks.iter().map(String::as_str).collect();
                p.track_ids.retain(|t| !off.contains(t.as_str()));
                p.added_track_ids.retain(|t| !off.contains(t.as_str()));
                return Done::Removed(Box::new(PlaylistTrackChange {
                    before,
                    after: track_ids(&p.track_ids),
                    added_before,
                    added_after: track_ids(&p.added_track_ids),
                }));
            }
            Edit::PutBack(id, change) => {
                let same = |p: &Playlist| {
                    holds(&p.track_ids, &change.after)
                        && holds(&p.added_track_ids, &change.added_after)
                };
                match at(list, id).filter(|&i| same(&list[i])) {
                    Some(i) => list[i] = change.reverted_in(&list[i]),
                    None => return Done::No,
                }
            }
            Edit::MoveTrack {
                id,
                track,
                from,
                to,
            } => {
                let there =
                    |p: &Playlist| p.track_ids.get(*from) == Some(track) && *to < p.track_ids.len();
                match at(list, id).filter(|&i| there(&list[i])) {
                    Some(i) => {
                        let t = list[i].track_ids.remove(*from);
                        list[i].track_ids.insert(*to, t);
                    }
                    None => return Done::No,
                }
            }
            Edit::Move { id, to } => match at(list, id) {
                Some(i) => {
                    let p = list.remove(i);
                    list.insert((*to).min(list.len()), p);
                }
                None => return Done::No,
            },
            Edit::Smart { id, on } => match at(list, id) {
                Some(i) => list[i].include_in_smart = *on,
                None => return Done::No,
            },
        }
        Done::Yes
    }

    /// New playlists of (name, tracks), with ids `list` does not have: `pl-<clock>-<count>`, as
    /// the phones make them.
    pub fn new_playlists(list: &[Playlist], new: Vec<(String, Vec<TrackId>)>) -> Vec<Playlist> {
        let mut taken: HashSet<String> = list.iter().map(|p| p.id.clone()).collect();
        (new.into_iter())
            .map(|(name, tracks)| {
                let now = now_millis();
                let id = (taken.len()..)
                    .map(|k| format!("pl-{now}-{k}"))
                    .find(|id| !taken.contains(id))
                    .unwrap_or_default();
                taken.insert(id.clone());
                let mut seen = HashSet::new();
                let tracks = (tracks.into_iter().map(|t| t.0))
                    .filter(|t| !kt::is_blank(t) && seen.insert(t.clone()))
                    .collect();
                let mut p = Playlist::new(id, trimmed(&name), tracks);
                p.created_at_ms = now;
                p
            })
            .collect()
    }
}

/// How one change went.
#[derive(Debug)]
pub struct Written {
    /// The change's number ([`Writer::push`]).
    pub number: u64,
    pub edit: Arc<Edit>,
    /// What it did to the file; an error when the file could not be read or written, and holds
    /// nothing of the change.
    pub result: Result<Done, String>,
    /// The playlists of the file after it and those written with it, on the last of them, unless
    /// they are what the window's list became by the same changes.
    pub list: Option<Vec<Playlist>>,
    /// The file holds a playlist this version cannot read.
    pub unread: bool,
    /// The file could be read.
    pub known: bool,
}

impl Written {
    /// The listener is to hear of it: it could not be written, or the file, changed by someone
    /// else, does not take it.
    fn failed(&self) -> bool {
        match (&self.result, &*self.edit) {
            (Err(_), _) => true,
            (Ok(Done::No), Edit::PutBack(..) | Edit::Create { .. }) => true,
            (Ok(_), _) => false,
        }
    }
}

/// The store of the window's lists, which the writing thread shares: what it held at its last
/// read or write is what the window's list started from.
pub type FilePlaylists = DefaultPlaylists<FilePlaylistStore>;

struct Job {
    number: u64,
    edit: Arc<Edit>,
    playlists: Arc<FilePlaylists>,
    _unwritten: Unwritten,
}

#[derive(Default)]
struct Line {
    jobs: VecDeque<Job>,
    /// A thread takes the jobs.
    running: bool,
    last: u64,
    done: VecDeque<Written>,
    bell: Option<mpsc::UnboundedSender<()>>,
}

/// The line of changes to be written, and of those that were.
#[derive(Clone)]
pub struct Writer {
    line: Arc<Mutex<Line>>,
    /// The data folder the playlists are in.
    data: Arc<Path>,
}

impl Writer {
    pub fn in_dir(data: &Path) -> Writer {
        Writer {
            line: Arc::default(),
            data: Arc::from(data),
        }
    }

    fn line(&self) -> MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Rings whenever a change was written, or was not ([`Writer::take_written`]).
    pub fn listen(&self) -> mpsc::UnboundedReceiver<()> {
        let (tx, rx) = mpsc::unbounded();
        self.line().bell = Some(tx);
        rx
    }

    /// Has `edit` written after all before it; its number.
    pub fn push(&self, playlists: &Arc<FilePlaylists>, edit: Arc<Edit>) -> u64 {
        let mut line = self.line();
        line.last += 1;
        let number = line.last;
        line.jobs.push_back(Job {
            number,
            edit,
            playlists: Arc::clone(playlists),
            _unwritten: Unwritten::new(),
        });
        if std::mem::replace(&mut line.running, true) {
            return number;
        }
        drop(line);
        let writer = self.clone();
        let started = std::thread::Builder::new()
            .name("lj-playlists".into())
            .spawn(move || writer.run());
        if let Err(e) = started {
            // Written here rather than not at all.
            eprintln!("[stores] playlists are written without a thread: {e}");
            self.run();
        }
        number
    }

    pub fn take_written(&self) -> Vec<Written> {
        let mut line = self.line();
        // The window says them.
        take_untold(&self.data);
        line.done.drain(..).collect()
    }

    fn run(&self) {
        loop {
            let mut jobs = {
                let mut line = self.line();
                if line.jobs.is_empty() {
                    line.running = false;
                    return;
                }
                std::mem::take(&mut line.jobs)
            };
            let done = write(jobs.make_contiguous());
            let mut line = self.line();
            if done.iter().any(Written::failed) {
                untold().insert(self.data.to_path_buf());
            }
            line.done.extend(done);
            if let Some(bell) = &line.bell {
                let _ = bell.unbounded_send(());
            }
            // `jobs` go here: what waits for them finds their answers in.
        }
    }

    /// Whether nothing is being written or waits to be.
    #[cfg(test)]
    pub fn idle(&self) -> bool {
        !self.line().running
    }
}

/// Makes `jobs` in the file, in their order, in one write.
fn write(jobs: &[Job]) -> Vec<Written> {
    let Some(last) = jobs.last() else {
        return Vec::new();
    };
    let playlists = &last.playlists;
    let _data = lj_backup::device::lock_data();
    // The window's list became this by the same changes.
    let mut expected = playlists.last_read();
    for job in jobs {
        job.edit.apply(&mut expected);
    }
    let mut results = Vec::with_capacity(jobs.len());
    let written = unread_ids(playlists, jobs).and_then(|taken| {
        playlists.update(|mut list| {
            results = (jobs.iter())
                .map(|job| match &*job.edit {
                    Edit::Create { new, .. } if new.iter().any(|p| taken.contains(&p.id)) => {
                        Done::No
                    }
                    edit => edit.apply(&mut list),
                })
                .collect();
            list
        })
    });
    let failed = written.as_ref().err().map(io::Error::to_string);
    // A failed one left nothing in the file: the window goes back to what is there.
    let known = written.is_ok() || playlists.all().is_ok();
    let list = Some(playlists.last_read()).filter(|list| failed.is_some() || *list != expected);
    let unread = playlists.last_read_left_some();
    let mut done: Vec<Written> = (jobs.iter().enumerate())
        .map(|(i, job)| Written {
            number: job.number,
            edit: Arc::clone(&job.edit),
            result: match &failed {
                Some(e) => Err(e.clone()),
                None => Ok(results.get(i).cloned().unwrap_or(Done::No)),
            },
            list: None,
            unread,
            known,
        })
        .collect();
    if let Some(last) = done.last_mut() {
        last.list = list;
    }
    done
}

/// The ids in the store's lines this version cannot read, which no new playlist may take; looked
/// at only when one of `jobs` makes one.
fn unread_ids(playlists: &FilePlaylists, jobs: &[Job]) -> io::Result<HashSet<String>> {
    if !jobs.iter().any(|j| matches!(*j.edit, Edit::Create { .. })) {
        return Ok(HashSet::new());
    }
    let lines = playlists.with_store(PlaylistStore::read)?;
    Ok(lines.iter().flat_map(|l| ids_in_unread(l)).collect())
}

/// The data folders with a change that failed and that the window has not heard of.
static UNTOLD: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn untold() -> MutexGuard<'static, BTreeSet<PathBuf>> {
    UNTOLD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a change of the playlists in `data` failed and the window has not heard of it; said
/// once.
pub fn take_untold(data: &Path) -> bool {
    untold().remove(data)
}

static UNWRITTEN: Mutex<usize> = Mutex::new(0);
static WRITTEN: Condvar = Condvar::new();

/// Counts one change from when it is made until it is in the file, or failed.
struct Unwritten(());

impl Unwritten {
    fn new() -> Unwritten {
        *UNWRITTEN.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Unwritten(())
    }
}

impl Drop for Unwritten {
    fn drop(&mut self) {
        *UNWRITTEN.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
        WRITTEN.notify_all();
    }
}

/// Whether a change of the playlists is on its way to the file.
pub fn unwritten() -> bool {
    *UNWRITTEN.lock().unwrap_or_else(PoisonError::into_inner) > 0
}

/// Returns once every change of the playlists made so far is in the file, or failed. Never
/// called while holding the data folder's lock, which the writing takes.
pub fn wait_until_written() {
    let left = UNWRITTEN.lock().unwrap_or_else(PoisonError::into_inner);
    let _left = WRITTEN
        .wait_while(left, |left| *left > 0)
        .unwrap_or_else(PoisonError::into_inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use lj_library::PlaylistStore;

    #[derive(Default)]
    struct Memory(Vec<String>);

    impl PlaylistStore for Memory {
        fn read(&mut self) -> io::Result<Vec<String>> {
            Ok(self.0.clone())
        }

        fn write(&mut self, lines: &[String]) -> io::Result<()> {
            self.0 = lines.to_vec();
            Ok(())
        }
    }

    /// Every change does in the window's list what `DefaultPlaylists` does in its store.
    #[test]
    fn a_change_is_the_one_the_library_makes() {
        let store = DefaultPlaylists::new(Memory::default());
        let mut list: Vec<Playlist> = Vec::new();
        let mut seed = 7_u64;
        let mut pick = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % n
        };
        let track = |n: usize| ["a", "b", "c", "d", "e", " ", "f"][n].to_string();
        let mut last_change = None;
        for step in 0..3_000 {
            let place = pick(5);
            let id = (list.get(place)).map_or_else(|| "gone".to_string(), |p| p.id.clone());
            let tracks: Vec<String> = (0..pick(4)).map(|_| track(pick(7))).collect();
            let ids = track_ids(&tracks);
            let edit = match pick(10) {
                0 if list.len() < 5 => {
                    let new = Edit::new_playlists(&list, vec![(" Mine ".into(), ids)]);
                    store.restore(&new[0], 0).unwrap();
                    assert_eq!(new[0].name, "Mine");
                    Edit::Create { new, named: true }
                }
                1 => {
                    let name = [" ", "Road ", "Gym"][pick(3)].to_string();
                    store.rename(&id, &name).unwrap();
                    Edit::Rename { id, name }
                }
                2 if step % 3 == 0 => {
                    let gone = list.get(place).cloned();
                    store.delete(&id).unwrap();
                    let edit = Edit::Delete { id, open: false };
                    let done = edit.apply(&mut list);
                    if let Some(gone) = gone {
                        assert_eq!(done, Done::Deleted(Box::new(gone.clone()), place));
                        let at = pick(6);
                        store.restore(&gone, at as i64).unwrap();
                        Edit::Restore(Box::new(gone), at)
                    } else {
                        assert_eq!(done, Done::No);
                        edit
                    }
                }
                3 => {
                    let reference = [None, Some("one".to_string())][pick(2)].clone();
                    store.set_artwork(&id, reference.as_deref()).unwrap();
                    Edit::Artwork {
                        id,
                        reference,
                        previous: None,
                    }
                }
                4 | 5 => {
                    store.add_tracks(&id, &ids).unwrap();
                    Edit::Add { id, tracks }
                }
                6 => {
                    let change = store.remove_tracks(&id, &ids).unwrap();
                    last_change = change.clone().map(|c| (id.clone(), Box::new(c)));
                    let edit = Edit::Remove { id, tracks };
                    let done = edit.apply(&mut list);
                    assert_eq!(
                        done,
                        change.map_or(Done::No, |c| Done::Removed(Box::new(c)))
                    );
                    edit
                }
                7 => match last_change.take() {
                    Some((id, change)) => {
                        let back = store.restore_tracks_if_unchanged(&id, &change).unwrap();
                        let edit = Edit::PutBack(id, change);
                        assert_eq!(edit.apply(&mut list) != Done::No, back);
                        assert_eq!(store.all().unwrap(), list, "step {step}");
                        continue;
                    }
                    None => continue,
                },
                8 => {
                    let to = pick(6);
                    store.move_to(&id, to as i64).unwrap();
                    Edit::Move { id, to }
                }
                _ => {
                    let Some(p) = list.get(place) else {
                        continue;
                    };
                    let (from, to) = (pick(5), pick(5));
                    let before = p.track_ids.clone();
                    let Some(track) = before.get(from).cloned() else {
                        continue;
                    };
                    let mut after = before.clone();
                    after.remove(from);
                    if to <= after.len() {
                        after.insert(to, track.clone());
                        let (before, after) = (track_ids(&before), track_ids(&after));
                        store
                            .replace_tracks_if_unchanged(&id, &before, &after, None, None)
                            .unwrap();
                    }
                    Edit::MoveTrack {
                        id,
                        track,
                        from,
                        to,
                    }
                }
            };
            edit.apply(&mut list);
            let kept = store.all().unwrap();
            assert_eq!(kept.len(), list.len());
            assert_eq!(kept, list, "step {step}: {edit:?}");
        }
        assert!(list.iter().any(|p| !p.track_ids.is_empty()));
    }
}
