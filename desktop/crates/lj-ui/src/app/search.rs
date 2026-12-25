// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The Search page's engine, wired as the phone's Search screen wires it (SearchScreen.kt): the
//! library read for search once (lj-search's [`SearchIndex`]), a search per keystroke on a thread
//! of its own, the tracks found by meaning once the typing pauses, the lyrics index, the aliases
//! of artists and the listening statistics the order within a tier reads.
//!
//! When work runs (all of it off the window's thread):
//! - The index is built when the library changes; a library whose tracks read the same keeps the
//!   index it has.
//! - Each change of the field starts a search; the one before is cancelled, and an answer for
//!   anything but the newest search is dropped. The answer shows at once.
//! - [`SEMANTIC_DEBOUNCE_MS`] after a keystroke, with
//!   [`lj_search::meaning::MIN_SEMANTIC_QUERY_CHARS`] characters or more and
//!   "Use SMART" on, SMART is asked for the tracks nearest the query by meaning; they count only
//!   while the trimmed query is still the one they were asked for. Until then the names, years
//!   and lyrics show alone. When the analysis ends under an open query it is asked once more:
//!   there may be vectors now that the first answer lacked.
//! - The progress line shows only once a search, or the reading of lyrics, has lasted
//!   [`SEARCH_PROGRESS_DELAY_MS`].
//! - The lyrics index loads while the page is open, from the cached index first; statistics and
//!   the alias index are read when the page opens.
//!
//! Every wait is one sleep started by a keystroke, and ends: with the field empty, or the page at
//! rest, nothing runs and nothing is scheduled.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use iced::futures::channel::mpsc;
use iced::futures::StreamExt as _;
use iced::Task;
use lj_analysis::text::EntityIndex;
use lj_app_analysis::protocol::source_revision;
use lj_search::highlight::{search_highlight_ranges, utf16_range_to_bytes};
use lj_search::lyrics_cache::{
    lyrics_identity, FileLyricsStorage, LoadInputs, LyricsSearchCache, LyricsSnapshot, LyricsTrack,
    ReadFailure,
};
use lj_search::meaning::{wants_semantic, SEMANTIC_CANDIDATE_LIMIT, SEMANTIC_DEBOUNCE_MS};
use lj_search::rank::AliasMatches;
use lj_search::text::len16;
use lj_search::{
    run_search, Listens, ScoredTrack, Search, SearchIndex, SearchOutcome, SearchTrack,
    SEARCH_PROGRESS_DELAY_MS,
};

use super::library::Lib;
use super::{App, Message, Page};

/// Where the lyrics index is kept, in the cache folder (the phone's `lyrics-search-v1`).
pub const LYRICS_INDEX_FILE: &str = "lyrics-search-v1";

/// Bumped when the sidecar lookup changes what it can find (`LYRICS_SOURCES_VERSION`): the
/// desktop reads `.lrc` files beside the track as the phone does.
const LYRICS_SOURCES_VERSION: &str = "lrc1";

/// The lyric line under a result found by its lyrics (`SECONDARY`'s line).
pub const LYRIC_LINE: f32 = 18.0;

/// A search result row's height: one line more for the excerpt of the lyrics. The other rows
/// keep the lists' one height.
pub fn row_height(lyric: bool) -> f32 {
    if lyric {
        crate::theme::size::ROW + LYRIC_LINE
    } else {
        crate::theme::size::ROW
    }
}

/// The parts of `text` a search for `query` marks, as the phone marks them
/// (`searchHighlightRanges`): byte ranges of `text` in order, each with whether it is marked.
/// Empty when nothing is marked (a fuzzy match marks nothing: bolding text that is not the query
/// would claim a literal match the result does not have).
pub fn marked_parts(text: &str, query: &str) -> Vec<(Range<usize>, bool)> {
    let marks: Vec<Range<usize>> = search_highlight_ranges(text, query)
        .iter()
        .filter_map(|r| utf16_range_to_bytes(text, r))
        .collect();
    if marks.is_empty() {
        return Vec::new();
    }
    let mut parts = Vec::with_capacity(2 * marks.len() + 1);
    let mut at = 0;
    for m in marks {
        if m.start < at {
            continue;
        }
        if m.start > at {
            parts.push((at..m.start, false));
        }
        match parts.last_mut() {
            Some((last, true)) if last.end == m.start => last.end = m.end,
            _ => parts.push((m.start..m.end, true)),
        }
        at = m.end;
    }
    if at < text.len() {
        parts.push((at..text.len(), false));
    }
    parts
}

