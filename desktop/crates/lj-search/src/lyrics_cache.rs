// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The lyrics index kept for the life of the process and in a private file
//! (`LyricsSearchCache`, LyricsSearch.kt:22-244): reopening search neither reopens files nor
//! normalizes known lyrics again.
//!
//! A song is read again when its identity changes (its file, its revision), when the lyrics
//! reader changes ([`LYRICS_READER_VERSION`]), when anything beyond the file that can supply lyrics
//! changes (`sources_revision`), or when its sidecar `.lrc` fingerprint changes. Missing lyrics are
//! cached; failed reads are retried next time. The work is synchronous: run [`LyricsSearchCache::load`]
//! on a background thread; it publishes snapshots as it goes and stops between files when
//! cancelled, keeping what it read.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::base64;
use crate::lyrics::LyricSearchDocument;
use crate::rank::Cancelled;

/// Where the index is kept (a rebuildable, private cache; written whole each time).
pub trait LyricsSearchStorage {
    /// The whole payload, `None` when there is none yet.
    fn read(&mut self) -> io::Result<Option<String>>;
    /// Replaces the payload. An error of kind [`io::ErrorKind::OutOfMemory`] stops this process
    /// from writing again (the phone's `Error` branch); any other is retried at the next save.
    fn write(&mut self, payload: &str) -> io::Result<()>;
}

/// A file written through a temporary beside it and a rename.
pub struct FileLyricsStorage {
    path: PathBuf,
}

impl FileLyricsStorage {
    /// The index at `path`.
    pub fn new(path: PathBuf) -> FileLyricsStorage {
        FileLyricsStorage { path }
    }
}

impl LyricsSearchStorage for FileLyricsStorage {
    fn read(&mut self) -> io::Result<Option<String>> {
        match std::fs::read(&self.path) {
            Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn write(&mut self, payload: &str) -> io::Result<()> {
        let mut temporary = self.path.clone().into_os_string();
        temporary.push(".tmp");
        let temporary = PathBuf::from(temporary);
        std::fs::write(&temporary, payload)?;
        std::fs::rename(&temporary, &self.path)
    }
}

/// A song as the index knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricsTrack {
    /// The track's id.
    pub id: String,
    /// The file's identity ([`lyrics_identity`]).
    pub identity: String,
}

/// The file's identity as the phone writes it: its path (`ContainerPaths.relative(audioUri)`, the
/// desktop's library path), then its source revision, or `size:duration` without one.
pub fn lyrics_identity(
    path: Option<&str>,
    source_revision: Option<&str>,
    size_bytes: Option<i64>,
    duration_ms: Option<i64>,
) -> String {
    let revision = match source_revision {
        Some(r) => r.to_owned(),
        None => format!(
            "{}:{}",
            size_bytes.map(|v| v.to_string()).unwrap_or_default(),
            duration_ms.map(|v| v.to_string()).unwrap_or_default()
        ),
    };
    format!("{}\u{0}{revision}", path.unwrap_or(""))
}

/// Bumped when reading a file's own lyrics changes what it finds, so every entry cached by the
/// older reader is read again once (`LYRICS_READER_VERSION`).
pub const LYRICS_READER_VERSION: &str = "read2";
/// The same for Ogg files, whose lyrics after a large cover were once not found.
const OGG_READER_VERSION: &str = "read3";

/// How long a sidecar check of the whole library stays fresh in this process
/// (`SIDECAR_RECHECK`).
pub const SIDECAR_RECHECK: Duration = Duration::from_secs(5 * 60);

/// Songs read between two published snapshots.
const PUBLISH_EVERY: usize = 64;
/// See [`LyricsSearchCache::worth_saving`].
const SAVE_MIN_READS: usize = 256;
const SAVE_INTERVAL: Duration = Duration::from_secs(60);

/// Why a song's lyrics were not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    /// The load is cancelled: stop, keeping what was read.
    Cancelled,
    /// This song could not be read now: try again at the next load.
    Failed,
}

/// The lyrics of each library track, by id, as one load sees them.
pub type LyricsSnapshot = HashMap<String, Arc<LyricSearchDocument>>;

/// Reads a song's lyrics text (embedded or sidecar): `None` when it has none.
pub type ReadLyrics<'a> = dyn FnMut(&LyricsTrack) -> Result<Option<String>, ReadFailure> + 'a;

