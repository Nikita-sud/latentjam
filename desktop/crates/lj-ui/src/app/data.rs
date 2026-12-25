// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The listener's own lists, in the phone's files and formats inside the data folder:
//! favorites (`favorites.txt`), playlists (`playlists.txt`), tracks hidden with "Remove from
//! LatentJam" (`hidden_tracks.txt`) and recent searches (`recent_searches.txt`). Each is
//! replaced whole (written beside, then renamed over). The window keeps a copy in memory; a
//! failed write leaves the copy as the file is. They are small and written at once, but the
//! playlists, which may hold tens of thousands of songs: those are changed in the copy and
//! written on a thread of their own (`playlist_edits`).

use std::collections::{BTreeSet, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};

use lj_history::favorites::{Favorites, FavoritesChange};
use lj_history::files::{names, LinesFile};
use lj_history::linked::LinkedMap;
use lj_history::recent_searches::{RecentSearchFile, RecentSearches};
use lj_history::smart_exclusions::{SmartExclusionState, SmartExclusions};
use lj_history::types::{TrackId as HistoryId, TrackStats};
use lj_library::hidden_tracks::HiddenTracks;
use lj_library::{kt, DefaultPlaylists, FilePlaylistStore, Playlist, PlaylistTrackChange, TrackId};

use super::playlist_edits::{Done, Edit, FilePlaylists, Writer, Written};

/// How many recent searches the page shows (the phone's `DEFAULT_LIMIT`).
pub const RECENT_SHOWN: usize = 8;

pub struct Stores {
    dir: PathBuf,
    /// [`lj_backup::device::restore_generation`] when the files were read.
    generation: u64,
    favorites: Favorites<LinesFile>,
    playlists: Arc<FilePlaylists>,
    /// Writes the changes of the playlists.
    writer: Writer,
    /// The changes made in [`Stores::playlist_list`] whose writing was not heard of yet, with
    /// their numbers.
    unwritten: VecDeque<(u64, Arc<Edit>)>,
    /// The playlists were read anew while some were unwritten, so it is not known which of them
    /// that read had: read once more when all are written.
    read_again: bool,
    /// The playlists' file holds one this version cannot read.
    unread_playlists: bool,
    hidden: HiddenTracks,
    recent: RecentSearches<RecentSearchFile>,
    exclusions_file: SmartExclusions<LinesFile>,
    /// What SMART must not recommend (the phone's `smart_exclusions.txt`).
    pub exclusions: SmartExclusionState,
    /// Changes whenever the favorites or the playlists do (SMART reads both).
    pub lists_revision: u64,
    /// How many of those were hearts.
    hearts_revision: u64,
    /// Changes whenever the exclusions do.
    pub exclusions_revision: u64,
    /// Whether the favourites, the playlists, the hidden tracks and the exclusions were read (once is enough:
    /// a later failed read keeps the lists as last read). Until then their lists are empty only
    /// because nothing could be read, and nothing may be diffed against them or written from
    /// them as if they were the listener's (no heart time dropped, no merge record forgotten).
    pub favorites_known: bool,
    pub playlists_known: bool,
    pub hidden_known: bool,
    pub exclusions_known: bool,
    /// The favourites as they were first read, until the window takes them
    /// ([`Stores::take_first_favorites`]): when that read came with a change (a heart given while
    /// they were not yet known), the change is diffed against this list, not taken for part of
    /// it, so the new heart gets its time.
    first_favorites: Option<Vec<String>>,
    /// A duplicate merge or its undo is writing these files on its own thread: the window's
    /// changes of them are refused (and [`Stores::refused`] says one was) rather than waiting on
    /// the window's thread for the data folder's lock, which the merge holds for as long as it
    /// rewrites the listening history (about a quarter of a second for 200,000 listens on a fast
    /// disk, seconds on a slow one).
    pub held: bool,
    /// A change was refused while [`Stores::held`] (the window says so, then clears this).
    pub refused: bool,
    /// Newest first, as the file.
    pub favorite_list: Vec<String>,
    pub favorite_set: HashSet<String>,
    pub playlist_list: Vec<Playlist>,
    pub hidden_set: BTreeSet<String>,
    pub recent_list: Vec<String>,
    /// How many queries are kept, the ones past the shown included.
    pub recent_total: usize,
}

impl Stores {
    pub fn open(dir: &Path) -> Stores {
        // Read before the files: a restore committed in between makes the next write read again.
        let generation = lj_backup::device::restore_generation();
        let mut s = Stores {
            dir: dir.to_path_buf(),
            generation,
            favorites: Favorites::new(LinesFile::new(dir.join(names::FAVORITES))),
            playlists: Arc::new(DefaultPlaylists::new(FilePlaylistStore::in_dir(dir))),
            writer: Writer::in_dir(dir),
            unwritten: VecDeque::new(),
            read_again: false,
            unread_playlists: false,
            hidden: HiddenTracks::in_dir(dir),
            recent: RecentSearches::new(RecentSearchFile::new(dir.join(names::RECENT_SEARCHES))),
            exclusions_file: SmartExclusions::new(LinesFile::new(
                dir.join(names::SMART_EXCLUSIONS),
            )),
            exclusions: SmartExclusionState::default(),
            lists_revision: 0,
            hearts_revision: 0,
            exclusions_revision: 0,
            favorites_known: false,
            playlists_known: false,
            hidden_known: false,
            exclusions_known: false,
            first_favorites: None,
            held: false,
            refused: false,
            favorite_list: Vec::new(),
            favorite_set: HashSet::new(),
            playlist_list: Vec::new(),
            hidden_set: BTreeSet::new(),
            recent_list: Vec::new(),
            recent_total: 0,
        };
        s.reload();
        s
    }

    /// The files read anew (after a restore or a duplicate merge wrote them), keeping what this
    /// run last read of the hidden tracks and of the exclusions when they cannot be read now: a
    /// list that once read is not taken for an empty one (which would show the removed tracks,
    /// have them analysed and let SMART queue them).
    pub fn reopened(dir: &Path, before: &Stores) -> Stores {
        let mut s = Stores::open(dir);
        if !s.hidden_known && before.hidden_known {
            s.hidden_set = before.hidden_set.clone();
            s.hidden_known = true;
        }
        if !s.exclusions_known && before.exclusions_known {
            s.exclusions = before.exclusions.clone();
            s.exclusions_known = true;
        }
        s.writer = before.writer.clone();
        s.unwritten = before.unwritten.clone();
        s.with_unwritten();
        s
    }

    /// Reads again the favourites, the playlists, the hidden tracks and the exclusions never read in
    /// this run (their files could not be): at natural moments (a rebuild of the library, the
    /// window come back to the front), never on a timer. Nothing is read for a list already
    /// known, so this costs nothing at rest. Not while a duplicate merge holds the lists
    /// ([`Stores::held`]): it reads them all again when it ends, and favourites known meanwhile
    /// would have the window wait for the merge's lock to record their heart times. Whether one
    /// of them is known now that was not.
    pub fn retry_unknown(&mut self) -> bool {
        if self.held {
            return false;
        }
        let mut read = false;
        if !self.favorites_known {
            self.reload_favorites();
            read |= self.favorites_known;
        }
        if !self.playlists_known {
            self.reload_playlists();
            read |= self.playlists_known;
        }
        if !self.hidden_known {
            self.reload_hidden();
            read |= self.hidden_known;
        }
        if !self.exclusions_known {
            self.reload_exclusions();
            read |= self.exclusions_known;
        }
        read
    }