/// Search by meaning: the trimmed query and how many candidates, to the nearest tracks.
pub type Meaning = Arc<dyn Fn(&str, usize) -> Vec<ScoredTrack> + Send + Sync>;

/// What the lyrics load tells.
#[derive(Clone, Debug)]
pub enum LyricsNews {
    /// The index as far as it is read.
    Snapshot(Arc<LyricsSnapshot>),
    /// Whether songs are being read (lyrics count as pending only then).
    Reading(bool),
    /// The load ended.
    Done,
}

/// The search's messages: the answers of its threads.
#[derive(Clone, Debug)]
pub enum Sx {
    /// The index of this library.
    Indexed(Weak<Lib>, Arc<SearchIndex>),
    /// The answer of search `run` for `query`; `None` when it was cancelled.
    Found {
        run: u64,
        query: String,
        outcome: Option<Arc<SearchOutcome>>,
    },
    /// The typing paused after keystroke `typed`.
    Quiet(u64),
    /// A search or the reading of lyrics is still running after the progress delay.
    Slow(u64),
    /// SMART's candidates for `query`, asked after keystroke `typed`.
    Meaning {
        typed: u64,
        query: String,
        found: Arc<Vec<ScoredTrack>>,
    },
    /// The listening statistics, with the history file's size and time they were read at.
    Stats((u64, i64), Arc<HashMap<String, Listens>>),
    /// The alias index, `None` without the models.
    Entities(Option<Arc<EntityIndex>>),
    /// News of lyrics load number `.0`.
    Lyrics(u64, LyricsNews),
}

/// What one search reads.
#[derive(Clone)]
pub struct FindInputs {
    index: Arc<SearchIndex>,
    lyrics: Arc<LyricsSnapshot>,
    stats: Arc<HashMap<String, Listens>>,
    entities: Option<Arc<EntityIndex>>,
    semantic: Arc<Vec<ScoredTrack>>,
    now_ms: i64,
    cancel: Arc<AtomicBool>,
}

/// A piece of the search's work, run on a thread of its own ([`Job::task`]).
#[derive(Clone)]
pub enum Job {
    Index {
        lib: Arc<Lib>,
        old: Option<Arc<SearchIndex>>,
    },
    Find {
        run: u64,
        query: String,
        inputs: FindInputs,
    },
    Quiet(u64),
    Slow(u64),
    Meaning {
        typed: u64,
        query: String,
        meaning: Meaning,
    },
    Stats {
        data: PathBuf,
        /// The log the player writes, read from memory; `None`: read from the data folder.
        history: Option<Arc<lj_history::ListeningHistory<lj_history::files::FileHistoryStore>>>,
        key: (u64, i64),
    },
    Entities,
    Lyrics {
        load: u64,
        lib: Arc<Lib>,
        cache: Arc<Mutex<LyricsSearchCache>>,
        storage: PathBuf,
        cancel: Arc<AtomicBool>,
        /// What the library's scan could see: which songs not listed are gone.
        reach: Arc<lj_core::ScanReach>,
    },
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Job::Index { .. } => write!(f, "Index"),
            Job::Find { run, query, .. } => write!(f, "Find({run}, {query:?})"),
            Job::Quiet(t) => write!(f, "Quiet({t})"),
            Job::Slow(t) => write!(f, "Slow({t})"),
            Job::Meaning { typed, query, .. } => write!(f, "Meaning({typed}, {query:?})"),
            Job::Stats { .. } => write!(f, "Stats"),
            Job::Entities => write!(f, "Entities"),
            Job::Lyrics { load, .. } => write!(f, "Lyrics({load})"),
        }
    }
}

impl Job {
    /// The job as a task: its thread starts when the task is first run, never before (a task
    /// dropped unrun, as in the tests, does nothing).
    fn task(self) -> Task<Message> {
        let start = async move {
            let (tx, rx) = mpsc::unbounded();
            let spawned = std::thread::Builder::new()
                .name("lj-search".into())
                .spawn(move || {
                    self.run(true, &mut |sx| {
                        let _ = tx.unbounded_send(sx);
                    })
                });
            if let Err(e) = spawned {
                eprintln!("[search] no thread: {e}");
            }
            rx
        };
        Task::run(
            iced::futures::stream::once(start).flatten(),
            Message::Search,
        )
    }

