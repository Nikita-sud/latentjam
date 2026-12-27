// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The music library: which folders the user added, and the tracks found in them.
//!
//! A scan walks the folders (cheap: names and file sizes only) and reads tags only for files that
//! are new or changed since the last scan. What was read is kept in a cache file keyed by path,
//! size and modification time, so a second start reads no tags at all.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::model::{track_key, TagInfo, Track};
use crate::reach::{ReachBuilder, ScanReach};
use crate::traits::{AppDirs, TagReader};
use crate::{atomic_file, pathcodec, Error, Result};

mod added;
mod folder_picture;

pub use folder_picture::folder_picture;

/// Milliseconds since the Unix epoch.
type Clock = fn() -> i64;

/// File extensions the scan picks up (lower case). `m4a` also covers ALAC, `m4b` is the same
/// container under an audiobook's name; `aif`, `aiff` and
/// `aifc` are AIFF and AIFF-C, as the phone scans them (Android `aif`/`aiff`, iOS `aifc` too);
/// `mka`, `mkv` and `webm` are Matroska, played for their audio track (a video file without one
/// fails to play like any other undecodable file).
pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "m4a", "m4b", "mp4", "aac", "wav", "aif", "aiff", "aifc",
    "mka", "mkv", "webm",
];

const FOLDERS_FILE: &str = "folders.json";
const CACHE_FILE: &str = "scan-cache-v1.json";

/// The user's folders and where library files live.
pub struct Library {
    data_dir: PathBuf,
    cache_dir: PathBuf,
    folders: Vec<PathBuf>,
    /// The folder list's file could not be read and could not be kept aside either: it is not
    /// written over this session.
    keep_off: bool,
    /// Stops the scan started last: set when another takes its place.
    running: Mutex<Option<Arc<AtomicBool>>>,
    /// Held by a scan from its reading of the cache file to its writing of it.
    cache_turn: Arc<Mutex<()>>,
}

#[derive(Serialize, Deserialize)]
struct FoldersFile {
    version: u32,
    /// Paths in [`pathcodec`] form so non-UTF-8 names survive.
    folders: Vec<String>,
}

impl Library {
    /// Loads the folder list. A missing file means "no folders yet". A file that does not parse
    /// means that too, and is kept aside as `folders.json.bad` so the next save does not write
    /// over it; when even that fails, the list is not saved this session. A file that cannot be
    /// read at all means it too, but stays, and is not written over while it cannot be read.
    pub fn open(dirs: &AppDirs) -> Library {
        let path = dirs.data.join(FOLDERS_FILE);
        let mut keep_off = false;
        let broken = |e: String, keep_off: &mut bool| {
            eprintln!("[library] cannot read {}: {e}", path.display());
            *keep_off = atomic_file::keep_aside(&path, "library").is_err();
            Vec::new()
        };
        // A file that cannot be read at all stays where it is and is not written over while it
        // cannot be read (`atomic_file::read_stored`); only bytes that do not parse go aside.
        let folders = match atomic_file::read_stored(&path) {
            atomic_file::Stored::Read(bytes) => match serde_json::from_slice::<FoldersFile>(&bytes)
            {
                Ok(f) => f
                    .folders
                    .iter()
                    .filter_map(|s| pathcodec::decode(s))
                    .collect(),
                Err(e) => broken(e.to_string(), &mut keep_off),
            },
            atomic_file::Stored::Missing => Vec::new(),
            atomic_file::Stored::Unreadable(e) => {
                eprintln!("[library] cannot read {}: {e}; it is kept", path.display());
                Vec::new()
            }
        };
        Library {
            data_dir: dirs.data.clone(),
            cache_dir: dirs.cache.clone(),
            folders,
            keep_off,
            running: Mutex::new(None),
            cache_turn: Arc::default(),
        }
    }

    pub fn folders(&self) -> &[PathBuf] {
        &self.folders
    }

    /// Adds a folder and saves the list. Returns `false` if it was already there.
    pub fn add_folder(&mut self, folder: PathBuf) -> Result<bool> {
        if self.folders.contains(&folder) {
            return Ok(false);
        }
        self.folders.push(folder);
        if let Err(e) = self.save_folders() {
            self.folders.pop();
            return Err(e);
        }
        Ok(true)
    }

    /// Forgets a folder (its files stay where they are) and saves the list. Returns `false` if
    /// it was not there. The list in memory changes only when the file was written.
    pub fn remove_folder(&mut self, folder: &Path) -> Result<bool> {
        let Some(i) = self.folders.iter().position(|f| f == folder) else {
            return Ok(false);
        };
        let gone = self.folders.remove(i);
        if let Err(e) = self.save_folders() {
            self.folders.insert(i, gone);
            return Err(e);
        }
        Ok(true)
    }