    /// Reads every file again; one that cannot be read keeps its list as it was (empty, and not
    /// known, when it was never read) and says so.
    pub fn reload(&mut self) {
        self.reload_favorites();
        self.reload_playlists();
        self.reload_hidden();
        self.reload_recent();
        self.reload_exclusions();
    }

    /// Taken by every write, for its length: a restore cannot commit in the middle of it, and one
    /// that committed since these lists were read makes them read again first, so a copy from
    /// before the restore is never written over the restored files (`lj_backup::device`). A
    /// duplicate merge and its undo move the same number when they let go of the lock, so a
    /// copy from before a merge is not written over the merged files either. Refused while
    /// [`Stores::held`].
    fn fresh(&mut self) -> io::Result<MutexGuard<'static, ()>> {
        self.not_held()?;
        let data = lj_backup::device::lock_data();
        if lj_backup::device::restore_generation() != self.generation {
            let (lists, exclusions) = (self.lists_revision, self.exclusions_revision);
            let refused = self.refused;
            let dir = self.dir.clone();
            *self = Stores::reopened(&dir, self);
            self.lists_revision += lists + 1;
            self.exclusions_revision += exclusions + 1;
            self.refused = refused;
        }
        Ok(data)
    }

    fn not_held(&mut self) -> io::Result<()> {
        if !self.held {
            return Ok(());
        }
        self.refused = true;
        Err(io::Error::new(
            io::ErrorKind::ResourceBusy,
            "duplicates are being merged; the lists are not changed meanwhile",
        ))
    }

    /// For the recent searches, which no merge writes: while one runs ([`Stores::held`]) they are
    /// written without the lock (no restore can commit then: one waits for the merge), so the
    /// window never waits for it.
    fn fresh_searches(&mut self) -> Option<MutexGuard<'static, ()>> {
        if self.held {
            return None;
        }
        self.fresh().ok()
    }

    fn reload_exclusions(&mut self) {
        match self.exclusions_file.load() {
            Ok(e) => {
                self.exclusions = e;
                self.exclusions_known = true;
                self.exclusions_revision += 1;
            }
            Err(e) => eprintln!("[stores] SMART exclusions: {e}"),
        }
    }

    /// The window's copy after a change of the exclusions, kept to what the file holds: the
    /// change read the file again first when another writer had changed it, and wrote over what
    /// it read, so once it went through the store's state is the file's (no look at the disk
    /// needed). One that failed may have stopped anywhere: the file is looked at again, and when
    /// it cannot be read the window takes the store's own state, which holds what the change
    /// did write (a toggle of several ids that failed part way), not its copy from before.
    fn exclusions_changed(&mut self, written: bool) {
        // A change that went through read the file first.
        self.exclusions_known |= written;
        if !written {
            match self.exclusions_file.load() {
                Ok(_) => self.exclusions_known = true,
                Err(e) => eprintln!("[stores] SMART exclusions: {e}"),
            }
        }
        self.exclusions = self.exclusions_file.state();
        self.exclusions_revision += 1;
    }

    // ----- SMART exclusions -----

    /// Whether SMART leaves the track out by its id.
    pub fn track_excluded(&self, id: &str) -> bool {
        self.exclusions.track_ids.contains(&HistoryId::new(id))
    }

    /// Whether SMART leaves the artist (a credit as shown) out.
    #[cfg(test)]
    pub fn artist_excluded(&self, artist: &str) -> bool {
        self.exclusions.excludes_artist(Some(artist))
    }

    /// "Don't recommend this track" for every id, or, when all already are, "Recommend this
    /// track again". Returns whether they are excluded now.
    ///
    /// Which of the two is what the window showed when it was pressed, read before anything is
    /// read again (a restore committed since makes the lists read again first): pressed on a
    /// track shown as recommended, it is excluded, whatever another writer did to the file
    /// meanwhile. What is written is decided on the file as it is now: each change reads it
    /// again first when another writer changed it (one look at it when none did).
    pub fn toggle_track_exclusion(&mut self, ids: &[String]) -> io::Result<bool> {
        let exclude = !ids.iter().all(|i| self.track_excluded(i));
        self.set_tracks_excluded(ids, exclude).map(|()| exclude)
    }

    /// Keeps every one of these tracks out of SMART, or lets them back in.
    pub fn set_tracks_excluded(&mut self, ids: &[String], exclude: bool) -> io::Result<()> {
        let _data = self.fresh()?;
        let mut r = Ok(());
        for id in ids {
            let id = HistoryId::new(id);
            let done = if exclude {
                self.exclusions_file.exclude_track(&id)
            } else {
                self.exclusions_file.include_track(&id)
            };
            if done.is_err() {
                r = done;
                break;
            }
        }
        self.exclusions_changed(r.is_ok());
        r
    }

    /// Keeps every one of these artists out of SMART, or lets them back in.
    pub fn set_artists_excluded(&mut self, names: &[String], exclude: bool) -> io::Result<()> {
        let _data = self.fresh()?;
        let r = names.iter().try_for_each(|name| {
            if exclude {
                self.exclusions_file.exclude_artist(name)
            } else {
                self.exclusions_file.include_artist(name)
            }
        });
        self.exclusions_changed(r.is_ok());
        r
    }

    /// The names of [`Self::exclusions`] that keep a track of this credit out of SMART: those
    /// SMART found (`found`) that still are excluded, and the credit itself.
    pub fn artists_hiding(&self, credit: &str, found: Vec<String>) -> Vec<String> {
        let same = |a: &str| lj_library::name_key::is_same_name(a, credit);
        (self.exclusions.artists.iter())
            .filter(|a| found.contains(a) || same(a))
            .cloned()
            .collect()
    }

    /// Lets one excluded track (by id) or artist back in.
    pub fn include(&mut self, track: Option<&str>, artist: Option<&str>) -> io::Result<()> {
        let _data = self.fresh()?;
        let r = match (track, artist) {
            (Some(id), _) => self.exclusions_file.include_track(&HistoryId::new(id)),
            (None, Some(a)) => self.exclusions_file.include_artist(a),
            (None, None) => return Ok(()),
        };
        self.exclusions_changed(r.is_ok());
        r
    }

    /// "Clear all exclusions".
    pub fn clear_exclusions(&mut self) -> io::Result<()> {
        let _data = self.fresh()?;
        let r = self.exclusions_file.clear();
        self.exclusions_changed(r.is_ok());
        r
    }

    fn reload_hidden(&mut self) {
        match self.hidden.load() {
            Ok(h) => {
                self.hidden_set = h;
                self.hidden_known = true;
            }
            Err(e) => eprintln!("[stores] hidden tracks: {e}"),
        }
    }

    fn reload_favorites(&mut self) {
        match self.favorites.all() {
            Ok(all) => {
                self.favorite_list = all.iter().map(|t| t.as_str().to_string()).collect();
                self.favorite_set = self.favorite_list.iter().cloned().collect();
                if !self.favorites_known {
                    self.first_favorites = Some(self.favorite_list.clone());
                }
                self.favorites_known = true;
            }
            Err(e) => eprintln!("[stores] favorites: {e}"),
        }
        self.lists_revision += 1;
        self.hearts_revision += 1;
    }

    /// Grows with every change of the playlists, and with no heart.
    pub fn playlists_revision(&self) -> u64 {
        self.lists_revision - self.hearts_revision
    }

    fn reload_playlists(&mut self) {
        match self.playlists.all() {
            Ok(all) => {
                self.playlist_list = all;
                self.playlists_known = true;
                self.unread_playlists = self.playlists.last_read_left_some();
                self.with_unwritten();
            }
            Err(e) => eprintln!("[stores] playlists: {e}"),
        }
        self.lists_revision += 1;
    }

    /// The changes on their way to the file, made in the list just read from it.
    fn with_unwritten(&mut self) {
        for (_, edit) in &self.unwritten {
            edit.apply(&mut self.playlist_list);
        }
        self.read_again |= !self.unwritten.is_empty();
    }

    fn reload_recent(&mut self) {
        match self.recent.recent(usize::MAX) {
            Ok(mut r) => {
                self.recent_total = r.len();
                r.truncate(RECENT_SHOWN);
                self.recent_list = r;
            }
            Err(e) => eprintln!("[stores] recent searches: {e}"),
        }
    }

    // ----- favorites -----

    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorite_set.contains(id)
    }

    /// The phone's rule for several tracks: Favorite adds those that are not yet; when every one
    /// already is, Unfavorite removes them all.
    ///
    /// Which of the two it is, is decided on the list the window shows (the copy in memory),
    /// before a restore or a merge that committed meanwhile is read: a click on Favorite only
    /// ever adds, even when the files read again already heart every one of the tracks, and a
    /// click on Unfavorite only ever removes.
    pub fn toggle_favorites(&mut self, ids: &[String]) -> io::Result<FavoritesChange> {
        let add = !self.all_favorite(ids);
        self.change_favorites(ids, add)
    }

    /// Hearts every one of `ids` that is not yet, and never takes a heart back ("Add to
    /// Favorites" of an M3U import or of a playlist).
    pub fn add_favorites(&mut self, ids: &[String]) -> io::Result<FavoritesChange> {
        self.change_favorites(ids, true)
    }

    /// Puts the hearts back as they were before `change`; `false` when they changed since, and
    /// the newer change stays (`undoBulk`).
    pub fn undo_favorites(&mut self, change: &FavoritesChange) -> io::Result<bool> {
        let _data = self.fresh()?;
        let r = self
            .favorites
            .replace_if_unchanged(&change.after, &change.before);
        self.reload_favorites();
        r
    }

    fn change_favorites(&mut self, ids: &[String], add: bool) -> io::Result<FavoritesChange> {
        let _data = self.fresh()?;
        // Not read yet (the file could not be): read before the change, so that the list as it
        // was is seen first (`first_favorites`) and the change is one to it.
        if !self.favorites_known {
            self.reload_favorites();
        }
        let hist: Vec<HistoryId> = ids.iter().map(HistoryId::new).collect();
        let r = if add {
            self.favorites.add_all(&hist)
        } else {
            self.favorites.remove_all(&hist)
        };
        self.reload_favorites();
        r
    }

    /// Whether the favourites (`playlists`: the playlists) are known, read again first when they
    /// are not: what is written from them (an export) is written only from a list that was read.
    pub fn known_now(&mut self, playlists: bool) -> bool {
        if playlists {
            if !self.playlists_known {
                self.reload_playlists();
            }
            self.playlists_known
        } else {
            if !self.favorites_known {
                self.reload_favorites();
            }
            self.favorites_known
        }
    }

    /// The favourites as first read, once: what the heart times start from (`hearts`) before
    /// the list as it is now.
    pub fn take_first_favorites(&mut self) -> Option<Vec<String>> {
        self.first_favorites.take()
    }

    pub fn all_favorite(&self, ids: &[String]) -> bool {
        !ids.is_empty() && ids.iter().all(|i| self.favorite_set.contains(i))
    }

    // ----- hidden -----

    pub fn hide(&mut self, ids: &[String]) -> io::Result<()> {
        let _data = self.fresh()?;
        let r = self.hidden.hide(ids).map(|all| {
            self.hidden_set = all;
            self.hidden_known = true;
        });
        if r.is_err() {
            self.reload_hidden();
        }
        r
    }

    pub fn unhide(&mut self, ids: &[String]) -> io::Result<()> {
        let _data = self.fresh()?;
        let r = self.hidden.unhide(ids).map(|all| {
            self.hidden_set = all;
            self.hidden_known = true;
        });
        if r.is_err() {
            self.reload_hidden();
        }
        r
    }

    // ----- playlists -----

    pub fn playlist(&self, id: &str) -> Option<&Playlist> {
        self.playlist_list.iter().find(|p| p.id == id)
    }

    /// Makes `edit` in the window's list and has it written; refused while [`Stores::held`]. How
    /// the writing went comes with [`Stores::take_written`].
    fn edit(&mut self, edit: Edit) -> io::Result<Done> {
        self.not_held()?;
        let done = edit.apply(&mut self.playlist_list);
        if done != Done::No {
            let edit = Arc::new(edit);
            let number = self.writer.push(&self.playlists, Arc::clone(&edit));
            self.unwritten.push_back((number, edit));
            self.lists_revision += 1;
        }
        Ok(done)
    }

    /// The number of the last change made of the playlists, as in [`Written::number`].
    pub fn last_edit(&self) -> Option<u64> {
        self.unwritten.back().map(|(number, _)| *number)
    }

    /// Rings when [`Stores::take_written`] has something to say.
    pub fn listen_written(&self) -> iced::futures::channel::mpsc::UnboundedReceiver<()> {
        self.writer.listen()
    }

    /// How the changes written since the last call went. A list that turned out other than the
    /// window's (a change that failed, or another writer's) is the window's now, with what is
    /// still to be written; the second value says it is.
    pub fn take_written(&mut self) -> (Vec<Written>, bool) {
        let mut all = self.writer.take_written();
        let mut other = false;
        for written in &mut all {
            while (self.unwritten.front()).is_some_and(|(number, _)| *number <= written.number) {
                self.unwritten.pop_front();
            }
            self.playlists_known |= written.known;
            self.unread_playlists = written.unread;
            if let Some(list) = written.list.take().filter(|_| !self.read_again) {
                self.playlist_list = list;
                for (_, edit) in &self.unwritten {
                    edit.apply(&mut self.playlist_list);
                }
                self.lists_revision += 1;
                other = true;
            }
        }
        if self.read_again && self.unwritten.is_empty() {
            self.read_again = false;
            self.reload_playlists();
            other = true;
        }
        (all, other)
    }

    /// Waits until every change made is written, or failed.
    #[cfg(test)]
    pub fn wait_written(&self) {
        while !self.writer.idle() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// [`Stores::wait_written`], and how it went.
    #[cfg(test)]
    pub fn settle(&mut self) -> Vec<Written> {
        self.wait_written();
        self.take_written().0
    }

    pub fn create_playlist(&mut self, name: &str, ids: &[String]) -> io::Result<Playlist> {
        let ids = ids.iter().map(TrackId::new).collect();
        let new = Edit::new_playlists(&self.playlist_list, vec![(name.to_string(), ids)]);
        let made = new.first().cloned();
        self.edit(Edit::Create { new, named: true })?;
        made.ok_or_else(|| io::Error::other("no playlist was made"))
    }

    /// One playlist per imported M3U file that found tracks, in order; none when the lists are
    /// held.
    pub fn create_from_imports(
        &mut self,
        reports: &[lj_library::m3u::ImportReport],
        fallback_name: &str,
    ) -> io::Result<()> {
        let new = (reports.iter())
            .map(|r| {
                (
                    r.name.as_deref().unwrap_or(fallback_name).to_string(),
                    r.tracks(),
                )
            })
            .filter(|(_, tracks)| !tracks.is_empty())
            .collect();
        let new = Edit::new_playlists(&self.playlist_list, new);
        self.edit(Edit::Create { new, named: false }).map(|_| ())
    }

    pub fn rename_playlist(&mut self, id: &str, name: &str) -> io::Result<()> {
        let (id, name) = (id.to_string(), name.to_string());
        self.edit(Edit::Rename { id, name }).map(|_| ())
    }

    /// Deletes and returns the playlist with its place, for Undo; `open`: its page is shown.
    pub fn delete_playlist(
        &mut self,
        id: &str,
        open: bool,
    ) -> io::Result<Option<(Playlist, usize)>> {
        let id = id.to_string();
        Ok(match self.edit(Edit::Delete { id, open })? {
            Done::Deleted(playlist, at) => Some((*playlist, at)),
            _ => None,
        })
    }

    pub fn restore_playlist(&mut self, pl: &Playlist, index: usize) -> io::Result<()> {
        self.edit(Edit::Restore(Box::new(pl.clone()), index))
            .map(|_| ())
    }

    /// Names a stored cover as the playlist's (`None`: its tracks' artwork again); false when
    /// the playlist is gone.
    pub fn set_playlist_artwork(&mut self, id: &str, reference: Option<&str>) -> io::Result<bool> {
        let edit = Edit::Artwork {
            id: id.to_string(),
            reference: (reference.map(kt::trim))
                .filter(|r| !r.is_empty())
                .map(str::to_string),
            previous: self.playlist(id).and_then(|p| p.custom_artwork_ref.clone()),
        };
        Ok(self.edit(edit)? != Done::No)
    }

    /// Whether the list is every playlist there is: read, and none in it this version cannot
    /// read.
    pub fn playlists_complete(&self) -> bool {
        self.playlists_known && !self.unread_playlists
    }

    /// The covers the playlists name; `None` while they are not all known
    /// ([`Stores::playlists_complete`]): one that is not may name any of them.
    pub fn playlist_cover_refs(&self) -> Option<HashSet<String>> {
        self.playlists_complete().then(|| {
            (self.playlist_list.iter())
                .filter_map(|p| p.custom_artwork_ref.clone())
                .collect()
        })
    }

    pub fn add_to_playlist(&mut self, id: &str, ids: &[String]) -> io::Result<()> {
        let (id, tracks) = (id.to_string(), ids.to_vec());
        self.edit(Edit::Add { id, tracks }).map(|_| ())
    }

    pub fn remove_from_playlist(
        &mut self,
        id: &str,
        ids: &[String],
    ) -> io::Result<Option<PlaylistTrackChange>> {
        let (id, tracks) = (id.to_string(), ids.to_vec());
        Ok(match self.edit(Edit::Remove { id, tracks })? {
            Done::Removed(change) => Some(*change),
            _ => None,
        })
    }

    /// Puts removed tracks back; false when the playlist changed since.
    pub fn undo_remove(&mut self, id: &str, change: &PlaylistTrackChange) -> io::Result<bool> {
        let edit = Edit::PutBack(id.to_string(), Box::new(change.clone()));
        Ok(self.edit(edit)? != Done::No)
    }

    /// Moves the track at `from` of the playlist's own order to `to`; only while the playlist
    /// still holds what the window shows.
    pub fn move_in_playlist(&mut self, id: &str, from: usize, to: usize) -> io::Result<bool> {
        let track = self.playlist(id).and_then(|p| p.track_ids.get(from));
        let Some(track) = track.cloned() else {
            return Ok(false);
        };
        let id = id.to_string();
        let edit = Edit::MoveTrack {
            id,
            track,
            from,
            to,
        };
        Ok(self.edit(edit)? != Done::No)
    }

    /// Gives the playlist another place in the list.
    pub fn move_playlist(&mut self, id: &str, to: usize) -> io::Result<()> {
        let id = id.to_string();
        self.edit(Edit::Move { id, to }).map(|_| ())
    }

    /// Whether SMART keeps the playlist's tracks together, the other way round; what it is now.
    pub fn toggle_smart(&mut self, id: &str) -> io::Result<bool> {
        let on = self.playlist(id).is_some_and(|p| !p.include_in_smart);
        let id = id.to_string();
        Ok(self.edit(Edit::Smart { id, on })? != Done::No && on)
    }

    // ----- recent searches -----

    pub fn record_search(&mut self, q: &str) {
        let _data = self.fresh_searches();
        if q.trim().is_empty() {
            return;
        }
        if let Err(e) = self.recent.record(q) {
            eprintln!("[stores] recent searches: {e}");
        }
        self.reload_recent();
    }

    /// Forgets the query `q`; whether it did.
    pub fn forget_search(&mut self, q: &str) -> bool {
        let _data = self.fresh_searches();
        let removed = self.recent.remove(q);
        if let Err(e) = &removed {
            eprintln!("[stores] recent searches: {e}");
        }
        self.reload_recent();
        removed.is_ok()
    }

    /// Forgets every query; whether it did.
    pub fn clear_searches(&mut self) -> bool {
        let _data = self.fresh_searches();
        let cleared = self.recent.clear();
        if let Err(e) = &cleared {
            eprintln!("[stores] recent searches: {e}");
        }
        self.reload_recent();
        cleared.is_ok()
    }
}