    /// Does the work, telling its answers to `emit`. `wait` false skips the timers' sleeps (the
    /// tests deliver a timer when they choose).
    pub fn run(self, wait: bool, emit: &mut dyn FnMut(Sx)) {
        match self {
            Job::Index { lib, old } => {
                let songs = search_tracks(&lib);
                let index = match old {
                    Some(old) if old.songs() == songs.as_slice() => old,
                    _ => Arc::new(SearchIndex::build(songs)),
                };
                emit(Sx::Indexed(Arc::downgrade(&lib), index));
            }
            Job::Find { run, query, inputs } => {
                let outcome = find(&query, &inputs).map(Arc::new);
                emit(Sx::Found {
                    run,
                    query,
                    outcome,
                });
            }
            Job::Quiet(typed) => {
                if wait {
                    std::thread::sleep(Duration::from_millis(SEMANTIC_DEBOUNCE_MS));
                }
                emit(Sx::Quiet(typed));
            }
            Job::Slow(token) => {
                if wait {
                    std::thread::sleep(Duration::from_millis(SEARCH_PROGRESS_DELAY_MS));
                }
                emit(Sx::Slow(token));
            }
            Job::Meaning {
                typed,
                query,
                meaning,
            } => {
                let found = Arc::new(meaning(&query, SEMANTIC_CANDIDATE_LIMIT));
                emit(Sx::Meaning {
                    typed,
                    query,
                    found,
                });
            }
            Job::Stats { data, history, key } => {
                let history = history.unwrap_or_else(|| {
                    Arc::new(lj_history::ListeningHistory::new(
                        lj_history::files::FileHistoryStore::in_directory(&data),
                    ))
                });
                match history.stats() {
                    Ok(stats) => {
                        let by_id = stats
                            .iter()
                            .map(|(id, s)| (id.0.to_string(), Listens::from(s)))
                            .collect();
                        emit(Sx::Stats(key, Arc::new(by_id)));
                    }
                    // The order is an enhancement: the last good statistics stay.
                    Err(e) => eprintln!("[search] the listening statistics could not be read: {e}"),
                }
            }
            Job::Entities => emit(Sx::Entities(entities())),
            Job::Lyrics {
                load,
                lib,
                cache,
                storage,
                cancel,
                reach,
            } => {
                let (songs, paths) = lyrics_songs(&lib);
                drop(lib);
                load_lyrics(
                    load,
                    &songs,
                    &paths,
                    &cache,
                    (storage, &reach),
                    &cancel,
                    emit,
                );
            }
        }
    }
}

/// The library as the lyrics index reads it, and where each song's file is.
fn lyrics_songs(lib: &Lib) -> (Vec<LyricsTrack>, HashMap<String, PathBuf>) {
    let song = |t: &lj_core::Track| LyricsTrack {
        id: t.id.0.clone(),
        identity: lyrics_identity(
            Some(&t.path.to_string_lossy()),
            // An edit often leaves a file as large as it was: its time tells.
            Some(&source_revision(t.file_size, t.mtime_ms)),
            None,
            None,
        ),
    };
    (
        lib.core.iter().map(song).collect(),
        (lib.core.iter().map(|t| (t.id.0.clone(), t.path.clone()))).collect(),
    )
}

/// The library as search reads it: the names the rows show (an untagged song in a folder shown
/// as an album has the folder's name as its album), in the library's order.
pub fn search_tracks(lib: &Lib) -> Vec<SearchTrack> {
    lib.core
        .iter()
        .enumerate()
        .map(|(i, t)| {
            // The credit, unless it leaves out an artist the tags list.
            let credit = lib.artist(i).to_lowercase();
            let told = (t.artists.iter()).all(|a| credit.contains(&a.to_lowercase()));
            let artist = if told {
                lib.artist(i).to_string()
            } else {
                t.artist_line()
            };
            SearchTrack {
                id: t.id.0.clone(),
                title: Some(t.title.clone()),
                artist: (!artist.is_empty()).then_some(artist),
                album: lib.album(i).map(str::to_string),
                genre: t.genre.clone(),
                year: t.year,
                original_year: t.original_year,
            }
        })
        .collect()
}