    fn save_folders(&self) -> Result<()> {
        if self.keep_off {
            return Err(Error::Format(
                "the folder list's file could not be read and is not written over".to_string(),
            ));
        }
        let file = FoldersFile {
            version: 1,
            folders: self.folders.iter().map(|p| pathcodec::encode(p)).collect(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(|e| Error::Format(e.to_string()))?;
        atomic_file::write(&self.data_dir.join(FOLDERS_FILE), &bytes)?;
        Ok(())
    }

    /// Stops the scan that runs, if any: what it read stays in the cache, and it sends no
    /// [`ScanEvent::Finished`].
    pub fn stop_scan(&self) {
        self.replace_running(None);
    }

    fn replace_running(&self, next: Option<Arc<AtomicBool>>) {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(replaced) = std::mem::replace(&mut *running, next) {
            replaced.store(true, Ordering::Relaxed);
        }
    }

    /// Scans all folders on a new thread. `on_event` is called from that thread. A scan that
    /// still runs is stopped: what it read stays in the cache, and it sends no
    /// [`ScanEvent::Finished`].
    pub fn start_scan(
        &self,
        reader: Arc<dyn TagReader>,
        mut on_event: impl FnMut(ScanEvent) + Send + 'static,
    ) -> JoinHandle<()> {
        let folders = self.folders.clone();
        let cache_dir = self.cache_dir.clone();
        let data_dir = self.data_dir.clone();
        let cache_turn = self.cache_turn.clone();
        let stop = Arc::new(AtomicBool::new(false));
        self.replace_running(Some(stop.clone()));
        std::thread::Builder::new()
            .name("library-scan".into())
            .spawn(move || {
                let dates = Some((data_dir.as_path(), now_ms as Clock));
                let result = scan_until(
                    &folders,
                    dates,
                    &cache_dir,
                    reader.as_ref(),
                    &mut |p| on_event(ScanEvent::Progress(p)),
                    &stop,
                    &cache_turn,
                );
                if let Some(result) = result {
                    on_event(ScanEvent::Finished(Box::new(result)));
                }
            })
            .expect("spawn scan thread")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanProgress {
    /// Audio files found so far by the walk.
    pub found: usize,
    /// Files whose tags are known (from cache or read).
    pub done: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanStats {
    pub files: usize,
    pub from_cache: usize,
    pub tags_read: usize,
    pub failed: usize,
    pub walk_ms: u64,
    pub total_ms: u64,
}

#[derive(Clone, Debug, Default)]
pub struct ScanResult {
    pub tracks: Vec<Track>,
    pub stats: ScanStats,
    /// What the walk could see: which tracks not found it vouches are gone. Made by the walk
    /// itself, not looked up again later, so a drive that comes back meanwhile changes nothing.
    pub reach: ScanReach,
}

#[derive(Clone, Debug)]
pub enum ScanEvent {
    Progress(ScanProgress),
    /// Boxed: many times the size of a progress report, and sent once a scan.
    Finished(Box<ScanResult>),
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    entries: Vec<CacheEntry>,
}

/// [`CacheFile`] as written: the same JSON, from entries borrowed where they are.
#[derive(Serialize)]
struct CacheFileOut<'a> {
    version: u32,
    entries: Vec<&'a CacheEntry>,
}

#[derive(Serialize, Deserialize, Clone)]
struct CacheEntry {
    key: String,
    size: u64,
    mtime_ms: i64,
    tags: TagInfo,
    /// Not read, or not to the end: `tags` is then what is known all the same. Read again by the
    /// next scan unless `damaged`.
    #[serde(default)]
    failed: bool,
    /// The file could be read and its tags make no sense: it is read again only once it changes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    damaged: bool,
    /// Read by a version that keeps `TagInfo::original_year`; an entry without it is read once
    /// more, and stands until that read succeeds.
    #[serde(default)]
    original_read: bool,
    /// Read by a version that measures every length, keeps `TagInfo::credit` and repairs garbled
    /// text; an entry without it is read once more, as above.
    #[serde(default)]
    read_anew: bool,
    /// Read by a version that takes what can be read of tags the editor leaves alone; an entry
    /// without it that names no title, artist or album is read once more, as above.
    #[serde(default)]
    refused_read: bool,
    /// Read by a version that names the genres older taggers wrote as numbers ("(17)"); an entry
    /// without it whose genre holds a digit is read once more, as above.
    #[serde(default)]
    genres_named: bool,
    /// Read by a version that reads the tags inside WAV and AIFF files; an entry of such a file
    /// without it is read once more, as above.
    #[serde(default)]
    riff_read: bool,
    /// Read by a version that takes an album artist or a genre an MP3 file names only in a user
    /// text (TXXX); an entry of such a file without it that lacks one is read once more, as above.
    #[serde(default)]
    user_texts_read: bool,
    /// When the song joined the library, unless that is `mtime_ms`: a second copy of what
    /// [`added`] keeps, for when that file is lost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    added_ms: Option<i64>,
}

impl CacheEntry {
    fn added(&self) -> i64 {
        self.added_ms.unwrap_or(self.mtime_ms)
    }

    /// What the cache file holds of the read (not `added_ms`, filled in later).
    fn state(&self) -> (u64, i64, TagInfo, [bool; 8]) {
        let tags = TagInfo {
            incomplete: false,
            ..self.tags.clone()
        };
        let read = [
            self.failed,
            self.damaged,
            self.original_read,
            self.read_anew,
            self.refused_read,
            self.genres_named,
            self.riff_read,
            self.user_texts_read,
        ];
        (self.size, self.mtime_ms, tags, read)
    }

    /// Nothing more is to be learned from the file at `path` while it stays the same.
    fn settled(&self, path: &Path) -> bool {
        let tags = &self.tags;
        let riff = has_extension(path, &["wav", "aif", "aiff", "aifc"]);
        let lacks = |text: &Option<String>| text.as_deref().is_none_or(|t| t.trim().is_empty());
        let partial_mp3 =
            has_extension(path, &["mp3"]) && (lacks(&tags.album_artist) || lacks(&tags.genre));
        let named = tags.title.is_some() || !tags.artists.is_empty() || tags.album.is_some();
        let numbered =
            (tags.genre.as_deref()).is_some_and(|g| g.contains(|c: char| c.is_ascii_digit()));
        self.original_read
            && self.read_anew
            && (self.genres_named || !numbered)
            && (self.refused_read || named)
            && (self.riff_read || !riff)
            && (self.user_texts_read || !partial_mp3)
            && (!self.failed || self.damaged)
    }

    /// The same file read once more: a length known before stays when the new one is within a
    /// second of it. The song's sound vector is kept by its exact length, and is as good as one
    /// made anew: the 10 s windows it was made from start at most 0.8 of the difference elsewhere.
    fn keep_length(&mut self, older: &CacheEntry) {
        let same_bytes = (older.size, older.mtime_ms) == (self.size, self.mtime_ms);
        let known = older.tags.duration_ms;
        if same_bytes && known > 0 && known.abs_diff(self.tags.duration_ms) <= 1000 {
            self.tags.duration_ms = known;
        }
    }

    /// A failed read of a file `older` tells of: what was known of it stays.
    fn keep_known(&mut self, older: CacheEntry) {
        let same_bytes = (older.size, older.mtime_ms) == (self.size, self.mtime_ms);
        if same_bytes && !older.failed {
            *self = older;
        } else if !self.damaged {
            // Its new tags, when only its end could not be read, else the ones it had.
            if self.tags.incomplete {
                if self.tags.duration_ms == 0 {
                    self.tags.duration_ms = older.tags.duration_ms;
                }
            } else {
                self.tags = older.tags;
            }
        }
    }
}

struct Found {
    path: PathBuf,
    size: u64,
    mtime_ms: i64,
}

/// Scans `folders`, reusing and then rewriting the cache in `cache_dir`. Each song's date added is
/// what the cache has, else the file's own date.
pub fn scan(
    folders: &[PathBuf],
    cache_dir: &Path,
    reader: &dyn TagReader,
    progress: &mut dyn FnMut(ScanProgress),
) -> ScanResult {
    scan_dated(folders, None, cache_dir, reader, progress)
}

/// [`scan`], with the dates songs were added kept in the data folder given (see [`added`]) by the
/// clock given.
fn scan_dated(
    folders: &[PathBuf],
    dates: Option<(&Path, Clock)>,
    cache_dir: &Path,
    reader: &dyn TagReader,
    progress: &mut dyn FnMut(ScanProgress),
) -> ScanResult {
    let (stop, cache_turn) = (AtomicBool::new(false), Mutex::new(()));
    scan_until(
        folders,
        dates,
        cache_dir,
        reader,
        progress,
        &stop,
        &cache_turn,
    )
    .expect("a scan nobody stops ends")
}

/// [`scan_dated`] until `stop` is set: then none, with what was read by then in the cache.
///
/// `cache_turn` is held only where nothing waits for the folders scanned: not in the walk, and
/// while tags are read only by this thread, which looks at `stop` and never at a file. So a scan
/// stuck on a dead network folder does not hold up the one that takes its place.
fn scan_until(
    folders: &[PathBuf],
    dates: Option<(&Path, Clock)>,
    cache_dir: &Path,
    reader: &dyn TagReader,
    progress: &mut dyn FnMut(ScanProgress),
    stop: &AtomicBool,
    cache_turn: &Mutex<()>,
) -> Option<ScanResult> {
    let start = Instant::now();
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut last_report = Instant::now();
    let mut reach = ReachBuilder::default();
    for folder in folders {
        reach.root(folder);
        let listed = walk(folder, stop, &mut reach, &mut |f: Found| {
            // Nested folders must not list a file twice.
            if seen.insert(track_key(&f.path)) {
                found.push(f);
                if last_report.elapsed().as_millis() >= 100 {
                    last_report = Instant::now();
                    progress(ScanProgress {
                        found: found.len(),
                        done: 0,
                    });
                }
            }
        });
        if !listed {
            reach.unreadable_root(folder);
        }
    }
    let walk_ms = start.elapsed().as_millis() as u64;
    let mut reach = reach.finish();

    let turn = cache_turn.lock().unwrap_or_else(PoisonError::into_inner);
    if stop.load(Ordering::Relaxed) {
        // The walk may be cut short, and a later scan may have written the cache already.
        return None;
    }
    let cache_path = cache_dir.join(CACHE_FILE);
    let mut cache = load_cache(&cache_path);
    let cached = cache.len();

    // Entries are moved out of the cache, not copied: at 100,000 files a copy of every tag
    // was tens of megabytes held at the same time as the cache itself.
    let mut entries: Vec<Option<CacheEntry>> = Vec::with_capacity(found.len());
    let mut misses = Vec::new();
    let mut older = HashMap::new();
    let mut seen_files = Vec::with_capacity(found.len());
    for (i, f) in found.iter().enumerate() {
        let key = pathcodec::encode(&f.path);
        let entry = cache.remove(&key);
        seen_files.push(added::Seen {
            key: track_key(&f.path).0,
            size: f.size,
            mtime_ms: f.mtime_ms,
            cached: entry.as_ref().map(CacheEntry::added),
        });
        match entry {
            Some(mut e) => {
                e.key = key;
                if e.size == f.size && e.mtime_ms == f.mtime_ms && e.settled(&f.path) {
                    entries.push(Some(e));
                } else {
                    entries.push(None);
                    misses.push(i);
                    older.insert(i, e);
                }
            }
            None => {
                entries.push(None);
                misses.push(i);
            }
        }
    }
    // What is left are files gone or away (a changed file was taken out above). Those the walk
    // does not vouch are gone keep their entry: the tags need not be read again when the folder
    // is back.
    let mut away: Vec<CacheEntry> = Vec::new();
    let mut away_files = Vec::new();
    for (key, mut e) in cache {
        let Some(path) = pathcodec::decode(&key) else {
            continue;
        };
        let id = track_key(&path);
        if !reach.vouches_gone(&id.0) {
            reach.keep(&id.0);
            e.key = key;
            away_files.push(added::Seen {
                key: id.0,
                size: e.size,
                mtime_ms: e.mtime_ms,
                cached: Some(e.added()),
            });
            away.push(e);
        }
    }
    let from_cache = found.len() - misses.len();
    progress(ScanProgress {
        found: found.len(),
        done: from_cache,
    });

    let keep = |read: Vec<(usize, CacheEntry)>| {
        let mut failed = 0;
        let mut learned = false;
        for (i, mut entry) in read {
            let known = older.remove(&i);
            let before = known.as_ref().map(CacheEntry::state);
            match known {
                // Busy or away for a moment, most likely.
                Some(older) if entry.failed => entry.keep_known(older),
                Some(older) => entry.keep_length(&older),
                None => {}
            }
            // A file that still cannot be read is no reason to write the whole cache again.
            learned |= before != Some(entry.state());
            failed += usize::from(entry.failed);
            entries[i] = Some(entry);
        }
        // Stopped before these were read again: what was known of them stays.
        for (i, entry) in older {
            entries[i] = Some(entry);
        }

        let added: Vec<i64> = match dates {
            Some((data_dir, now)) => added::dates(data_dir, &seen_files, away_files, &reach, now()),
            None => (seen_files.iter())
                .map(|f| f.cached.unwrap_or(f.mtime_ms))
                .collect(),
        };
        for (e, &at) in entries.iter_mut().zip(&added) {
            if let Some(e) = e {
                e.added_ms = (at != e.mtime_ms).then_some(at);
            }
        }

        // Rewrite the cache only when something changed: a pure cache start writes nothing. It is
        // written from the entries in place, before their tags move into the tracks.
        let kept = entries.iter().flatten().count();
        if learned || kept + away.len() != cached {
            // Away entries last, in key order, so that two scans of the same state write the same.
            away.sort_by(|a, b| a.key.cmp(&b.key));
            let file = CacheFileOut {
                version: 1,
                entries: entries.iter().flatten().chain(&away).collect(),
            };
            match serde_json::to_vec(&file) {
                Ok(bytes) => {
                    if let Err(e) = atomic_file::write(&cache_path, &bytes) {
                        eprintln!("[library] cannot write scan cache: {e}");
                    }
                }
                Err(e) => eprintln!("[library] cannot encode scan cache: {e}"),
            }
        }
        drop(turn);
        (entries, added, failed)
    };
    let (entries, added, failed) =
        read_tags_parallel(&found, &misses, reader, from_cache, progress, stop, keep);
    if stop.load(Ordering::Relaxed) {
        return None;
    }

    let mut tracks = Vec::with_capacity(found.len());
    for ((f, e), added_ms) in found.into_iter().zip(entries).zip(added) {
        let Some(e) = e else { continue };
        tracks.push(Track {
            added_ms,
            ..Track::from_tags(f.path, e.tags, f.size, f.mtime_ms)
        });
    }
    tracks.sort_by(|a, b| a.path.cmp(&b.path));

    let stats = ScanStats {
        files: tracks.len(),
        from_cache,
        tags_read: misses.len(),
        failed,
        walk_ms,
        total_ms: start.elapsed().as_millis() as u64,
    };
    Some(ScanResult {
        tracks,
        stats,
        reach,
    })
}

fn load_cache(path: &Path) -> HashMap<String, CacheEntry> {
    let Ok(bytes) = fs::read(path) else {
        return HashMap::new();
    };
    match serde_json::from_slice::<CacheFile>(&bytes) {
        // The key moves into the map; the entry gets it back when it is used.
        Ok(f) if f.version == 1 => f
            .entries
            .into_iter()
            .map(|mut e| (std::mem::take(&mut e.key), e))
            .collect(),
        Ok(_) => HashMap::new(),
        Err(e) => {
            eprintln!("[library] ignoring broken scan cache: {e}");
            HashMap::new()
        }
    }
}

/// Reads tags of the files at `indices` on a few threads; tag reading is mostly file I/O and
/// parsing, so it scales with cores on a large first scan.
///
/// `keep` gets what was read, on the calling thread: all of it, or once `stop` is set what there
/// is by then. It does not wait for the reads still going on, which may never end; this function
/// does.
fn read_tags_parallel<R>(
    found: &[Found],
    indices: &[usize],
    reader: &dyn TagReader,
    done_before: usize,
    progress: &mut dyn FnMut(ScanProgress),
    stop: &AtomicBool,
    keep: impl FnOnce(Vec<(usize, CacheEntry)>) -> R,
) -> R {
    if indices.is_empty() {
        return keep(Vec::new());
    }
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(1, 8)
        .min(indices.len());
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let out = Mutex::new(Vec::with_capacity(indices.len()));
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let n = next.fetch_add(1, Ordering::Relaxed);
                let Some(&i) = indices.get(n) else { break };
                let f = &found[i];
                let (tags, failed, damaged) = match reader.read(&f.path) {
                    Ok(t) => {
                        if t.incomplete {
                            eprintln!("[library] {} was not read to the end", f.path.display());
                        }
                        let failed = t.incomplete;
                        (t, failed, false)
                    }
                    Err(e) => {
                        eprintln!("[library] tags of {}: {e}", f.path.display());
                        (TagInfo::default(), true, !matches!(e, Error::Io(_)))
                    }
                };
                let entry = CacheEntry {
                    key: pathcodec::encode(&f.path),
                    size: f.size,
                    mtime_ms: f.mtime_ms,
                    tags,
                    failed,
                    damaged,
                    original_read: true,
                    read_anew: true,
                    refused_read: true,
                    genres_named: true,
                    riff_read: true,
                    user_texts_read: true,
                    added_ms: None,
                };
                out.lock().unwrap().push((i, entry));
                // Release: whoever sees the count sees the entry too.
                done.fetch_add(1, Ordering::Release);
            });
        }
        // The calling thread reports progress while the workers run.
        let total = found.len();
        loop {
            let d = done.load(Ordering::Acquire);
            progress(ScanProgress {
                found: total,
                done: done_before + d,
            });
            if d >= indices.len() || stop.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let read = std::mem::take(&mut *out.lock().unwrap());
        keep(read)
    })
}