/// What the history says of each track, as the phone counts it ([`TrackStats`]): a listen paused
/// and taken up again is one, and a start skipped within 30 seconds is no play and not the last.
/// Both lists are in the order the tracks were first heard, which is what decides between tracks
/// with as many plays.
#[derive(Clone, Debug, Default)]
pub struct Plays {
    pub count: LinkedMap<String, i32>,
    /// The last listen's start; 0 for a track that was only skipped.
    pub last: LinkedMap<String, i64>,
    /// Every start, skipped ones too: what "Clear history" would forget.
    pub events: usize,
    /// The listens as Statistics counts them, the skipped starts left out.
    pub listens: usize,
    /// The log was read; one that never was is not an empty one.
    pub known: bool,
    /// "Clear history" has something to clear, listens or not: one of its files holds anything
    /// (what an earlier clearing had to leave, heart times, offers, lines this version cannot
    /// read), or a damaged copy of one was set aside.
    pub to_clear: bool,
}

impl Plays {
    fn of(stats: &LinkedMap<HistoryId, TrackStats>) -> Plays {
        let id = |id: &HistoryId| id.as_str().to_string();
        Plays {
            count: stats.iter().map(|(t, s)| (id(t), s.listens)).collect(),
            last: (stats.iter())
                .map(|(t, s)| (id(t), s.last_listened_at_ms))
                .collect(),
            events: stats.values().map(|s| s.plays.max(0) as usize).sum(),
            listens: stats.values().map(|s| s.listens.max(0) as usize).sum(),
            known: true,
            to_clear: false,
        }
    }