/// One search, as the phone's effect runs it: the semantic candidates are those asked for this
/// very query (the caller passes none otherwise).
fn find(query: &str, i: &FindInputs) -> Option<SearchOutcome> {
    let entities = i.entities.as_deref();
    let alias = move |q: &str, artist: Option<&str>| entities.is_some_and(|e| e.matches(q, artist));
    let alias: &AliasMatches<'_> = &alias;
    let cancel = i.cancel.clone();
    let cancelled = move || cancel.load(Relaxed);
    let search = Search {
        semantic: &i.semantic,
        alias_matches: entities.is_some().then_some(alias),
        stats: Some(&i.stats),
        now_ms: i.now_ms,
        lyrics: None,
        cancelled: Some(&cancelled),
    };
    run_search(&i.index, &*i.lyrics, query, &search).ok()
}

/// The alias index, loaded once for the search and for the library's artists. Not for the
/// window's thread.
pub(super) fn entities() -> Option<Arc<EntityIndex>> {
    static LOADED: std::sync::OnceLock<Option<Arc<EntityIndex>>> = std::sync::OnceLock::new();
    LOADED.get_or_init(|| load_entities().map(Arc::new)).clone()
}

/// The alias index of the shipped models, read in place; none in the tests or without models.
fn load_entities() -> Option<EntityIndex> {
    if cfg!(test) {
        return None;
    }
    let dir = lj_app_analysis::locate_models()?;
    let bytes =
        lj_platform::mapped::FileBytes::open(&dir.join(lj_analysis::assets::MUSIC_ENTITIES))
            .ok()?;
    EntityIndex::parse(lj_analysis::bytes::SharedBytes::new(bytes))
}

/// A song's lyrics as the player's lyrics panel reads them (`super::lyrics::read`): embedded,
/// or a `.lrc` beside the file. A file that cannot be read is a failure (read again next time),
/// not "no lyrics".
fn read_lyrics(path: &Path) -> Result<Option<String>, ReadFailure> {
    super::lyrics::read(path)
        .map(|l| l.map(|l| l.text()))
        .map_err(|()| ReadFailure::Failed)
}

fn load_lyrics(
    load: u64,
    songs: &[LyricsTrack],
    paths: &HashMap<String, PathBuf>,
    cache: &Mutex<LyricsSearchCache>,
    (storage, reach): (PathBuf, &lj_core::ScanReach),
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(Sx),
) {
    if let Some(dir) = storage.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut store = FileLyricsStorage::new(storage);
    let emit = RefCell::new(emit);
    let mut read = |t: &LyricsTrack| {
        if cancel.load(Relaxed) {
            return Err(ReadFailure::Cancelled);
        }
        match paths.get(&t.id) {
            Some(path) => read_lyrics(path),
            None => Ok(None),
        }
    };
    let mut prints = |tracks: &[&LyricsTrack]| -> Result<HashMap<String, String>, ()> {
        let mut out = HashMap::with_capacity(tracks.len());
        for (n, t) in tracks.iter().enumerate() {
            if n % 256 == 0 && cancel.load(Relaxed) {
                return Err(());
            }
            let print = paths
                .get(&t.id)
                .map(|p| super::lyrics::sidecar_fingerprint(p))
                .unwrap_or_default();
            out.insert(t.id.clone(), print);
        }
        Ok(out)
    };
    let mut reading = |on: bool| (emit.borrow_mut())(Sx::Lyrics(load, LyricsNews::Reading(on)));
    let mut publish = |snapshot: LyricsSnapshot| {
        (emit.borrow_mut())(Sx::Lyrics(load, LyricsNews::Snapshot(Arc::new(snapshot))))
    };
    let cancelled = || cancel.load(Relaxed);
    {
        let mut cache = cache.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = cache.load(
            songs,
            &mut store,
            LoadInputs {
                read_lyrics: &mut read,
                sources_revision: LYRICS_SOURCES_VERSION,
                sidecar_fingerprints: &mut prints,
                reading: &mut reading,
                publish: &mut publish,
                cancelled: &cancelled,
                gone: &|id| reach.vouches_gone(id),
            },
        );
    }
    (emit.borrow_mut())(Sx::Lyrics(load, LyricsNews::Done));
}