/// The `.lrc` fingerprints of some songs, by id; `Err` when they cannot be taken.
pub type SidecarFingerprints<'a> =
    dyn FnMut(&[&LyricsTrack]) -> Result<HashMap<String, String>, ()> + 'a;

/// What one [`LyricsSearchCache::load`] reads with and tells.
pub struct LoadInputs<'a> {
    /// A song's lyrics text (embedded or sidecar), `None` when it has none.
    pub read_lyrics: &'a mut ReadLyrics<'a>,
    /// A change of anything beyond the files that supplies lyrics; empty when nothing does.
    pub sources_revision: &'a str,
    /// The `.lrc` fingerprints of these songs, by id (metadata only, never the audio); an error
    /// when they cannot be taken.
    pub sidecar_fingerprints: &'a mut SidecarFingerprints<'a>,
    /// True while songs are actually being read (search shows lyrics as pending only then).
    pub reading: &'a mut dyn FnMut(bool),
    /// Each snapshot of the index, the cached one first.
    pub publish: &'a mut dyn FnMut(LyricsSnapshot),
    /// True once the load should stop.
    pub cancelled: &'a dyn Fn() -> bool,
    /// Whether a song not in `songs` is gone, so that its cached lyrics go: a song only out of
    /// sight (its folder away for the library's scan) keeps them for when it is back.
    pub gone: &'a dyn Fn(&str) -> bool,
}

struct Entry {
    revision: String,
    /// The fingerprint the song's `.lrc` files had when `document` was read.
    sidecar: String,
    document: Option<Arc<LyricSearchDocument>>,
}

/// The process-wide lyrics index.
#[derive(Default)]
pub struct LyricsSearchCache {
    entries: Option<HashMap<String, Entry>>,
    dirty: bool,
    /// False once a write ran out of memory.
    unwritable: bool,
    last_sidecar_pass: Option<Instant>,
    /// Songs read since the index was last written, by this load or one cancelled before it.
    unsaved_reads: usize,
    last_write: Option<Instant>,
    /// The time now, for a test; the system's without one.
    clock: Option<Box<dyn Fn() -> Instant + Send>>,
}

impl LyricsSearchCache {
    /// An empty index; the first load reads the stored one.
    pub fn new() -> LyricsSearchCache {
        LyricsSearchCache::default()
    }

    /// [`LyricsSearchCache::new`] with another clock.
    pub fn with_clock(clock: impl Fn() -> Instant + Send + 'static) -> LyricsSearchCache {
        LyricsSearchCache {
            clock: Some(Box::new(clock)),
            ..LyricsSearchCache::default()
        }
    }

    fn now(&self) -> Instant {
        self.clock
            .as_ref()
            .map_or_else(Instant::now, |clock| clock())
    }