    /// `newer`, unless its log could not be read: then these counts stay, the last good ones.
    pub fn followed_by(&self, newer: Arc<Plays>) -> Arc<Plays> {
        if newer.known {
            return newer;
        }
        Arc::new(Plays {
            to_clear: newer.to_clear,
            ..self.clone()
        })
    }

    pub fn read(dir: &Path) -> Plays {
        let history = lj_history::ListeningHistory::new(
            lj_history::files::FileHistoryStore::in_directory(dir),
        );
        let mut plays = match history.stats() {
            Ok(stats) => Plays::of(&stats),
            Err(e) => {
                eprintln!("[stores] listening history: {e}");
                Plays::default()
            }
        };
        plays.to_clear = lj_player::history::CLEARED_FILES
            .iter()
            .any(|name| std::fs::metadata(dir.join(name)).is_ok_and(|m| m.is_dir() || m.len() > 0))
            || !lj_backup::clearing::damaged_copies(dir).is_empty();
        plays
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("lj-ui-stores-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn counts(c: &FavoritesChange) -> (usize, usize) {
        (c.added_count(), c.removed_count())
    }

    #[test]
    fn favorites_read_a_phone_file_and_toggle_as_the_phone() {
        let d = scratch("fav");
        // The phone's favorites.txt: ids, newest first, one a line.
        fs::write(d.join("favorites.txt"), "/m/b.flac\n/m/a.mp3\n").unwrap();
        let mut s = Stores::open(&d);
        assert_eq!(s.favorite_list, ["/m/b.flac", "/m/a.mp3"]);
        // Not all in: adds the missing one only.
        let (added, removed) = counts(
            &s.toggle_favorites(&["/m/a.mp3".into(), "/m/c.ogg".into()])
                .unwrap(),
        );
        assert_eq!((added, removed), (1, 0));
        assert!(s.is_favorite("/m/c.ogg"));
        assert_eq!(s.favorite_list[0], "/m/c.ogg", "newest first");
        // All in: removes them all.
        let (added, removed) = counts(
            &s.toggle_favorites(&["/m/a.mp3".into(), "/m/c.ogg".into()])
                .unwrap(),
        );
        assert_eq!((added, removed), (0, 2));
        let text = fs::read_to_string(d.join("favorites.txt")).unwrap();
        assert_eq!(text.lines().collect::<Vec<_>>(), ["/m/b.flac"]);
        // A second reader sees the same.
        assert_eq!(Stores::open(&d).favorite_list, ["/m/b.flac"]);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_write_after_a_restore_starts_from_the_restored_files_not_the_copy_in_memory() {
        let d = scratch("restored");
        fs::write(d.join("favorites.txt"), "/m/old.flac\n").unwrap();
        let mut s = Stores::open(&d);
        assert_eq!(s.favorite_list, ["/m/old.flac"]);
        // A restore commits from its worker while the window still holds what it read.
        let read = lj_backup::device::read_files(&d).unwrap();
        lj_backup::device::commit(
            &d,
            &read,
            &[("favorites.txt", b"/m/restored.flac\n".to_vec())],
            &mut |a, b| fs::rename(a, b),
        )
        .unwrap();
        // A heart before the window has heard of it: added to the restored list.
        s.toggle_favorites(&["/m/new.flac".into()]).unwrap();
        let text = fs::read_to_string(d.join("favorites.txt")).unwrap();
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            ["/m/new.flac", "/m/restored.flac"]
        );
        assert_eq!(s.favorite_list, ["/m/new.flac", "/m/restored.flac"]);
        let _ = fs::remove_dir_all(d);
    }

    /// A restore commits from its worker while the window holds the lists it read before.
    fn restore(d: &Path, files: &[(&'static str, &[u8])]) {
        let read = lj_backup::device::read_files(d).unwrap();
        let writes: Vec<(&'static str, Vec<u8>)> =
            files.iter().map(|(n, b)| (*n, b.to_vec())).collect();
        lj_backup::device::commit(d, &read, &writes, &mut |a, b| fs::rename(a, b)).unwrap();
    }

    #[test]
    fn an_add_never_takes_a_heart_back_when_a_restore_hearted_them_all_meanwhile() {
        let d = scratch("add-only");
        fs::write(d.join("favorites.txt"), "/m/old.flac\n").unwrap();
        let mut s = Stores::open(&d);
        // What the window shows: neither track is a heart, so the import offers both.
        assert!(!s.is_favorite("/m/a.flac") && !s.is_favorite("/m/b.flac"));
        restore(&d, &[("favorites.txt", b"/m/b.flac\n/m/a.flac\n")]);
        // "Add to Favorites": both are hearts on disk now; nothing is taken back.
        let added = s
            .add_favorites(&["/m/a.flac".into(), "/m/b.flac".into()])
            .unwrap();
        assert_eq!(added.added_count(), 0);
        assert_eq!(s.favorite_list, ["/m/b.flac", "/m/a.flac"]);
        // Favorite (the heart button, F) on what showed as not hearted adds as well, never
        // removes: the click is read as the window showed it.
        let mut s = Stores::open(&d);
        restore(
            &d,
            &[("favorites.txt", b"/m/c.flac\n/m/b.flac\n/m/a.flac\n")],
        );
        let (added, removed) = counts(&s.toggle_favorites(&["/m/c.flac".into()]).unwrap());
        assert_eq!((added, removed), (0, 0));
        assert!(s.is_favorite("/m/c.flac"));
        // And Unfavorite on what showed as hearted only removes, whatever the files say now.
        let (added, removed) = counts(&s.toggle_favorites(&["/m/c.flac".into()]).unwrap());
        assert_eq!((added, removed), (0, 1));
        restore(&d, &[("favorites.txt", b"/m/b.flac\n/m/a.flac\n")]);
        let (added, removed) = counts(
            &s.toggle_favorites(&["/m/a.flac".into(), "/m/b.flac".into()])
                .unwrap(),
        );
        assert_eq!((added, removed), (0, 2));
        assert!(s.favorite_list.is_empty());
        let _ = fs::remove_dir_all(d);
    }

    /// A change of the exclusions that failed part way (a toggle of several ids that wrote some),
    /// and then a read of the file that fails too: the window takes the store's own state,
    /// which holds the ids written, not its copy from before the toggle.
    #[test]
    fn a_part_way_exclusion_change_then_an_unreadable_file_shows_what_was_written() {
        let d = scratch("exclusions-part-way");
        let mut s = Stores::open(&d);
        assert!(!s.track_excluded("/m/a.flac"));
        // The first id of the toggle is written; the second failed (as the toggle sees it).
        s.exclusions_file
            .exclude_track(&HistoryId::new("/m/a.flac"))
            .unwrap();
        // And the file cannot be read now (a folder where it is fails every system's read).
        let path = d.join(lj_history::files::names::SMART_EXCLUSIONS);
        fs::remove_file(&path).unwrap();
        fs::create_dir_all(path.join("busy")).unwrap();
        s.exclusions_changed(false);
        assert!(
            s.track_excluded("/m/a.flac"),
            "the window shows the track recommended while the file excludes it"
        );
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn hidden_tracks_read_once_are_kept_through_a_reopen_that_cannot_read_them() {
        let d = scratch("hidden-kept");
        let hidden = d.join("hidden_tracks.txt");
        fs::write(&hidden, "/m/gone").unwrap();
        let s = Stores::open(&d);
        assert!(s.hidden_known);
        // The file cannot be read now (a folder where it is fails every system's read).
        fs::remove_file(&hidden).unwrap();
        fs::create_dir(&hidden).unwrap();
        let again = Stores::reopened(&d, &s);
        assert!(again.hidden_known, "what this run read stands");
        assert!(again.hidden_set.contains("/m/gone"));
        // Never read in this run: not known, and read again at the next natural moment.
        let mut fresh = Stores::open(&d);
        assert!(!fresh.hidden_known && fresh.hidden_set.is_empty());
        assert!(!fresh.retry_unknown(), "still not readable");
        fs::remove_dir(&hidden).unwrap();
        fs::write(&hidden, "/m/back").unwrap();
        // Held by a duplicate merge: not read now (the merge reads everything when it ends).
        fresh.held = true;
        assert!(!fresh.retry_unknown());
        fresh.held = false;
        assert!(fresh.retry_unknown());
        assert!(fresh.hidden_known && fresh.hidden_set.contains("/m/back"));
        // Known lists are not read again.
        assert!(!fresh.retry_unknown());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn playlists_round_trip_and_undo() {
        let d = scratch("pl");
        let mut s = Stores::open(&d);
        let pl = s
            .create_playlist("Road trip", &["/m/a".into(), "/m/b".into(), "/m/c".into()])
            .unwrap();
        s.create_playlist("Gym", &[]).unwrap();
        // The newest playlist goes first, as on the phone.
        assert_eq!(
            s.playlist_list
                .iter()
                .map(|p| p.name.as_str())
                .collect::<Vec<_>>(),
            ["Gym", "Road trip"]
        );
        assert!(s.move_in_playlist(&pl.id, 0, 2).unwrap());
        assert_eq!(
            s.playlist(&pl.id).unwrap().track_ids,
            ["/m/b", "/m/c", "/m/a"]
        );
        let change = s
            .remove_from_playlist(&pl.id, &["/m/c".into()])
            .unwrap()
            .unwrap();
        assert_eq!(s.playlist(&pl.id).unwrap().track_ids, ["/m/b", "/m/a"]);
        assert!(s.undo_remove(&pl.id, &change).unwrap());
        assert_eq!(
            s.playlist(&pl.id).unwrap().track_ids,
            ["/m/b", "/m/c", "/m/a"]
        );
        assert!(s.toggle_smart(&pl.id).unwrap());
        s.rename_playlist(&pl.id, "Long road").unwrap();
        let (gone, at) = s.delete_playlist(&pl.id, false).unwrap().unwrap();
        assert_eq!(at, 1);
        assert!(s.playlist(&pl.id).is_none());
        s.restore_playlist(&gone, at).unwrap();
        assert!(s.settle().iter().all(|w| w.result.is_ok()));
        // Read back from the file as a new window would, in the phone's v5 lines.
        let again = Stores::open(&d);
        let back = again.playlist(&pl.id).unwrap();
        assert_eq!(back.name, "Long road");
        assert!(back.include_in_smart);
        assert_eq!(back.track_ids, ["/m/b", "/m/c", "/m/a"]);
        let text = fs::read_to_string(d.join("playlists.txt")).unwrap();
        assert!(text.lines().all(|l| l.starts_with("v5\u{1f}")), "{text:?}");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_playlist_change_keeps_what_another_writer_put_in_the_file_meanwhile() {
        let d = scratch("pl-other-writer");
        let mut s = Stores::open(&d);
        let mine = s.create_playlist("Mine", &["/m/a".into()]).unwrap();
        s.settle();
        // Written by someone the window is not told of (another copy of the program on a folder
        // the system cannot lock): no restore generation moves.
        let theirs = lj_library::playlist::PlaylistSerializer::serialize(&Playlist::new(
            "theirs",
            "Theirs",
            vec!["/m/x".into()],
        ));
        let path = d.join("playlists.txt");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{text}\n{theirs}")).unwrap();
        s.add_to_playlist(&mine.id, &["/m/b".into()]).unwrap();
        s.settle();
        let again = Stores::open(&d);
        assert_eq!(
            again.playlist(&mine.id).unwrap().track_ids,
            ["/m/a", "/m/b"]
        );
        assert_eq!(again.playlist("theirs").unwrap().track_ids, ["/m/x"]);
        assert!(s.playlist("theirs").is_some(), "the window shows it too");
        let _ = fs::remove_dir_all(d);
    }

    /// Holds the data folder as a merge or a slow write does, while `act` is done, for at most
    /// five seconds; whether `act` was done before it let go.
    fn done_while_held(act: impl FnOnce()) -> bool {
        use std::sync::mpsc::channel;
        let (locked, is_locked) = channel();
        let (finish, finished) = channel::<()>();
        let holder = std::thread::spawn(move || {
            let _data = lj_backup::device::lock_data();
            locked.send(()).unwrap();
            finished
                .recv_timeout(std::time::Duration::from_secs(5))
                .is_ok()
        });
        is_locked.recv().unwrap();
        act();
        let _ = finish.send(());
        holder.join().unwrap()
    }

    #[test]
    fn a_playlist_is_changed_without_waiting_for_the_disk() {
        let d = scratch("pl-no-wait");
        let mut s = Stores::open(&d);
        assert!(
            done_while_held(|| {
                s.create_playlist("Mine", &["/m/a".into()]).unwrap();
            }),
            "the change waited for the data folder"
        );
        assert_eq!(s.playlist_list[0].track_ids, ["/m/a"]);
        s.wait_written();
        assert_eq!(Stores::open(&d).playlist_list, s.playlist_list);
        let _ = fs::remove_dir_all(d);
    }

    /// Many changes made faster than the first is written: all are in the file, in their order,
    /// with what another writer put there meanwhile.
    #[test]
    fn quick_changes_all_land_in_their_order() {
        let d = scratch("pl-quick");
        let mut s = Stores::open(&d);
        let mine = s.create_playlist("Mine", &["/m/0".into()]).unwrap().id;
        s.settle();
        let revision = s.lists_revision;
        assert!(done_while_held(|| {
            let theirs = lj_library::playlist::PlaylistSerializer::serialize(&Playlist::new(
                "theirs",
                "Theirs",
                vec!["/m/x".into()],
            ));
            let path = d.join("playlists.txt");
            let text = fs::read_to_string(&path).unwrap();
            fs::write(&path, format!("{text}\n{theirs}")).unwrap();
            for i in 1..40 {
                s.add_to_playlist(&mine, &[format!("/m/{i}")]).unwrap();
            }
            let change = s.remove_from_playlist(&mine, &["/m/3".into()]);
            s.rename_playlist(&mine, "Other").unwrap();
            assert!(
                !s.undo_remove(&mine, &no_change()).unwrap(),
                "changed since"
            );
            assert!(s.undo_remove(&mine, &change.unwrap().unwrap()).unwrap());
            assert!(s.move_in_playlist(&mine, 0, 39).unwrap());
            assert!(!s.move_in_playlist(&mine, 0, 40).unwrap());
            let new = s.create_playlist("New", &[]).unwrap().id;
            s.add_to_playlist(&new, &["/m/a".into()]).unwrap();
            s.move_playlist(&new, 1).unwrap();
        }));
        assert_eq!(s.lists_revision, revision + 46, "one for each change");
        assert!(s.settle().iter().all(|w| w.result.is_ok()));
        let names = |s: &Stores| -> Vec<String> {
            s.playlist_list.iter().map(|p| p.name.clone()).collect()
        };
        assert_eq!(names(&s), ["Other", "New", "Theirs"]);
        let want: Vec<String> = (1..40).chain([0]).map(|i| format!("/m/{i}")).collect();
        assert_eq!(s.playlist(&mine).unwrap().track_ids, want);
        assert_eq!(Stores::open(&d).playlist_list, s.playlist_list);
        let _ = fs::remove_dir_all(d);
    }

    fn no_change() -> PlaylistTrackChange {
        PlaylistTrackChange::new(Vec::new(), Vec::new())
    }

    /// Lists read anew (a restore, a merge) while changes are on their way to the file keep them.
    #[test]
    fn lists_read_anew_keep_the_changes_not_yet_written() {
        let d = scratch("pl-reopened");
        let mut s = Stores::open(&d);
        let mine = s.create_playlist("Mine", &["/m/a".into()]).unwrap().id;
        s.settle();
        assert!(done_while_held(|| {
            s.add_to_playlist(&mine, &["/m/b".into()]).unwrap();
            s = Stores::reopened(&d, &s);
            assert_eq!(s.playlist(&mine).unwrap().track_ids, ["/m/a", "/m/b"]);
            s.rename_playlist(&mine, "Other").unwrap();
        }));
        s.settle();
        assert_eq!(s.playlist(&mine).unwrap().name, "Other");
        assert_eq!(Stores::open(&d).playlist_list, s.playlist_list);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn the_end_of_the_program_waits_for_a_playlist_being_written() {
        let d = scratch("pl-end");
        let mut s = Stores::open(&d);
        done_while_held(|| {
            for i in 0..20 {
                s.create_playlist(&format!("{i}"), &[]).unwrap();
            }
        });
        crate::finish_writing(&d);
        assert_eq!(Stores::open(&d).playlist_list.len(), 20);
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_playlist_on_its_way_to_the_file_holds_up_the_end_of_the_session() {
        let d = scratch("pl-end-asked");
        let mut s = Stores::open(&d);
        let held = lj_backup::device::lock_data();
        s.create_playlist("Mine", &[]).unwrap();
        assert!(crate::still_writing(&crate::Writing::default()));
        drop(held);
        s.settle();
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_playlist_change_that_fails_at_the_end_is_said_at_the_next_start() {
        let d = scratch("pl-end-failed");
        let mut s = Stores::open(&d);
        // A folder where the file is: no change of it can be written.
        fs::create_dir_all(d.join("playlists.txt").join("in the way")).unwrap();
        let words = || crate::writing::take_last_words(&d);
        s.create_playlist("One", &[]).unwrap();
        assert!(s.settle().iter().all(|w| w.result.is_err()));
        crate::finish_writing(&d);
        assert_eq!(words(), None, "the window has heard of it");
        s.create_playlist("Two", &[]).unwrap();
        s.create_playlist("Three", &[]).unwrap();
        drop(s);
        crate::finish_writing(&d);
        assert_eq!(words().as_deref(), Some(crate::strings::manage_failed()));
        crate::finish_writing(&d);
        assert_eq!(words(), None, "said once");
        let _ = fs::remove_dir_all(d);
    }

    /// The exclusions file as a restore puts it: one durable commit, from its worker, while the
    /// window still holds what it read.
    fn restore_exclusions(d: &Path, lines: &[String]) {
        let read = lj_backup::device::read_files(d).unwrap();
        lj_backup::device::commit(
            d,
            &read,
            &[(names::SMART_EXCLUSIONS, lines.join("\n").into_bytes())],
            &mut |a, b| fs::rename(a, b),
        )
        .unwrap();
    }

    fn excluded_track(id: &str) -> String {
        format!("T:{}", lj_history::kotlin::encode_hex(id))
    }

    fn excluded_artist(name: &str) -> String {
        format!("A:{}", lj_history::kotlin::encode_hex(name))
    }

    fn exclusions_on_disk(d: &Path) -> Vec<String> {
        fs::read_to_string(d.join(names::SMART_EXCLUSIONS))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// "Don't recommend" pressed on a track the window shows recommended, after a restore that
    /// excluded it (and another) committed unseen: it stays excluded, as pressed, not taken back
    /// in by a toggle decided on the restored file; the window then shows the file as it is.
    #[test]
    fn excluding_a_track_after_a_restore_excluded_it_keeps_it_excluded() {
        let d = scratch("excl-restored-in");
        let mut s = Stores::open(&d);
        assert!(!s.track_excluded("/m/a"));
        restore_exclusions(&d, &[excluded_track("/m/a"), excluded_track("/m/b")]);
        assert!(s.toggle_track_exclusion(&["/m/a".into()]).unwrap());
        assert!(s.track_excluded("/m/a") && s.track_excluded("/m/b"));
        assert_eq!(
            exclusions_on_disk(&d),
            [excluded_track("/m/a"), excluded_track("/m/b")]
        );
        assert_eq!(Stores::open(&d).exclusions, s.exclusions);
        let _ = fs::remove_dir_all(d);
    }

    /// The other way: "Recommend again" on a track shown excluded that a restore took out (and
    /// put another in): it stays recommended, and the other one stays excluded.
    #[test]
    fn including_a_track_after_a_restore_included_it_keeps_it_included() {
        let d = scratch("excl-restored-out");
        let mut s = Stores::open(&d);
        assert!(s.toggle_track_exclusion(&["/m/a".into()]).unwrap());
        restore_exclusions(&d, &[excluded_track("/m/b")]);
        assert!(!s.toggle_track_exclusion(&["/m/a".into()]).unwrap());
        assert!(!s.track_excluded("/m/a") && s.track_excluded("/m/b"));
        assert_eq!(exclusions_on_disk(&d), [excluded_track("/m/b")]);
        let _ = fs::remove_dir_all(d);
    }

    /// The same for an artist.
    #[test]
    fn excluding_an_artist_after_a_restore_excluded_it_keeps_it_excluded() {
        let d = scratch("excl-restored-artist");
        let mut s = Stores::open(&d);
        assert!(!s.artist_excluded("Vey"));
        restore_exclusions(&d, &[excluded_artist("vey")]);
        s.set_artists_excluded(&["Vey".into()], true).unwrap();
        assert!(s.artist_excluded("Vey"));
        assert_eq!(exclusions_on_disk(&d), [excluded_artist("vey")]);
        let _ = fs::remove_dir_all(d);
    }

    /// One artist in two spellings, or garbled by an older tagger, is one row that hides them all
    /// and is taken back at one tap.
    #[test]
    fn an_excluded_artist_in_two_spellings_is_one_row() {
        let d = scratch("excl-spellings");
        let (one, two) = ("Beyonc\u{e9}", "Beyonce\u{301}");
        let garbled = "Beyonc\u{c3}\u{a9}";
        restore_exclusions(&d, &[two, one, garbled, "Vey"].map(excluded_artist));
        let mut s = Stores::open(&d);
        assert_eq!(
            s.exclusions.artists.iter().collect::<Vec<_>>(),
            [two, "Vey"]
        );
        assert!(s.artist_excluded(one) && s.artist_excluded(two));
        assert_eq!(s.artists_hiding(one, Vec::new()), [two]);
        s.set_artists_excluded(&[format!("{one} ")], true).unwrap();
        assert_eq!(s.exclusions.artists.iter().count(), 2);
        s.set_artists_excluded(&[one.into()], false).unwrap();
        assert_eq!(exclusions_on_disk(&d), [excluded_artist("Vey")]);
        assert!(!s.artist_excluded(two));
        let _ = fs::remove_dir_all(d);
    }

    /// A song of two artists hidden by each of two names: both are let back in together.
    #[test]
    fn every_artist_that_hides_a_song_is_let_back_in() {
        let d = scratch("excl-joint");
        let mut s = Stores::open(&d);
        let names = ["Queen", "queen, david bowie", "Vey"].map(String::from);
        s.set_artists_excluded(&names, true).unwrap();
        // What SMART found, less what has been let back in since.
        let found = vec!["Queen".to_string(), "Gone".to_string()];
        let hiding = s.artists_hiding("Queen, David Bowie", found);
        assert_eq!(hiding, names[..2]);
        s.set_artists_excluded(&hiding, false).unwrap();
        assert_eq!(exclusions_on_disk(&d), [excluded_artist("Vey")]);
        assert!(s.artists_hiding("Queen, David Bowie", hiding).is_empty());
        let _ = fs::remove_dir_all(d);
    }

    /// A writer the window is not told of (another copy of the program on a folder the system
    /// cannot lock) changed the file: the toggle does what the window showed, keeps what that
    /// writer put there, and the window's copy follows the file.
    #[test]
    fn an_exclusion_toggle_keeps_what_another_writer_put_in_the_file_meanwhile() {
        let d = scratch("excl-other-writer");
        let mut s = Stores::open(&d);
        assert!(s.toggle_track_exclusion(&["/m/b".into()]).unwrap());
        // No restore generation moves.
        fs::write(
            d.join(names::SMART_EXCLUSIONS),
            [excluded_track("/m/a"), excluded_track("/m/c")].join("\n"),
        )
        .unwrap();
        assert!(s.toggle_track_exclusion(&["/m/a".into()]).unwrap());
        assert_eq!(
            exclusions_on_disk(&d),
            [excluded_track("/m/a"), excluded_track("/m/c")]
        );
        assert!(s.track_excluded("/m/c") && !s.track_excluded("/m/b"));
        let _ = fs::remove_dir_all(d);
    }

    /// "Clear all exclusions" with the window showing none, after another writer put some in the
    /// file: none is left in the file, as the window says.
    #[test]
    fn clearing_exclusions_clears_what_another_writer_put_in_the_file() {
        let d = scratch("excl-clear-other");
        let mut s = Stores::open(&d);
        assert!(s.exclusions.track_ids.is_empty());
        fs::write(
            d.join(names::SMART_EXCLUSIONS),
            [excluded_track("/m/a"), excluded_artist("Vey")].join("\n"),
        )
        .unwrap();
        s.clear_exclusions().unwrap();
        assert!(
            exclusions_on_disk(&d).is_empty(),
            "{:?}",
            exclusions_on_disk(&d)
        );
        assert_eq!(s.exclusions, SmartExclusionState::default());
        assert_eq!(Stores::open(&d).exclusions, SmartExclusionState::default());
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn hidden_and_recent_searches_round_trip() {
        let d = scratch("hidden");
        let mut s = Stores::open(&d);
        s.hide(&["/m/b".into(), "/m/a".into()]).unwrap();
        assert_eq!(
            fs::read_to_string(d.join("hidden_tracks.txt")).unwrap(),
            "/m/a\n/m/b"
        );
        s.unhide(&["/m/a".into()]).unwrap();
        assert_eq!(Stores::open(&d).hidden_set.len(), 1);
        s.record_search("weeknd");
        s.record_search("yellow");
        s.record_search("weeknd");
        assert_eq!(s.recent_list, ["weeknd", "yellow"]);
        s.forget_search("yellow");
        assert_eq!(Stores::open(&d).recent_list, ["weeknd"]);
        assert_eq!(s.recent_total, 1);
        assert!(s.clear_searches());
        assert_eq!(s.recent_total, 0);
        assert!(s.recent_list.is_empty());
        let _ = fs::remove_dir_all(d);
    }

    fn listen(id: &str, started_at_ms: i64, listened_ms: i64) -> lj_history::types::ListenEvent {
        lj_history::types::ListenEvent {
            track_id: HistoryId::new(id),
            started_at_ms,
            played_ms: listened_ms,
            track_duration_ms: Some(300_000),
            skipped: listened_ms < 30_000,
            listened_ms: Some(listened_ms),
            origin: Some(lj_history::types::ListenOrigin::new(
                Some(lj_history::types::ListenStart::UserPick),
                None,
                None,
            )),
            ..Default::default()
        }
    }

    fn log(dir: &Path, events: Vec<lj_history::types::ListenEvent>) {
        let store = lj_history::files::FileHistoryStore::in_directory(dir);
        lj_history::ListeningHistory::new(store)
            .replace(events)
            .unwrap();
    }

    #[test]
    fn a_paused_listen_is_one_play_and_a_skipped_start_is_not_the_last_one() {
        let d = scratch("plays");
        // Paused for ten minutes after 100 s, then played on: two lines, one listen.
        let first = listen("a", 1_000_000, 100_000);
        let rest = lj_history::types::ListenEvent {
            played_ms: 250_000,
            listened_ms: Some(150_000),
            origin: Some(lj_history::types::ListenOrigin::new(None, None, None)),
            ..listen("a", 1_700_000, 150_000)
        };
        log(
            &d,
            vec![
                first,
                rest,
                listen("b", 3_000_000, 200_000),
                listen("a", 4_000_000, 5_000),
                listen("c", 5_000_000, 5_000),
            ],
        );
        let p = Plays::read(&d);
        assert_eq!(p.count.get("a"), Some(&1), "the two halves are one play");
        assert_eq!(p.last.get("a"), Some(&1_700_000), "not the skipped start");
        assert_eq!(p.count.get("c").copied().unwrap_or(0), 0);
        assert_eq!(p.last.get("c").copied().unwrap_or(0), 0, "only skipped");
        assert_eq!(p.events, 4, "every start, the halves of one joined");
        assert_eq!(p.listens, 2, "what the page on privacy tells");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn plays_keep_the_order_the_songs_were_first_heard_in() {
        let d = scratch("plays-order");
        let ids: Vec<String> = (0..40).map(|i| format!("s{}", (i * 17) % 40)).collect();
        let events = (ids.iter().enumerate())
            .map(|(i, id)| listen(id, 1_000_000 * (i as i64 + 1), 200_000))
            .collect();
        log(&d, events);
        let p = Plays::read(&d);
        let counted: Vec<&String> = p.count.iter().map(|(id, _)| id).collect();
        assert_eq!(counted, ids.iter().collect::<Vec<_>>());
        let last: Vec<&String> = p.last.iter().map(|(id, _)| id).collect();
        assert_eq!(last, ids.iter().collect::<Vec<_>>());
        let _ = fs::remove_dir_all(d);
    }
}