/// A leading dot hides an entry on every OS: folders copied from a Mac or from Linux keep such
/// names. Windows also marks its own folders (`$RECYCLE.BIN` with deleted files in it,
/// `System Volume Information`) with the system attribute; they matter once a whole drive is added.
/// The hidden attribute alone does not skip: it is easy to set on one's own music by accident.
fn is_hidden(entry: &fs::DirEntry) -> bool {
    if entry.file_name().as_encoded_bytes().first() == Some(&b'.') {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
        // On Windows the entry already carries its attributes; this reads nothing from disk.
        if let Ok(md) = entry.metadata() {
            return md.file_attributes() & FILE_ATTRIBUTE_SYSTEM != 0;
        }
    }
    false
}

/// Whether Windows file attributes say the file's contents are not on this disk: a OneDrive
/// (or other cloud folder) entry that is "online-only". Reading such a file makes Windows
/// download it, so a scan would pull a whole cloud library down; it is left out instead and
/// shows up in the scan that follows its download.
///
/// "Always keep on this device" and ordinary synced files carry none of these bits. The
/// unpinned bit is not looked at: it is a wish to free space and stays on a file that is
/// still on disk.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_cloud_only(attributes: u32) -> bool {
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x4_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    attributes
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
}

/// Whether macOS file flags say the file's contents are not on this disk: a "dataless" file of
/// iCloud Drive or another cloud folder. Reading it downloads it, as above.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn is_dataless(flags: u32) -> bool {
    // sys/stat.h
    const SF_DATALESS: u32 = 0x4000_0000;
    flags & SF_DATALESS != 0
}