    /// `load(songs, storage, readLyrics, sourcesRevision, sidecarFingerprints, reading, publish)`.
    ///
    /// No songs is "the library is not here yet" as much as "there is none": nothing is pruned
    /// then. Otherwise the cached results are published at once, the sidecars are checked (at
    /// most once per [`SIDECAR_RECHECK`] for the whole library), and the songs not known are read,
    /// with a snapshot every 64 and a save when enough of them are new.
    pub fn load(
        &mut self,
        songs: &[LyricsTrack],
        storage: &mut dyn LyricsSearchStorage,
        inputs: LoadInputs<'_>,
    ) -> Result<(), Cancelled> {
        let LoadInputs {
            read_lyrics,
            sources_revision,
            sidecar_fingerprints,
            reading,
            publish,
            cancelled,
            gone,
        } = inputs;
        if songs.is_empty() {
            publish(HashMap::new());
            reading(false);
            return Ok(());
        }
        if self.entries.is_none() {
            let decoded = match storage.read() {
                Ok(payload) => decode(payload.as_deref()),
                Err(_) => HashMap::new(),
            };
            self.entries = Some(decoded);
        }
        let mut dirty = self.dirty;
        let cache = self.entries.as_mut().expect("read above");
        let before = cache.len();
        let ids: std::collections::HashSet<&str> = songs.iter().map(|s| s.id.as_str()).collect();
        cache.retain(|id, _| ids.contains(id.as_str()) || !gone(id));
        if cache.len() != before {
            dirty = true;
        }
        // Don't publish a stale lyric match while the replacement file is being read.
        for track in songs {
            let revision = lyrics_revision(track, sources_revision);
            if cache.get(&track.id).is_some_and(|e| e.revision != revision) {
                cache.remove(&track.id);
                dirty = true;
            }
        }
        let snapshot = |cache: &HashMap<String, Entry>| -> LyricsSnapshot {
            songs
                .iter()
                .filter_map(|t| {
                    cache
                        .get(&t.id)
                        .and_then(|e| e.document.clone())
                        .map(|d| (t.id.clone(), d))
                })
                .collect()
        };
        publish(snapshot(cache));
        // Songs already known to need a read keep "Loading" on through the sidecar check.
        reading(songs.iter().any(|t| !cache.contains_key(&t.id)));
        let due = self
            .last_sidecar_pass
            .is_none_or(|at| at.elapsed() >= SIDECAR_RECHECK);
        let all: Vec<&LyricsTrack> = songs.iter().collect();
        let mut sidecars = if due {
            sidecar_fingerprints(&all).ok()
        } else {
            None
        };
        if let Some(now) = &sidecars {
            self.last_sidecar_pass = Some(Instant::now());
            let mut shown = false;
            for track in songs {
                let (Some(entry), Some(print)) = (cache.get(&track.id), now.get(&track.id)) else {
                    continue;
                };
                if entry.sidecar != *print {
                    shown |= entry.document.is_some();
                    cache.remove(&track.id);
                    dirty = true;
                }
            }
            if shown {
                publish(snapshot(cache));
            }
        }
        let pending: Vec<&LyricsTrack> = songs
            .iter()
            .filter(|t| !cache.contains_key(&t.id))
            .collect();
        self.dirty = dirty;
        if pending.is_empty() {
            self.save(storage);
            return Ok(());
        }
        if !due {
            sidecars = sidecar_fingerprints(&pending).ok();
        }
        reading(true);
        if self.last_write.is_none() {
            self.last_write = Some(self.now());
        }
        let mut scanned = 0usize;
        for track in pending {
            if cancelled() {
                return Err(Cancelled);
            }
            match read_lyrics(track) {
                Ok(lyrics) => {
                    let cache = self.entries.as_mut().expect("read above");
                    cache.insert(
                        track.id.clone(),
                        Entry {
                            revision: lyrics_revision(track, sources_revision),
                            // Without a fingerprint the entry records no sidecar; a later pass
                            // that sees one reads the song once more.
                            sidecar: sidecars
                                .as_ref()
                                .and_then(|s| s.get(&track.id))
                                .cloned()
                                .unwrap_or_default(),
                            document: lyrics
                                .as_deref()
                                .and_then(LyricSearchDocument::build)
                                .map(Arc::new),
                        },
                    );
                    self.dirty = true;
                    self.unsaved_reads += 1;
                }
                Err(ReadFailure::Cancelled) => return Err(Cancelled),
                // An unreadable file must not become a cached "no lyrics".
                Err(ReadFailure::Failed) => {}
            }
            scanned += 1;
            if scanned.is_multiple_of(PUBLISH_EVERY) {
                publish(snapshot(self.entries.as_ref().expect("read above")));
                if self.worth_saving() {
                    self.save(storage);
                }
            }
        }
        publish(snapshot(self.entries.as_ref().expect("read above")));
        reading(false);
        self.save(storage);
        Ok(())
    }

    /// Whether the songs read since the last write are worth another one. Each write is the whole
    /// index anew, so one every 256 songs wrote gigabytes in the first load of a large library.
    /// The index first grows by a quarter, or a minute passes: a program that ends in between
    /// loses at most that much reading.
    fn worth_saving(&self) -> bool {
        let cached = self.entries.as_ref().map_or(0, HashMap::len);
        self.unsaved_reads >= SAVE_MIN_READS
            && (self.unsaved_reads >= cached.saturating_sub(self.unsaved_reads) / 4
                || (self.last_write)
                    .is_some_and(|at| self.now().duration_since(at) >= SAVE_INTERVAL))
    }