/// The search's state.
pub struct Searching {
    /// The field's text last handled.
    seen: String,
    /// Keystrokes so far; the semantic request belongs to one.
    typed: u64,
    /// Searches started so far; only the newest one's answer is shown.
    run: u64,
    /// The newest search has not answered yet.
    running: bool,
    cancel: Arc<AtomicBool>,
    index: Option<Arc<SearchIndex>>,
    /// The library the index is (being) built for (held weakly, its address is not given to a
    /// later one).
    index_lib: Weak<Lib>,
    stats: Arc<HashMap<String, Listens>>,
    stats_key: Option<(u64, i64)>,
    entities: Option<Arc<EntityIndex>>,
    entities_asked: bool,
    lyrics: Arc<LyricsSnapshot>,
    lyrics_reading: bool,
    lyrics_load: u64,
    lyrics_cancel: Option<Arc<AtomicBool>>,
    lyrics_cache: Arc<Mutex<LyricsSearchCache>>,
    /// The Search page was open at the last look.
    open: bool,
    semantic: Arc<Vec<ScoredTrack>>,
    semantic_query: String,
    /// The typing has not paused yet: SMART is asked when it does.
    typing: bool,
    /// The analysis was at work at the last look.
    analysing: bool,
    /// The answer shown: song indices of the library, best first.
    pub songs: Vec<usize>,
    /// The same by id, and the excerpts by id: a new library maps them to its own places.
    ids: Vec<String>,
    snippet_ids: HashMap<String, String>,
    /// The excerpt of the lyrics beside a song found by its words, by song index.
    pub snippets: HashMap<usize, String>,
    /// The query the answer shown is for (its matches are marked with it).
    pub result_query: String,
    /// The progress line shows.
    pub progress: bool,
    slow: u64,
    was_pending: bool,
    /// Search by meaning; SMART's own unless a test set another.
    meaning: Option<Meaning>,
    /// The work scheduled, in order (the tests run it themselves).
    #[cfg(test)]
    pub jobs: Vec<Job>,
}

impl Default for Searching {
    fn default() -> Searching {
        Searching {
            seen: String::new(),
            typed: 0,
            run: 0,
            running: false,
            cancel: Arc::new(AtomicBool::new(false)),
            index: None,
            index_lib: Weak::new(),
            stats: Arc::default(),
            stats_key: None,
            entities: None,
            entities_asked: false,
            lyrics: Arc::default(),
            lyrics_reading: false,
            lyrics_load: 0,
            lyrics_cancel: None,
            lyrics_cache: Arc::new(Mutex::new(LyricsSearchCache::new())),
            open: false,
            semantic: Arc::default(),
            semantic_query: String::new(),
            typing: false,
            analysing: false,
            songs: Vec::new(),
            ids: Vec::new(),
            snippet_ids: HashMap::new(),
            snippets: HashMap::new(),
            result_query: String::new(),
            progress: false,
            slow: 0,
            was_pending: false,
            meaning: None,
            #[cfg(test)]
            jobs: Vec::new(),
        }
    }
}

impl Searching {
    /// Whether the semantic candidates for `query` are in (the tests).
    #[cfg(test)]
    pub fn semantic_for(&self, query: &str) -> bool {
        self.semantic_query == query && !self.semantic.is_empty()
    }

    /// Search by meaning through `meaning` instead of SMART (the tests).
    #[cfg(test)]
    pub fn set_meaning(&mut self, meaning: Meaning) {
        self.meaning = Some(meaning);
    }

    /// Clears the cancellation of the search scheduled as `job` (the tests: an answer that
    /// comes back although a newer search started).
    #[cfg(test)]
    pub fn uncancel(job: &Job) {
        if let Job::Find { inputs, .. } = job {
            inputs.cancel.store(false, Relaxed);
        }
    }
}

impl App {
    fn schedule(&mut self, job: Job) -> Task<Message> {
        #[cfg(test)]
        self.searching.jobs.push(job.clone());
        job.task()
    }

    pub(super) fn trimmed_search(&self) -> String {
        lj_library::kt::trim(&self.search).to_string()
    }

    /// The words the songs shown were found by: while a newer search runs, not the field's yet.
    pub(super) fn answered_search(&self) -> String {
        if self.searching.result_query.is_empty() {
            self.trimmed_search()
        } else {
            self.searching.result_query.clone()
        }
    }

    /// (A search for the field's query is outstanding, songs are being read for lyrics the
    /// query could be in.)
    fn search_pendings(&self) -> (bool, bool) {
        let st = &self.searching;
        let q = self.trimmed_search();
        if lj_library::kt::is_blank(&q) {
            return (false, false);
        }
        let searching = st.running || st.index.is_none() || st.result_query != q;
        (searching, st.lyrics_reading && len16(&q) >= 3)
    }

    /// A search or the reading of lyrics is outstanding (the progress line's condition).
    fn search_pending(&self) -> bool {
        let (searching, lyrics) = self.search_pendings();
        searching || lyrics
    }