/// Whether the file's contents are on this disk. Windows and macOS mark the files that are not;
/// Linux has no such mark.
fn is_on_disk(md: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        !is_cloud_only(md.file_attributes())
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        !is_dataless(md.st_flags())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = md;
        true
    }
}

fn has_audio_extension(path: &Path) -> bool {
    has_extension(path, AUDIO_EXTENSIONS)
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| extensions.iter().any(|a| a.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

/// Depth-first walk. Symlinked folders are not entered (they can loop); symlinked files are kept.
/// What could not be seen goes into `reach` (see [`crate::reach`]): a folder whose listing failed,
/// was cut short or showed nothing visible, and a file that could not be looked at or is not on
/// this disk. Nothing is read for that beyond what the walk reads anyway. Returns whether `dir`
/// itself could be listed. Once `stop` is set it returns early, and neither that nor `reach` says
/// anything then.
fn walk(
    dir: &Path,
    stop: &AtomicBool,
    reach: &mut ReachBuilder,
    sink: &mut dyn FnMut(Found),
) -> bool {
    if stop.load(Ordering::Relaxed) {
        return true;
    }
    let rd = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            eprintln!("[library] cannot read folder {}: {e}", dir.display());
            reach.away_dir(dir);
            return false;
        }
    };
    reach.walked(dir);
    let mut entries = Vec::new();
    let mut cut_short = false;
    for entry in rd {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        match entry {
            Ok(e) => entries.push(e),
            Err(_) => cut_short = true,
        }
    }
    if cut_short {
        eprintln!("[library] folder {} was not listed whole", dir.display());
        reach.away_dir(dir);
    }
    entries.retain(|e| !is_hidden(e));
    if entries.is_empty() {
        // An unmounted mount point looks like this; so does a folder emptied on purpose, and the
        // scan cannot tell them apart. What was known under it is kept; the folder itself could
        // be read (unless it was cut short, said above).
        if !cut_short {
            reach.empty_dir(dir);
        }
        return true;
    }
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if stop.load(Ordering::Relaxed) {
            return true;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            reach.away_dir(&path);
            reach.away_file(&path);
            continue;
        };
        if ft.is_dir() {
            walk(&path, stop, reach, sink);
        } else if (ft.is_file() || ft.is_symlink()) && has_audio_extension(&path) {
            let Ok(md) = fs::metadata(&path) else {
                // A link whose target is on a drive that is away, or a file the OS would not stat.
                reach.away_file(&path);
                continue;
            };
            if !md.is_file() {
                continue;
            }
            if !is_on_disk(&md) {
                // Still there, only not downloaded: not a deletion.
                reach.away_file(&path);
                continue;
            }
            sink(Found {
                size: md.len(),
                mtime_ms: mtime_ms(md.modified().ok()),
                path,
            });
        }
    }
    true
}

fn now_ms() -> i64 {
    mtime_ms(Some(SystemTime::now()))
}

fn mtime_ms(t: Option<SystemTime>) -> i64 {
    match t.map(|t| t.duration_since(UNIX_EPOCH)) {
        Some(Ok(d)) => d.as_millis() as i64,
        Some(Err(e)) => -(e.duration().as_millis() as i64),
        None => 0,
    }
}