    fn save(&mut self, storage: &mut dyn LyricsSearchStorage) {
        if !self.dirty || self.unwritable {
            return;
        }
        // A write that fails counts too: the next one is as far away as after one that did not.
        self.unsaved_reads = 0;
        self.last_write = Some(self.now());
        let Some(cache) = &self.entries else {
            return;
        };
        match storage.write(&encode(cache)) {
            Ok(()) => self.dirty = false,
            // The payload is the whole index in one string; a heap that cannot hold it once will
            // not hold it at the next checkpoint either. Search keeps the lyrics in memory.
            Err(e) if e.kind() == io::ErrorKind::OutOfMemory => self.unwritable = true,
            // Results remain usable; a later pass retries the write.
            Err(_) => {}
        }
    }
}

/// The version of the reader of the file with this identity ([`lyrics_identity`]).
fn reader_version(identity: &str) -> &'static str {
    let path = identity.split('\u{0}').next().unwrap_or_default();
    let ogg = Path::new(path).extension().is_some_and(|extension| {
        ["ogg", "opus", "oga"]
            .iter()
            .any(|e| extension.eq_ignore_ascii_case(e))
    });
    if ogg {
        OGG_READER_VERSION
    } else {
        LYRICS_READER_VERSION
    }
}

/// The file's identity, the version of its reader, and `sources_revision` when anything beyond the
/// file can supply lyrics.
fn lyrics_revision(track: &LyricsTrack, sources_revision: &str) -> String {
    let version = reader_version(&track.identity);
    let mut r = format!("{}\u{0}{version}", track.identity);
    if !sources_revision.is_empty() {
        r.push('\u{0}');
        r.push_str(sources_revision);
    }
    r
}

fn encode(cache: &HashMap<String, Entry>) -> String {
    let mut out = String::from("lyrics-v2\n");
    for (id, entry) in cache {
        let text = entry.document.as_ref().map_or("", |d| d.text());
        out.push_str(&base64::encode(id.as_bytes()));
        out.push('\t');
        out.push_str(&base64::encode(entry.revision.as_bytes()));
        out.push('\t');
        out.push_str(&base64::encode(text.as_bytes()));
        out.push('\t');
        out.push_str(&base64::encode(entry.sidecar.as_bytes()));
        out.push('\n');
    }
    out
}

/// v1 predates sidecar fingerprints: its entries read as having seen no `.lrc`. A corrupt entry
/// is rebuilt without discarding the rest.
fn decode(payload: Option<&str>) -> HashMap<String, Entry> {
    let mut result = HashMap::new();
    let Some(payload) = payload else {
        return result;
    };
    let columns = if payload.starts_with("lyrics-v2\n") {
        4
    } else if payload.starts_with("lyrics-v1\n") {
        3
    } else {
        return result;
    };
    // `lineSequence()`: CRLF, LF or CR end a line.
    for line in payload.split(['\n', '\r']).skip(1) {
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != columns {
            continue;
        }
        let text_of = |f: &str| base64::decode(f).map(|b| String::from_utf8_lossy(&b).into_owned());
        let (Some(id), Some(revision), Some(text)) =
            (text_of(fields[0]), text_of(fields[1]), text_of(fields[2]))
        else {
            continue;
        };
        let sidecar = if columns == 4 {
            match text_of(fields[3]) {
                Some(s) => s,
                None => continue,
            }
        } else {
            String::new()
        };
        result.insert(
            id,
            Entry {
                revision,
                sidecar,
                document: LyricSearchDocument::build(&text).map(Arc::new),
            },
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lyrics cached of an Ogg file by the older reader are read again; no other file's are.
    #[test]
    fn only_ogg_files_are_read_again() {
        let revision = |path: &str| {
            let track = LyricsTrack {
                id: "a".into(),
                identity: lyrics_identity(Some(path), None, Some(10), Some(20)),
            };
            lyrics_revision(&track, "")
        };
        for path in ["m/a.ogg", "m/a.OPUS", "m/a.b.Oga"] {
            assert_eq!(revision(path), format!("{path}\u{0}10:20\u{0}read3"));
        }
        for path in ["m/a.flac", "m/a.mp3", "m.ogg/a.m4a", "m/ogg", ""] {
            assert_eq!(revision(path), format!("{path}\u{0}10:20\u{0}read2"));
        }
    }
}