    /// No answer to show yet: the page shows nothing rather than "No matches" (the phone's
    /// Loading and Blank modes). An earlier answer that found nothing still says so while the
    /// next search runs, as on the phone.
    pub fn search_answer_waits(&self) -> bool {
        let (searching, lyrics) = self.search_pendings();
        if searching {
            self.searching.result_query.is_empty()
        } else {
            lyrics
        }
    }

    /// After every message: starts what a change of the library, the page, "Use SMART" or the
    /// field asks for. Nothing when nothing changed.
    pub fn sync_search(&mut self) -> Task<Message> {
        let mut tasks = Vec::new();
        let lib = self.lib.clone();
        let open = self.page == Page::Search;
        if !std::ptr::eq(self.searching.index_lib.as_ptr(), Arc::as_ptr(&lib)) {
            self.searching.index_lib = Arc::downgrade(&lib);
            self.place_results();
            if lib.core.is_empty() {
                self.searching.index = Some(Arc::new(SearchIndex::build(Vec::new())));
                tasks.push(self.rerun());
            } else {
                let old = self.searching.index.clone();
                if old.as_ref().is_some_and(|i| i.songs().is_empty()) {
                    // The first songs: an answer over none of them, given or on its way, is not
                    // one for this library.
                    let st = &mut self.searching;
                    st.cancel.store(true, Relaxed);
                    st.run += 1;
                    st.running = false;
                    st.index = None;
                    st.result_query.clear();
                    tasks.push(self.settle(false));
                }
                tasks.push(self.schedule(Job::Index { lib, old }));
            }
            if open && self.searching.open {
                tasks.push(self.start_lyrics());
            }
        }
        if open && !self.searching.open {
            tasks.push(self.search_opened());
        }
        if !open && self.searching.open {
            if let Some(c) = self.searching.lyrics_cancel.take() {
                c.store(true, Relaxed);
            }
            self.searching.lyrics_reading = false;
        }
        self.searching.open = open;
        if !self.settings.smart_enabled && !self.searching.semantic.is_empty() {
            self.searching.semantic = Arc::default();
            self.searching.semantic_query.clear();
            tasks.push(self.rerun());
        }
        if self.search != self.searching.seen {
            self.searching.seen = self.search.clone();
            tasks.push(self.search_typed());
        }
        let analysing = self.x.analysis.active();
        let ended = std::mem::replace(&mut self.searching.analysing, analysing) && !analysing;
        // The answer on screen stays until the new one is in.
        if ended && open && !self.searching.typing {
            tasks.push(self.ask_meaning());
        }
        if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        }
    }

    /// The listening history changed (a listen recorded, an import or a merge of duplicates
    /// written, the log cleared or restored): the statistics the order reads are read again, at
    /// once while the page is open, else when it opens. The phone's Search reloads them whenever
    /// `historyRevision` moves (SearchScreen.kt:200-212), which a listen recorded
    /// (AppGraph.kt:351) and an import (AppGraph.kt:199) advance.
    pub(super) fn search_history_changed(&mut self) -> Task<Message> {
        self.searching.stats_key = None;
        if self.searching.open {
            self.search_stats()
        } else {
            Task::none()
        }
    }

    /// The statistics, when the history changed since they were read.
    fn search_stats(&mut self) -> Task<Message> {
        let data = self.deps.dirs.data.clone();
        let log = data.join(lj_history::files::names::LISTENING_HISTORY);
        let key = std::fs::metadata(&log).map_or((0, 0), |m| {
            let at = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            (m.len(), at)
        });
        if self.searching.stats_key == Some(key) {
            return Task::none();
        }
        self.searching.stats_key = Some(key);
        let history = self.deps.player.shared_history();
        self.schedule(Job::Stats { data, history, key })
    }

    /// The page opened: the statistics if the history changed, the alias index once, the lyrics.
    fn search_opened(&mut self) -> Task<Message> {
        let mut tasks = vec![self.search_stats()];
        if !self.searching.entities_asked {
            self.searching.entities_asked = true;
            tasks.push(self.schedule(Job::Entities));
        }
        tasks.push(self.start_lyrics());
        Task::batch(tasks)
    }

    /// Loads the lyrics index for the library (the cached one at once, then what is new).
    fn start_lyrics(&mut self) -> Task<Message> {
        if let Some(c) = self.searching.lyrics_cancel.take() {
            c.store(true, Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.searching.lyrics_cancel = Some(cancel.clone());
        self.searching.lyrics_load += 1;
        self.searching.lyrics_reading = true;
        let job = Job::Lyrics {
            load: self.searching.lyrics_load,
            lib: Arc::clone(&self.lib),
            cache: self.searching.lyrics_cache.clone(),
            storage: self.deps.dirs.cache.join(LYRICS_INDEX_FILE),
            cancel,
            reach: Arc::clone(&self.x.scan_reach),
        };
        self.schedule(job)
    }

    /// The field changed: a search at once, the semantic request after a pause.
    fn search_typed(&mut self) -> Task<Message> {
        self.searching.typed += 1;
        // Candidates count only for the query they were asked for.
        self.searching.semantic = Arc::default();
        self.searching.semantic_query.clear();
        self.searching.typing = false;
        self.searching.progress = false;
        let q = self.trimmed_search();
        if lj_library::kt::is_blank(&q) {
            self.searching.cancel.store(true, Relaxed);
            // An answer already on its way fills nothing in.
            self.searching.run += 1;
            self.searching.running = false;
            self.searching.songs.clear();
            self.searching.ids.clear();
            self.searching.snippet_ids.clear();
            self.searching.snippets.clear();
            self.searching.result_query.clear();
            self.searching.was_pending = false;
            if self.page == Page::Search {
                self.rebuild();
            }
            return Task::none();
        }
        let mut tasks = vec![self.rerun()];
        if self.settings.smart_enabled && wants_semantic(&q) {
            let typed = self.searching.typed;
            self.searching.typing = true;
            tasks.push(self.schedule(Job::Quiet(typed)));
        }
        tasks.push(self.settle(true));
        Task::batch(tasks)
    }

    /// The answer's songs at their places in the library shown, the list laid out again.
    fn place_results(&mut self) {
        self.map_results();
        if self.page == Page::Search {
            self.rebuild();
        }
    }

    /// The results as songs of the library as it is now.
    pub(super) fn map_results(&mut self) {
        let lib = self.lib.clone();
        let st = &mut self.searching;
        st.songs.clear();
        st.snippets.clear();
        for id in &st.ids {
            let Some(&i) = lib.by_id.get(id) else {
                continue;
            };
            st.songs.push(i);
            if let Some(s) = st.snippet_ids.get(id) {
                st.snippets.insert(i, s.clone());
            }
        }
    }

    /// Searches the field's query again with what is known now (the newest search only counts).
    fn rerun(&mut self) -> Task<Message> {
        let q = self.trimmed_search();
        if lj_library::kt::is_blank(&q) {
            return Task::none();
        }
        self.searching.cancel.store(true, Relaxed);
        let Some(index) = self.searching.index.clone() else {
            // The index is being built: the search starts when it is in.
            return Task::none();
        };
        let st = &mut self.searching;
        st.run += 1;
        st.running = true;
        st.cancel = Arc::new(AtomicBool::new(false));
        let semantic = if st.semantic_query == q {
            st.semantic.clone()
        } else {
            Arc::default()
        };
        let inputs = FindInputs {
            index,
            lyrics: st.lyrics.clone(),
            stats: st.stats.clone(),
            entities: st.entities.clone(),
            semantic,
            now_ms: self.clock.now_ms(),
            cancel: st.cancel.clone(),
        };
        let run = st.run;
        self.schedule(Job::Find {
            run,
            query: q,
            inputs,
        })
    }

    /// Asks SMART for the tracks nearest the field's query by meaning.
    fn ask_meaning(&mut self) -> Task<Message> {
        let query = self.trimmed_search();
        if !self.settings.smart_enabled || !wants_semantic(&query) {
            return Task::none();
        }
        let meaning = self.searching.meaning.clone().unwrap_or_else(|| {
            let smart = self.deps.smart.clone();
            Arc::new(move |q: &str, n: usize| smart.semantic_search(q, n).candidates)
        });
        self.schedule(Job::Meaning {
            typed: self.searching.typed,
            query,
            meaning,
        })
    }

    /// Starts the progress delay when something became pending (or the query changed while
    /// it is); hides the line once nothing is.
    fn settle(&mut self, fresh: bool) -> Task<Message> {
        let pending = self.search_pending();
        let was = std::mem::replace(&mut self.searching.was_pending, pending);
        if !pending {
            self.searching.progress = false;
            return Task::none();
        }
        if fresh || !was {
            self.searching.slow += 1;
            let token = self.searching.slow;
            return self.schedule(Job::Slow(token));
        }
        Task::none()
    }

    pub fn update_search(&mut self, sx: Sx) -> Task<Message> {
        match sx {
            Sx::Indexed(of, index) => {
                if !of.ptr_eq(&self.searching.index_lib) {
                    return Task::none();
                }
                let same = self
                    .searching
                    .index
                    .as_ref()
                    .is_some_and(|i| Arc::ptr_eq(i, &index));
                self.searching.index = Some(index);
                if same && !self.searching.running && !self.searching.result_query.is_empty() {
                    // The same tracks: the answer shown stands, its songs mapped to the new
                    // library's places (the same, in the same order).
                    return Task::none();
                }
                let t = self.rerun();
                Task::batch([t, self.settle(false)])
            }
            Sx::Found {
                run,
                query,
                outcome,
            } => {
                if run != self.searching.run {
                    return Task::none();
                }
                let Some(outcome) = outcome else {
                    return Task::none();
                };
                self.searching.running = false;
                let index = self.searching.index.clone().unwrap_or_default();
                let songs = index.songs();
                self.searching.ids = outcome
                    .tracks
                    .iter()
                    .filter_map(|&p| songs.get(p).map(|t| t.id.clone()))
                    .collect();
                self.searching.snippet_ids = outcome.lyric_snippets.clone();
                let other_words = self.searching.result_query != query;
                self.searching.result_query = query;
                // Enter in the field picks the first result: it stays the first of these, and
                // picked before this answer to newer words was in, it is this answer's first.
                let sel = &self.list.sel;
                let first = self.page == Page::Search && sel.len() == 1 && sel.contains(0);
                self.place_results();
                if first
                    && (other_words || self.list.sel.is_empty())
                    && self.list.sections.count() > 0
                {
                    self.list.sel.move_to(0, false);
                }
                self.settle(false)
            }
            Sx::Quiet(typed) => {
                if typed != self.searching.typed {
                    return Task::none();
                }
                self.searching.typing = false;
                self.ask_meaning()
            }
            Sx::Meaning {
                typed: _,
                query,
                found,
            } => {
                if self.trimmed_search() != query || !self.settings.smart_enabled {
                    return Task::none();
                }
                self.searching.semantic = found;
                self.searching.semantic_query = query;
                let t = self.rerun();
                Task::batch([t, self.settle(false)])
            }
            Sx::Slow(token) => {
                if token == self.searching.slow && self.search_pending() {
                    self.searching.progress = true;
                }
                Task::none()
            }
            Sx::Stats(key, stats) => {
                if self.searching.stats_key != Some(key) {
                    return Task::none();
                }
                self.searching.stats = stats;
                self.rerun()
            }
            Sx::Entities(entities) => {
                let some = entities.is_some();
                self.searching.entities = entities;
                if some {
                    self.rerun()
                } else {
                    Task::none()
                }
            }
            Sx::Lyrics(load, news) => {
                if load != self.searching.lyrics_load {
                    return Task::none();
                }
                match news {
                    LyricsNews::Snapshot(s) => {
                        // An empty index after an empty one changes no answer.
                        if s.is_empty() && self.searching.lyrics.is_empty() {
                            return Task::none();
                        }
                        self.searching.lyrics = s;
                        let t = self.rerun();
                        Task::batch([t, self.settle(false)])
                    }
                    LyricsNews::Reading(on) => {
                        self.searching.lyrics_reading = on;
                        self.settle(false)
                    }
                    LyricsNews::Done => {
                        self.searching.lyrics_reading = false;
                        self.searching.lyrics_cancel = None;
                        self.settle(false)
                    }
                }
            }
        }
    }

    /// Runs the scheduled work here, timers at once, until none is left (the tests). Returns the
    /// jobs run, in order.
    #[cfg(test)]
    pub fn search_run_all(&mut self) -> Vec<String> {
        let mut done = Vec::new();
        for _ in 0..1000 {
            if self.searching.jobs.is_empty() {
                return done;
            }
            let job = self.searching.jobs.remove(0);
            done.push(format!("{job:?}"));
            self.search_run(job);
        }
        panic!("the search's work does not end: {done:?}");
    }

    /// Runs one job here and delivers its answers (the tests).
    #[cfg(test)]
    pub fn search_run(&mut self, job: Job) {
        let mut answers = Vec::new();
        job.run(false, &mut |sx| answers.push(sx));
        for sx in answers {
            let _ = self.update(Message::Search(sx));
        }
    }
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