#[cfg(test)]
mod replaced_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    pub(crate) fn temp_dir(tag: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "lj-core-test-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A folder chain under `root` whose full path is over 300 characters, past the old Windows
    /// limit of 260. Each name stays far below 255 bytes and the whole path below macOS's 1024.
    pub(crate) fn deep_dir(root: &Path) -> PathBuf {
        // std adds the `\\?\` prefix that lifts the Windows limit only to absolute paths.
        assert!(root.is_absolute(), "temp dir is not absolute: {root:?}");
        let mut d = root.to_path_buf();
        for i in 0..5 {
            d.push(format!(
                "{i}-{}",
                "long-folder-name-".repeat(3) + &"x".repeat(9)
            ));
        }
        let len = d.as_os_str().len();
        assert!(len > 300 && len < 900, "deep path is {len} bytes");
        fs::create_dir_all(&d).unwrap();
        d
    }

    struct CountingReader(AtomicUsize);
    impl TagReader for CountingReader {
        fn read(&self, path: &Path) -> Result<TagInfo> {
            self.0.fetch_add(1, Ordering::Relaxed);
            if path.to_string_lossy().contains("broken") {
                return Err(Error::Decode("bad".into()));
            }
            Ok(TagInfo {
                title: Some(format!("T {}", path.file_name().unwrap().to_string_lossy())),
                duration_ms: 1000,
                ..Default::default()
            })
        }
    }

    #[test]
    fn folders_are_added_and_removed_and_saved() {
        let root = temp_dir("folders");
        let dirs = AppDirs {
            data: root.join("data"),
            cache: root.join("cache"),
        };
        fs::create_dir_all(&dirs.data).unwrap();
        let mut lib = Library::open(&dirs);
        assert!(lib.add_folder(PathBuf::from("/m/a")).unwrap());
        assert!(lib.add_folder(PathBuf::from("/m/b")).unwrap());
        assert!(!lib.add_folder(PathBuf::from("/m/a")).unwrap());
        assert!(lib.remove_folder(Path::new("/m/a")).unwrap());
        assert!(!lib.remove_folder(Path::new("/m/a")).unwrap());
        assert_eq!(Library::open(&dirs).folders(), [PathBuf::from("/m/b")]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_torn_folder_list_is_kept_aside_not_written_over() {
        let root = temp_dir("folders-torn");
        let dirs = AppDirs {
            data: root.join("data"),
            cache: root.join("cache"),
        };
        fs::create_dir_all(&dirs.data).unwrap();
        let file = dirs.data.join(FOLDERS_FILE);
        fs::write(&file, b"{\"version\":1,\"folders\":[\"/m/a\"").unwrap();
        let mut lib = Library::open(&dirs);
        assert!(lib.folders().is_empty());
        assert!(lib.add_folder(PathBuf::from("/m/b")).unwrap());
        assert_eq!(
            fs::read(dirs.data.join("folders.json.bad")).unwrap(),
            b"{\"version\":1,\"folders\":[\"/m/a\""
        );
        assert_eq!(Library::open(&dirs).folders(), [PathBuf::from("/m/b")]);
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_list_that_cannot_be_kept_aside_is_not_saved_over() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("folders-stuck");
        let dirs = AppDirs {
            data: root.join("data"),
            cache: root.join("cache"),
        };
        fs::create_dir_all(&dirs.data).unwrap();
        let file = dirs.data.join(FOLDERS_FILE);
        fs::write(&file, b"torn").unwrap();
        // A folder that takes no rename: the file cannot be moved aside.
        fs::set_permissions(&dirs.data, fs::Permissions::from_mode(0o555)).unwrap();
        let mut lib = Library::open(&dirs);
        assert!(lib.add_folder(PathBuf::from("/m/b")).is_err());
        assert!(lib.folders().is_empty());
        fs::set_permissions(&dirs.data, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"torn");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn matroska_extensions_are_audio() {
        for name in ["a.mka", "b.MKV", "c.webm", "d.flac"] {
            assert!(has_audio_extension(Path::new(name)), "{name}");
        }
        for name in ["e.mk3d", "f.txt", "webm"] {
            assert!(!has_audio_extension(Path::new(name)), "{name}");
        }
    }

    /// AIFF files are scanned, as the phone scans them and the app decodes them.
    #[test]
    fn aiff_extensions_are_audio() {
        for name in ["a.aif", "b.AIFF", "c.aiff", "d.aifc"] {
            assert!(has_audio_extension(Path::new(name)), "{name}");
        }
        assert!(!has_audio_extension(Path::new("e.aiffx")));
    }

    #[test]
    fn scan_finds_audio_skips_hidden_and_uses_cache() {
        let root = temp_dir("scan");
        let music = root.join("music");
        fs::create_dir_all(music.join("sub")).unwrap();
        fs::create_dir_all(music.join(".hidden")).unwrap();
        for name in [
            "a.mp3",
            "sub/b.FLAC",
            "c.txt",
            ".d.mp3",
            ".hidden/e.ogg",
            "broken.ogg",
        ] {
            fs::write(music.join(name), b"x").unwrap();
        }
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));
        let r1 = scan(std::slice::from_ref(&music), &cache, &reader, &mut |_| {});
        let names: Vec<_> = r1.tracks.iter().map(|t| t.title.clone()).collect();
        assert_eq!(names, vec!["T a.mp3", "broken", "T b.FLAC"]);
        assert_eq!(r1.stats.tags_read, 3);
        assert_eq!(r1.stats.failed, 1);

        let r2 = scan(
            &[music.clone(), music.join("sub")],
            &cache,
            &reader,
            &mut |_| {},
        );
        assert_eq!(r2.stats.files, 3, "nested folder must not duplicate");
        assert_eq!(r2.stats.tags_read, 0);
        assert_eq!(r2.stats.from_cache, 3);
        assert_eq!(reader.0.load(Ordering::Relaxed), 3);

        // A changed file is read again.
        fs::write(music.join("a.mp3"), b"longer").unwrap();
        let r3 = scan(&[music], &cache, &reader, &mut |_| {});
        assert_eq!(r3.stats.tags_read, 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scan_finds_a_file_deeper_than_260_characters() {
        let root = temp_dir("deep");
        let music = root.join("music");
        let deep = deep_dir(&music);
        let song = deep.join("song.mp3");
        fs::write(&song, b"x").unwrap();
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));

        let r1 = scan(std::slice::from_ref(&music), &cache, &reader, &mut |_| {});
        assert_eq!(r1.tracks.len(), 1);
        assert_eq!(r1.tracks[0].path, song);
        assert_eq!(r1.tracks[0].title, "T song.mp3");
        assert_eq!(r1.stats.tags_read, 1);

        let r2 = scan(std::slice::from_ref(&music), &cache, &reader, &mut |_| {});
        assert_eq!(r2.tracks.len(), 1);
        assert_eq!(r2.tracks[0].path, song);
        assert_eq!(r2.stats.from_cache, 1);
        assert_eq!(r2.stats.tags_read, 0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cloud_only_files_are_told_by_their_attributes() {
        const ARCHIVE: u32 = 0x20;
        const REPARSE_POINT: u32 = 0x400;
        const SPARSE: u32 = 0x200;
        const PINNED: u32 = 0x8_0000;
        const UNPINNED: u32 = 0x10_0000;
        // An ordinary file, and a synced OneDrive file whose contents are on disk.
        assert!(!is_cloud_only(ARCHIVE));
        assert!(!is_cloud_only(ARCHIVE | REPARSE_POINT));
        // "Always keep on this device".
        assert!(!is_cloud_only(ARCHIVE | REPARSE_POINT | PINNED));
        // "Free up space" was asked for but the contents are still here.
        assert!(!is_cloud_only(ARCHIVE | REPARSE_POINT | UNPINNED));
        // Online-only, as OneDrive marks it today.
        assert!(is_cloud_only(
            ARCHIVE | REPARSE_POINT | SPARSE | UNPINNED | 0x40_0000
        ));
        // The other two marks: recall on open, and the older offline bit.
        assert!(is_cloud_only(ARCHIVE | 0x4_0000));
        assert!(is_cloud_only(ARCHIVE | 0x1000));
    }

    #[test]
    fn dataless_files_are_told_by_their_flags() {
        const UF_COMPRESSED: u32 = 0x20;
        const UF_TRACKED: u32 = 0x40;
        const UF_HIDDEN: u32 = 0x8000;
        const SF_ARCHIVED: u32 = 0x1_0000;
        assert!(!is_dataless(0));
        // Marks of files that are here.
        assert!(!is_dataless(
            UF_COMPRESSED | UF_TRACKED | UF_HIDDEN | SF_ARCHIVED
        ));
        assert!(is_dataless(0x4000_0000));
        assert!(is_dataless(0x4000_0000 | UF_COMPRESSED | UF_TRACKED));
    }

    /// A file just written is here, whatever the system.
    #[test]
    fn a_file_just_written_is_on_disk() {
        let root = temp_dir("on-disk");
        let song = root.join("a.mp3");
        fs::write(&song, b"x").unwrap();
        assert!(is_on_disk(&fs::metadata(&song).unwrap()));
        let _ = fs::remove_dir_all(root);
    }

    fn id(path: &Path) -> String {
        track_key(path).0
    }

    fn scan_of(folders: &[PathBuf], cache: &Path, reader: &dyn TagReader) -> ScanResult {
        scan(folders, cache, reader, &mut |_| {})
    }

    /// A cache written before `original_year`: each file is read once more, and what was known
    /// of one that cannot be read just then (or is away) is kept.
    #[test]
    fn a_cache_without_original_years_is_read_again_once() {
        let root = temp_dir("older-cache");
        let music = root.join("music");
        fs::create_dir_all(&music).unwrap();
        fs::write(music.join("a.mp3"), b"x").unwrap();
        fs::write(music.join("b.mp3"), b"x").unwrap();
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));
        let folders = std::slice::from_ref(&music);
        scan_of(folders, &cache, &reader);
        let file = cache.join(CACHE_FILE);
        let text = fs::read_to_string(&file).unwrap();
        let older = text.replace(",\"original_read\":true", "");
        assert_ne!(older, text);
        fs::write(&file, &older).unwrap();

        struct Busy;
        impl TagReader for Busy {
            fn read(&self, _: &Path) -> Result<TagInfo> {
                Err(Error::Decode("busy".into()))
            }
        }
        let r = scan(folders, &cache, &Busy, &mut |_| {});
        assert_eq!((r.tracks[0].title.as_str(), r.stats.failed), ("T a.mp3", 0));
        assert_eq!(scan_of(folders, &cache, &reader).stats.tags_read, 2);
        assert_eq!(scan_of(folders, &cache, &reader).stats.tags_read, 0);
        let _ = fs::remove_dir_all(root);
    }

    /// A cache written when lengths could be wrong, credits were not kept and garbled text stood
    /// as it was: every file is read once more, and what was known stays until it is.
    #[test]
    fn files_an_earlier_version_read_are_read_again_once() {
        let root = temp_dir("guessed-lengths");
        let music = root.join("music");
        fs::create_dir_all(&music).unwrap();
        for name in ["a.mp3", "b.flac", "c.m4a"] {
            fs::write(music.join(name), b"x").unwrap();
        }
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));
        let folders = std::slice::from_ref(&music);
        scan_of(folders, &cache, &reader);
        assert_eq!(scan_of(folders, &cache, &reader).stats.tags_read, 0);
        let file = cache.join(CACHE_FILE);
        let text = fs::read_to_string(&file).unwrap();
        let older = text.replace(",\"read_anew\":true", "");
        assert_ne!(older, text);
        fs::write(&file, &older).unwrap();
        assert_eq!(scan_of(folders, &cache, &reader).stats.tags_read, 3);
        assert_eq!(scan_of(folders, &cache, &reader).stats.tags_read, 0);
        let _ = fs::remove_dir_all(root);
    }

    /// A cache with genres as numbers: those files are read once more, and the others are not.
    #[test]
    fn files_with_numbered_genres_are_read_again_once() {
        struct Genres(AtomicUsize);
        impl TagReader for Genres {
            fn read(&self, path: &Path) -> Result<TagInfo> {
                self.0.fetch_add(1, Ordering::Relaxed);
                let numbered = path.ends_with("numbered.mp3");
                Ok(TagInfo {
                    title: Some("Song".to_string()),
                    genre: Some(if numbered { "(17)" } else { "Rock" }.to_string()),
                    ..Default::default()
                })
            }
        }
        let root = temp_dir("numbered-genres");
        let music = root.join("music");
        fs::create_dir_all(&music).unwrap();
        for name in ["numbered.mp3", "named.mp3"] {
            fs::write(music.join(name), b"x").unwrap();
        }
        let cache = root.join("cache");
        let reader = Genres(AtomicUsize::new(0));
        let folders = std::slice::from_ref(&music);
        scan_of(folders, &cache, &reader);
        let file = cache.join(CACHE_FILE);
        let text = fs::read_to_string(&file).unwrap();
        let older = text.replace(",\"genres_named\":true", "");
        assert_ne!(older, text);
        fs::write(&file, &older).unwrap();
        assert_eq!(scan_of(folders, &cache, &reader).stats.tags_read, 1);
        assert_eq!(scan_of(folders, &cache, &reader).stats.tags_read, 0);
        let _ = fs::remove_dir_all(root);
    }

    /// A cache written when the tags inside WAV and AIFF files were not read, nor an MP3 file's
    /// user texts: only the files that may hold more are read once more.
    #[test]
    fn files_whose_tags_were_passed_over_are_read_again_once() {
        struct Tags(AtomicUsize);
        impl TagReader for Tags {
            fn read(&self, path: &Path) -> Result<TagInfo> {
                self.0.fetch_add(1, Ordering::Relaxed);
                let name = path.file_name().unwrap().to_string_lossy();
                Ok(TagInfo {
                    title: Some("Song".to_string()),
                    album_artist: (!name.contains("lone")).then(|| "Band".to_string()),
                    genre: (!name.contains("plain")).then(|| "Rock".to_string()),
                    ..Default::default()
                })
            }
        }
        let root = temp_dir("passed-over");
        let music = root.join("music");
        fs::create_dir_all(&music).unwrap();
        for name in [
            "a.wav",
            "b.AIF",
            "c.aiff",
            "d.aifc",
            "full.mp3",
            "lone.mp3",
            "plain.MP3",
            "lone.flac",
        ] {
            fs::write(music.join(name), b"x").unwrap();
        }
        let cache = root.join("cache");
        let reader = Tags(AtomicUsize::new(0));
        let folders = std::slice::from_ref(&music);
        let read = || scan_of(folders, &cache, &reader).stats.tags_read;
        assert_eq!((read(), read()), (8, 0));
        let file = cache.join(CACHE_FILE);
        for (flag, files) in [("riff_read", 4), ("user_texts_read", 2)] {
            let text = fs::read_to_string(&file).unwrap();
            let older = text.replace(&format!(",\"{flag}\":true"), "");
            assert_ne!(older, text);
            fs::write(&file, &older).unwrap();
            assert_eq!((read(), read()), (files, 0), "{flag}");
        }
        let _ = fs::remove_dir_all(root);
    }

    /// A cache written when a file whose tags the editor leaves alone came out with none: those
    /// files are read once more, and the others are not.
    #[test]
    fn files_that_came_out_without_tags_are_read_again_once() {
        struct Titles(AtomicUsize);
        impl TagReader for Titles {
            fn read(&self, path: &Path) -> Result<TagInfo> {
                self.0.fetch_add(1, Ordering::Relaxed);
                let untagged = path.to_string_lossy().contains("untagged");
                Ok(TagInfo {
                    title: (!untagged).then(|| "Song".to_string()),
                    ..Default::default()
                })
            }
        }
        let root = temp_dir("without-tags");
        let music = root.join("music");
        fs::create_dir_all(&music).unwrap();
        for name in ["a.mp3", "b.mp3", "untagged.mp3"] {
            fs::write(music.join(name), b"x").unwrap();
        }
        let cache = root.join("cache");
        let reader = Titles(AtomicUsize::new(0));
        let folders = std::slice::from_ref(&music);
        let read = || scan(folders, &cache, &reader, &mut |_| {}).stats.tags_read;
        assert_eq!((read(), read()), (3, 0));
        let file = cache.join(CACHE_FILE);
        let text = fs::read_to_string(&file).unwrap();
        let older = text.replace(",\"refused_read\":true", "");
        assert_ne!(older, text);
        fs::write(&file, &older).unwrap();
        assert_eq!((read(), read()), (1, 0));
        let _ = fs::remove_dir_all(root);
    }

    /// A length measured anew that differs by a hair stays as it was: a sound vector is known by
    /// the exact length. One that was wrong or unknown is put right.
    #[test]
    fn a_length_read_again_moves_only_when_it_was_wrong() {
        struct Says(u64);
        impl TagReader for Says {
            fn read(&self, _: &Path) -> Result<TagInfo> {
                Ok(TagInfo {
                    duration_ms: self.0,
                    ..Default::default()
                })
            }
        }
        let root = temp_dir("lengths-by-a-hair");
        let music = root.join("music");
        fs::create_dir_all(&music).unwrap();
        let song = music.join("a.mp3");
        let folders = std::slice::from_ref(&music);
        for (n, (old, new, want)) in [
            (180_008, 180_000, 180_008),
            (180_000, 181_000, 180_000),
            (181_001, 180_000, 180_000),
            (0, 700, 700),
        ]
        .into_iter()
        .enumerate()
        {
            fs::write(&song, b"x").unwrap();
            let cache = root.join(format!("cache{n}"));
            let read = |ms| {
                let r = scan(folders, &cache, &Says(ms), &mut |_| {});
                (r.tracks[0].duration_ms, r.stats.tags_read)
            };
            assert_eq!(read(old), (old, 1));
            let file = cache.join(CACHE_FILE);
            let text = fs::read_to_string(&file).unwrap();
            fs::write(&file, text.replace(",\"read_anew\":true", "")).unwrap();
            assert_eq!(read(new), (want, 1), "{old} then {new}");
            // Settled: not read again, and kept.
            assert_eq!(read(new), (want, 0));
            // Another file: its own length.
            fs::write(&song, b"xy").unwrap();
            assert_eq!(read(new), (new, 1));
        }
        let _ = fs::remove_dir_all(root);
    }

    /// A drive that is not mounted leaves its mount point as an empty folder: nothing in it is
    /// taken as deleted, its tags stay cached, and the folder is named as emptied (it can be
    /// read; it shows nothing), not as away.
    #[test]
    fn an_empty_mount_point_vouches_for_nothing_under_it() {
        let root = temp_dir("reach-mount");
        let mnt = root.join("mnt");
        fs::create_dir_all(mnt.join("album")).unwrap();
        let song = mnt.join("album/a.mp3");
        fs::write(&song, b"x").unwrap();
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));
        let r1 = scan_of(std::slice::from_ref(&mnt), &cache, &reader);
        assert_eq!(r1.tracks.len(), 1);
        assert!(r1.reach.away_folders().is_empty());
        let written = fs::metadata(&song).unwrap().modified().unwrap();

        // Unmounted: the mount point is there, empty.
        fs::remove_dir_all(mnt.join("album")).unwrap();
        let r2 = scan_of(std::slice::from_ref(&mnt), &cache, &reader);
        assert!(r2.tracks.is_empty());
        assert!(!r2.reach.vouches_gone(&id(&song)));
        assert!(r2.reach.away_folders().is_empty());
        assert_eq!(r2.reach.emptied_folders(), std::slice::from_ref(&mnt));

        // Mounted again: the tags come from the cache, not read again.
        fs::create_dir_all(mnt.join("album")).unwrap();
        fs::write(&song, b"x").unwrap();
        let f = fs::File::options().write(true).open(&song).unwrap();
        f.set_modified(written).unwrap();
        drop(f);
        let r3 = scan_of(std::slice::from_ref(&mnt), &cache, &reader);
        assert_eq!(r3.tracks.len(), 1);
        assert_eq!(r3.stats.tags_read, 0);
        assert!(r3.reach.away_folders().is_empty());
        assert!(r3.reach.emptied_folders().is_empty());
        let _ = fs::remove_dir_all(root);
    }

    /// A share or a second drive mounted inside a readable folder: the subfolder empty.
    #[test]
    fn an_empty_subfolder_keeps_what_was_known_in_it() {
        let root = temp_dir("reach-sub");
        let music = root.join("music");
        fs::create_dir_all(music.join("share/x")).unwrap();
        fs::write(music.join("a.mp3"), b"x").unwrap();
        let away = music.join("share/x/b.mp3");
        fs::write(&away, b"x").unwrap();
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));
        scan_of(std::slice::from_ref(&music), &cache, &reader);
        fs::remove_dir_all(music.join("share/x")).unwrap();
        let r = scan_of(std::slice::from_ref(&music), &cache, &reader);
        assert_eq!(r.tracks.len(), 1);
        assert!(!r.reach.vouches_gone(&id(&away)));
        assert!(r.reach.away_folders().is_empty());
        assert_eq!(r.reach.emptied_folders(), std::slice::from_ref(&music));
        let _ = fs::remove_dir_all(root);
    }

    /// A folder emptied on purpose (what the system leaves beside files, such as `.DS_Store`,
    /// does not count): its songs are kept, and it is named as emptied, not as unreadable.
    #[test]
    fn an_emptied_folder_is_named_emptied_not_away() {
        let root = temp_dir("reach-emptied");
        let music = root.join("music");
        let other = root.join("other");
        fs::create_dir_all(music.join("album")).unwrap();
        fs::create_dir_all(&other).unwrap();
        let song = music.join("album/a.mp3");
        fs::write(&song, b"x").unwrap();
        fs::write(music.join("b.mp3"), b"x").unwrap();
        fs::write(other.join("c.mp3"), b"x").unwrap();
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));
        let folders = [music.clone(), other.clone()];
        assert_eq!(scan_of(&folders, &cache, &reader).tracks.len(), 3);
        fs::remove_dir_all(music.join("album")).unwrap();
        fs::remove_file(music.join("b.mp3")).unwrap();
        fs::write(music.join(".DS_Store"), b"x").unwrap();
        let r = scan_of(&folders, &cache, &reader);
        assert_eq!(r.tracks.len(), 1);
        assert!(!r.reach.vouches_gone(&id(&song)));
        assert!(!r.reach.vouches_gone(&id(&music.join("b.mp3"))));
        assert!(r.reach.away_folders().is_empty());
        assert_eq!(r.reach.emptied_folders(), std::slice::from_ref(&music));
        // Music in it again: nothing is said of it any more.
        fs::write(music.join("b.mp3"), b"x").unwrap();
        let r = scan_of(&folders, &cache, &reader);
        assert!(r.reach.emptied_folders().is_empty() && r.reach.away_folders().is_empty());
        let _ = fs::remove_dir_all(root);
    }

    /// A folder with an emptied folder in it and one that cannot be read is away: something of
    /// it could not be read, whatever order its kept tracks come in.
    #[cfg(unix)]
    #[test]
    fn a_folder_partly_emptied_and_partly_unreadable_is_away() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("reach-both");
        let music = root.join("music");
        let locked = music.join("b-locked");
        fs::create_dir_all(music.join("a-emptied/x")).unwrap();
        fs::create_dir_all(music.join("c-emptied/x")).unwrap();
        fs::create_dir_all(&locked).unwrap();
        for song in [
            "a-emptied/x/1.mp3",
            "b-locked/2.mp3",
            "c-emptied/x/3.mp3",
            "4.mp3",
        ] {
            fs::write(music.join(song), b"x").unwrap();
        }
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));
        scan_of(std::slice::from_ref(&music), &cache, &reader);
        fs::remove_dir_all(music.join("a-emptied/x")).unwrap();
        fs::remove_dir_all(music.join("c-emptied/x")).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let r = scan_of(std::slice::from_ref(&music), &cache, &reader);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        // Run as root the folder still reads: nothing to check then.
        if r.tracks.len() == 1 {
            assert_eq!(r.reach.away_folders(), std::slice::from_ref(&music));
            assert!(r.reach.emptied_folders().is_empty());
        }
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_subfolder_keeps_what_was_known_in_it() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_dir("reach-locked");
        let music = root.join("music");
        let locked = music.join("locked");
        fs::create_dir_all(&locked).unwrap();
        fs::write(music.join("a.mp3"), b"x").unwrap();
        let song = locked.join("b.mp3");
        fs::write(&song, b"x").unwrap();
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));
        assert_eq!(
            scan_of(std::slice::from_ref(&music), &cache, &reader)
                .tracks
                .len(),
            2
        );
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let r = scan_of(std::slice::from_ref(&music), &cache, &reader);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        // Run as root the folder still reads: nothing to check then.
        if r.tracks.len() == 1 {
            assert!(!r.reach.vouches_gone(&id(&song)));
            assert!(r.reach.vouches_gone(&id(&music.join("gone.mp3"))));
            assert_eq!(r.reach.away_folders(), std::slice::from_ref(&music));
            assert!(r.reach.emptied_folders().is_empty());
        }
        let _ = fs::remove_dir_all(root);
    }

    /// The reach is what the walk saw: a drive back by the time anyone asks changes nothing.
    #[test]
    fn a_folder_back_after_the_scan_does_not_turn_away_into_gone() {
        let root = temp_dir("reach-back");
        let drive = root.join("drive");
        fs::create_dir_all(&drive).unwrap();
        let song = drive.join("a.mp3");
        fs::write(&song, b"x").unwrap();
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));
        scan_of(std::slice::from_ref(&drive), &cache, &reader);
        fs::remove_dir_all(&drive).unwrap();
        let r = scan_of(std::slice::from_ref(&drive), &cache, &reader);
        // Gone with the drive: its listing fails, so it is away, not emptied.
        assert_eq!(r.reach.away_folders(), std::slice::from_ref(&drive));
        assert!(r.reach.emptied_folders().is_empty());
        // Back again before the library is rebuilt from the scan.
        fs::create_dir_all(&drive).unwrap();
        fs::write(&song, b"x").unwrap();
        assert!(!r.reach.vouches_gone(&id(&song)));
        let _ = fs::remove_dir_all(root);
    }

    /// The folder list lost (or every folder removed) and one folder added: tracks of the old
    /// folders are outside every walked folder and are kept, tags and all.
    #[test]
    fn tracks_outside_the_folders_walked_are_not_gone() {
        let root = temp_dir("reach-outside");
        let old = root.join("old");
        let new = root.join("new");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        let song = old.join("a.mp3");
        fs::write(&song, b"x").unwrap();
        fs::write(new.join("c.mp3"), b"x").unwrap();
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));
        scan_of(std::slice::from_ref(&old), &cache, &reader);
        let r = scan_of(std::slice::from_ref(&new), &cache, &reader);
        assert_eq!(r.tracks.len(), 1);
        assert!(!r.reach.vouches_gone(&id(&song)));
        // Nothing is away in the folder walked: no notice for a folder no longer listed.
        assert!(r.reach.away_folders().is_empty());
        // Listed again: from the cache.
        let before = reader.0.load(Ordering::Relaxed);
        let r = scan_of(&[old.clone(), new.clone()], &cache, &reader);
        assert_eq!(r.tracks.len(), 2);
        assert_eq!(reader.0.load(Ordering::Relaxed), before);
        let _ = fs::remove_dir_all(root);
    }

    /// A file deleted beside files still there, and a folder deleted beside folders still
    /// there, are gone: their cache entries go too.
    #[test]
    fn a_deleted_file_among_present_siblings_is_gone() {
        let root = temp_dir("reach-deleted");
        let music = root.join("music");
        fs::create_dir_all(music.join("album")).unwrap();
        fs::create_dir_all(music.join("other")).unwrap();
        let deleted = music.join("album/a.mp3");
        fs::write(&deleted, b"x").unwrap();
        fs::write(music.join("album/b.mp3"), b"x").unwrap();
        let in_folder = music.join("other/c.mp3");
        fs::write(&in_folder, b"x").unwrap();
        fs::write(music.join("d.mp3"), b"x").unwrap();
        let cache = root.join("cache");
        let reader = CountingReader(AtomicUsize::new(0));
        scan_of(std::slice::from_ref(&music), &cache, &reader);
        fs::remove_file(&deleted).unwrap();
        fs::remove_dir_all(music.join("other")).unwrap();
        let r = scan_of(std::slice::from_ref(&music), &cache, &reader);
        assert_eq!(r.tracks.len(), 2);
        assert!(r.reach.vouches_gone(&id(&deleted)));
        assert!(r.reach.vouches_gone(&id(&in_folder)));
        assert!(r.reach.away_folders().is_empty());
        // Their cache entries went: back, they are read again.
        fs::write(&deleted, b"x").unwrap();
        let before = reader.0.load(Ordering::Relaxed);
        scan_of(std::slice::from_ref(&music), &cache, &reader);
        assert_eq!(reader.0.load(Ordering::Relaxed), before + 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_reach_travels_as_json_and_the_extremes_hold() {
        let root = temp_dir("reach-json");
        let music = root.join("music");
        fs::create_dir_all(music.join("empty")).unwrap();
        fs::write(music.join("a.mp3"), b"x").unwrap();
        let reader = CountingReader(AtomicUsize::new(0));
        let r = scan_of(std::slice::from_ref(&music), &root.join("cache"), &reader);
        let back: ScanReach =
            serde_json::from_str(&serde_json::to_string(&r.reach).unwrap()).unwrap();
        let under_empty = id(&music.join("empty/x.mp3"));
        let beside = id(&music.join("gone.mp3"));
        assert!(!back.vouches_gone(&under_empty));
        assert!(back.vouches_gone(&beside));
        assert!(ScanReach::everywhere().vouches_gone(&under_empty));
        assert!(!ScanReach::nowhere().vouches_gone(&beside));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn folders_persist() {
        let root = temp_dir("folders");
        let dirs = AppDirs {
            data: root.join("d"),
            cache: root.join("c"),
        };
        let mut lib = Library::open(&dirs);
        assert!(lib.add_folder(PathBuf::from("/m/Кино")).unwrap());
        assert!(!lib.add_folder(PathBuf::from("/m/Кино")).unwrap());
        let lib2 = Library::open(&dirs);
        assert_eq!(lib2.folders(), &[PathBuf::from("/m/Кино")]);
        let _ = fs::remove_dir_all(root);
    }

    /// Answers with what `now` holds, counting the reads.
    struct Moody {
        now: Mutex<std::result::Result<TagInfo, bool>>,
        reads: AtomicUsize,
    }
    impl TagReader for Moody {
        fn read(&self, _: &Path) -> Result<TagInfo> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            match &*self.now.lock().unwrap() {
                Ok(t) => Ok(t.clone()),
                Err(true) => Err(Error::Io(std::io::Error::other("the share is away"))),
                Err(false) => Err(Error::Decode("damaged".into())),
            }
        }
    }

    /// A file that could not be read once is read again by the next scan; one that was read and
    /// is damaged is not, until it changes.
    #[test]
    fn a_failed_tag_read_is_tried_again_and_damaged_tags_are_not() {
        let root = temp_dir("read-again");
        let music = root.join("music");
        fs::create_dir_all(&music).unwrap();
        let song = music.join("a.mp3");
        fs::write(&song, b"x").unwrap();
        let cache = root.join("cache");
        let good = TagInfo {
            title: Some("Good".into()),
            duration_ms: 1000,
            ..Default::default()
        };
        let reader = Moody {
            now: Mutex::new(Err(true)),
            reads: AtomicUsize::new(0),
        };
        let scan = |now: std::result::Result<TagInfo, bool>| {
            *reader.now.lock().unwrap() = now;
            let before = reader.reads.load(Ordering::Relaxed);
            let r = super::scan(std::slice::from_ref(&music), &cache, &reader, &mut |_| {});
            (
                r.tracks[0].title.clone(),
                r.stats.failed,
                reader.reads.load(Ordering::Relaxed) - before,
            )
        };
        assert_eq!(scan(Err(true)), ("a".into(), 1, 1));
        assert_eq!(
            scan(Ok(good.clone())),
            ("Good".into(), 0, 1),
            "not read again"
        );
        assert_eq!(scan(Err(true)), ("Good".into(), 0, 0));
        // Changed, and not readable just then: what was known of it stays until it reads.
        fs::write(&song, b"xy").unwrap();
        assert_eq!(scan(Err(true)), ("Good".into(), 1, 1));
        assert_eq!(scan(Err(true)), ("Good".into(), 1, 1));
        let new = TagInfo {
            title: Some("New".into()),
            ..good
        };
        assert_eq!(scan(Ok(new)), ("New".into(), 0, 1));
        // Damaged: read once for as long as it stays the same.
        fs::write(&song, b"xyz").unwrap();
        assert_eq!(scan(Err(false)), ("a".into(), 1, 1));
        assert_eq!(scan(Err(false)), ("a".into(), 0, 0));
        // An earlier version kept no reason: read once more.
        let file = cache.join(CACHE_FILE);
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, text.replace(",\"damaged\":true", "")).unwrap();
        assert_eq!(scan(Err(false)).2, 1);
        assert_eq!(scan(Err(false)).2, 0);
        let _ = fs::remove_dir_all(root);
    }

    /// A file that never reads is tried at every scan, but the cache is not written for it.
    #[test]
    fn a_file_that_stays_unreadable_does_not_rewrite_the_cache() {
        let root = temp_dir("read-again-still");
        let music = root.join("music");
        fs::create_dir_all(&music).unwrap();
        fs::write(music.join("a.mp3"), b"x").unwrap();
        let cache = root.join("cache");
        let reader = Moody {
            now: Mutex::new(Err(true)),
            reads: AtomicUsize::new(0),
        };
        let scan = || super::scan(std::slice::from_ref(&music), &cache, &reader, &mut |_| {});
        scan();
        let file = cache.join(CACHE_FILE);
        let long_ago = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1000);
        let f = fs::File::options().write(true).open(&file).unwrap();
        f.set_modified(long_ago).unwrap();
        drop(f);
        scan();
        assert_eq!(reader.reads.load(Ordering::Relaxed), 2);
        assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), long_ago);
        let _ = fs::remove_dir_all(root);
    }
}
