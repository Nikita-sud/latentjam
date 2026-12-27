// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `LyricsSearchTest.kt` (composeApp commonTest). The phone's `Error` thrown by a reader
//! or a store (a heap too small) is an `Err` here: a failed read, and an
//! [`io::ErrorKind::OutOfMemory`] from the store.

mod support;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io;

use lj_search::lyrics::{search_lyrics, LyricSearchDocument};
use lj_search::lyrics_cache::{
    lyrics_identity, LoadInputs, LyricsSearchCache, LyricsSearchStorage, LyricsSnapshot,
    LyricsTrack, ReadFailure,
};
use lj_search::Cancelled;
use support::*;

#[test]
fn phrase_matches_across_lines_punctuation_and_cyrillic_fold() {
    let document = LyricSearchDocument::build("Тихий свет,\nза окном — ещё не вечер").unwrap();
    assert!(document.snippet("СВЕТ за окном").is_some());
    assert!(document.snippet("za oknom eshche").is_some());
    assert!(document.snippet("окном еще не веч").is_some());
    assert!(document.snippet("окном тихий").is_none());
    assert!(document.snippet("за").is_none());
}

#[test]
fn contractions_accents_and_partial_last_words_work() {
    let document = LyricSearchDocument::build("Café lights—we can’t stop singing").unwrap();
    assert!(document.snippet("cafe lights we").is_some());
    assert!(document.snippet("cant stop sing").is_some());
    assert!(document.snippet("top sing").is_none());
}

#[test]
fn a_greek_word_is_found_by_its_beginning_in_capitals() {
    let document = LyricSearchDocument::build("όλη η μουσική του κόσμου").unwrap();
    assert!(document.snippet("ΜΟΥΣ").is_some());
    assert!(document.snippet("μους").is_some());
}

#[test]
fn a_word_keeps_its_vowel_signs() {
    let document = LyricSearchDocument::build("दिल से").unwrap();
    assert!(document.snippet("दिल").is_some());
    assert!(document.snippet("दाल").is_none());
}

#[test]
fn japanese_phrases_can_start_inside_an_unspaced_line() {
    let document = LyricSearchDocument::build("遠くの空に光が見える").unwrap();
    assert!(document.snippet("空に光").is_some());
    assert!(document.snippet("光が").is_some());
    assert!(document.snippet("月明かり").is_none());
}

#[test]
fn snippet_shows_match_deep_inside_long_text() {
    let text = "before ".repeat(200) + "a hidden silver moon " + &"after ".repeat(200);
    let document = LyricSearchDocument::build(&text).unwrap();
    let snippet = document.snippet("silver moon").unwrap();
    assert!(snippet.contains("silver moon"));
    assert!(snippet.starts_with('…'));
    assert!(snippet.ends_with('…'));
    assert!(snippet.encode_utf16().count() < 180);
}

#[test]
fn lyric_matches_beat_weak_metadata_and_cannot_duplicate_tracks() {
    let exact = track("exact", "Moon");
    let lyric = track("lyric", "Honeymoon");
    let prefix = track("prefix", "Moonlight");
    let fuzzy = track("fuzzy", "Mood");
    let result = hybrid_with(
        &[fuzzy, lyric, prefix, exact],
        "moon",
        &[],
        Options {
            lyric_matches: HashSet::from(["lyric".to_owned(), "exact".to_owned()]),
            ..Options::default()
        },
    );
    assert_eq!(result, ["exact", "prefix", "lyric", "fuzzy"]);
}

#[test]
fn lyrics_find_songs_whose_metadata_does_not_contain_query() {
    let documents = HashMap::from([(
        "one".to_owned(),
        LyricSearchDocument::build("distant silver moon").unwrap(),
    )]);
    let snippets = search_lyrics(&documents, "silver moon", &|| false).unwrap();
    let result = hybrid_with(
        &[song("one")],
        "silver moon",
        &[],
        Options {
            lyric_matches: snippets.into_keys().collect(),
            ..Options::default()
        },
    );
    assert_eq!(result, ["one"]);
}

/// `TrackDescriptor(TrackId(id), title = "Song $id", audioUri = "file:///$id.mp3", sourceRevision
/// = "1")` as search sees it.
fn song(id: &str) -> lj_search::SearchTrack {
    track(id, &format!("Song {id}"))
}

/// The same track as the lyrics index sees it.
fn lyrics_track(id: &str) -> LyricsTrack {
    lyrics_track_at(id, &format!("file:///{id}.mp3"), "1")
}

fn lyrics_track_at(id: &str, uri: &str, revision: &str) -> LyricsTrack {
    LyricsTrack {
        id: id.to_owned(),
        identity: lyrics_identity(Some(uri), Some(revision), None, None),
    }
}

#[derive(Default)]
struct MemoryStorage {
    payload: Option<String>,
    fail_write: bool,
    write_out_of_memory: bool,
    write_attempts: usize,
    read_out_of_memory: bool,
    read_attempts: usize,
    saved_entries: usize,
}

impl LyricsSearchStorage for MemoryStorage {
    fn read(&mut self) -> io::Result<Option<String>> {
        self.read_attempts += 1;
        if self.read_out_of_memory {
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        Ok(self.payload.clone())
    }

    fn write(&mut self, payload: &str) -> io::Result<()> {
        self.write_attempts += 1;
        if self.write_out_of_memory {
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        if self.fail_write {
            return Err(io::Error::other("check failed"));
        }
        self.payload = Some(payload.to_owned());
        self.saved_entries = payload.matches('\n').count() - 1;
        Ok(())
    }
}

/// `cache.load(songs, storage, reader, sourcesRevision) { publish }`.
fn load(
    cache: &mut LyricsSearchCache,
    songs: &[LyricsTrack],
    storage: &mut MemoryStorage,
    mut reader: impl FnMut(&LyricsTrack) -> Result<Option<String>, ReadFailure>,
    sources_revision: &str,
    mut publish: impl FnMut(LyricsSnapshot),
) -> Result<(), Cancelled> {
    cache.load(
        songs,
        storage,
        LoadInputs {
            read_lyrics: &mut reader,
            sources_revision,
            sidecar_fingerprints: &mut |_| Ok(HashMap::new()),
            reading: &mut |_| {},
            publish: &mut publish,
            cancelled: &|| false,
            gone: &|_| true,
        },
    )
}

fn text(s: &str) -> Result<Option<String>, ReadFailure> {
    Ok(Some(s.to_owned()))
}

fn keys(snapshot: &LyricsSnapshot) -> HashSet<String> {
    snapshot.keys().cloned().collect()
}

#[test]
fn reopening_and_restarting_reuse_positive_and_negative_cache() {
    let songs = [lyrics_track("with"), lyrics_track("without")];
    let mut storage = MemoryStorage::default();
    let reads = Cell::new(0);
    let reader = |t: &LyricsTrack| {
        reads.set(reads.get() + 1);
        if t.id == "with" {
            text("silver moon")
        } else {
            Ok(None)
        }
    };
    let mut cache = LyricsSearchCache::new();
    for _ in 0..2 {
        load(&mut cache, &songs, &mut storage, reader, "", |_| {}).unwrap();
    }
    let restored = RefCell::new(LyricsSnapshot::new());
    load(
        &mut LyricsSearchCache::new(),
        &songs,
        &mut storage,
        reader,
        "",
        |s| *restored.borrow_mut() = s,
    )
    .unwrap();
    assert_eq!(reads.get(), 2);
    let restored = restored.into_inner();
    assert_eq!(keys(&restored), HashSet::from(["with".to_owned()]));
    assert!(restored["with"].snippet("silver moon").is_some());
}

#[test]
fn a_library_that_has_not_arrived_yet_does_not_empty_the_index() {
    let mut storage = MemoryStorage::default();
    let songs = [lyrics_track("one"), lyrics_track("two")];
    let reads = Cell::new(0);
    let reader = |_: &LyricsTrack| {
        reads.set(reads.get() + 1);
        text("silver moon")
    };
    let mut cache = LyricsSearchCache::new();
    load(&mut cache, &songs, &mut storage, reader, "", |_| {}).unwrap();
    assert_eq!(reads.get(), 2);

    let mut shown: Option<LyricsSnapshot> = None;
    load(&mut cache, &[], &mut storage, reader, "", |s| {
        shown = Some(s)
    })
    .unwrap();
    assert_eq!(shown.map(|s| s.len()), Some(0));

    let mut result = LyricsSnapshot::new();
    load(&mut cache, &songs, &mut storage, reader, "", |s| result = s).unwrap();
    load(
        &mut LyricsSearchCache::new(),
        &songs,
        &mut storage,
        reader,
        "",
        |_| {},
    )
    .unwrap();
    assert_eq!(reads.get(), 2);
    assert_eq!(
        keys(&result),
        HashSet::from(["one".to_owned(), "two".to_owned()])
    );
}

#[test]
fn revision_and_uri_changes_invalidate_lyrics_and_removed_tracks_are_pruned() {
    let mut cache = LyricsSearchCache::new();
    let mut storage = MemoryStorage::default();
    let first = lyrics_track("one");
    let reads = Cell::new(0);
    let reader = |_: &LyricsTrack| {
        reads.set(reads.get() + 1);
        text(&format!("version {}", reads.get()))
    };
    load(
        &mut cache,
        &[first.clone(), lyrics_track("removed")],
        &mut storage,
        reader,
        "",
        |_| {},
    )
    .unwrap();
    let changed = lyrics_track_at("one", "file:///one.mp3", "2");
    let mut snapshots: Vec<LyricsSnapshot> = Vec::new();
    load(&mut cache, &[changed], &mut storage, reader, "", |s| {
        snapshots.push(s)
    })
    .unwrap();
    assert!(snapshots.first().unwrap().is_empty());
    let result = snapshots.last().unwrap();
    assert_eq!(keys(result), HashSet::from(["one".to_owned()]));
    assert!(result["one"].snippet("version 3").is_some());
    load(
        &mut cache,
        &[lyrics_track_at("one", "file:///new.mp3", "2")],
        &mut storage,
        reader,
        "",
        |_| {},
    )
    .unwrap();
    assert_eq!(reads.get(), 4);
}

/// A song whose folder was away for the scan is out of the list but not gone: its lyrics stay
/// cached and are not read again when it is back.
#[test]
fn a_song_not_vouched_gone_keeps_its_cached_lyrics() {
    let mut cache = LyricsSearchCache::new();
    let mut storage = MemoryStorage::default();
    let reads = Cell::new(0);
    let mut reader = |_: &LyricsTrack| {
        reads.set(reads.get() + 1);
        text("words")
    };
    let both = [lyrics_track("here"), lyrics_track("away")];
    let mut run =
        |cache: &mut LyricsSearchCache, songs: &[LyricsTrack], gone: &dyn Fn(&str) -> bool| {
            cache
                .load(
                    songs,
                    &mut storage,
                    LoadInputs {
                        read_lyrics: &mut reader,
                        sources_revision: "",
                        sidecar_fingerprints: &mut |_| Ok(HashMap::new()),
                        reading: &mut |_| {},
                        publish: &mut |_| {},
                        cancelled: &|| false,
                        gone,
                    },
                )
                .unwrap()
        };
    run(&mut cache, &both, &|_| true);
    run(&mut cache, &both[..1], &|_| false);
    run(&mut cache, &both, &|_| true);
    assert_eq!(reads.get(), 2);
    // Vouched gone, it is read again when it comes back.
    run(&mut cache, &both[..1], &|_| true);
    run(&mut cache, &both, &|_| true);
    assert_eq!(reads.get(), 3);
}

#[test]
fn changed_lyrics_sources_reread_songs_cached_without_lyrics() {
    let mut storage = MemoryStorage::default();
    let song = [lyrics_track("one")];
    let sidecar_visible = Cell::new(false);
    let reads = Cell::new(0);
    let reader = |_: &LyricsTrack| {
        reads.set(reads.get() + 1);
        if sidecar_visible.get() {
            text("silver moon")
        } else {
            Ok(None)
        }
    };
    load(
        &mut LyricsSearchCache::new(),
        &song,
        &mut storage,
        reader,
        "lrc1",
        |_| {},
    )
    .unwrap();
    sidecar_visible.set(true);
    let mut result = LyricsSnapshot::new();
    load(
        &mut LyricsSearchCache::new(),
        &song,
        &mut storage,
        reader,
        "lrc1\ntree",
        |s| result = s,
    )
    .unwrap();
    assert!(result["one"].snippet("silver moon").is_some());
    load(
        &mut LyricsSearchCache::new(),
        &song,
        &mut storage,
        reader,
        "lrc1\ntree",
        |_| {},
    )
    .unwrap();
    assert_eq!(reads.get(), 2);
}

/// Kotlin's `Base64.encode`, for the old payload this test writes by hand.
fn b64(text: &str) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in text.as_bytes().chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                A[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

#[test]
fn an_entry_cached_by_the_old_lyrics_reader_is_read_again() {
    let song = lyrics_track("one");
    // 0.6.0 keyed each entry by the URI and revision alone and stored this song without lyrics.
    let old_payload = format!(
        "lyrics-v1\n{}\t{}\t\n",
        b64("one"),
        b64("file:///one.mp3\u{0}1")
    );
    for sources_revision in ["", "lrc1"] {
        let reads = Cell::new(0);
        let mut result = LyricsSnapshot::new();
        let mut storage = MemoryStorage {
            payload: Some(old_payload.clone()),
            ..MemoryStorage::default()
        };
        load(
            &mut LyricsSearchCache::new(),
            std::slice::from_ref(&song),
            &mut storage,
            |_| {
                reads.set(reads.get() + 1);
                text("silver moon")
            },
            sources_revision,
            |s| result = s,
        )
        .unwrap();
        assert_eq!(reads.get(), 1, "sources '{sources_revision}'");
        assert!(
            result["one"].snippet("silver moon").is_some(),
            "sources '{sources_revision}'"
        );
    }
}

/// The tags inside WAV and AIFF files were not read before; other songs are not read again.
#[test]
fn a_wav_file_cached_without_lyrics_is_read_again_once() {
    let songs = [
        lyrics_track_at("wave", "/m/one.WAV", "1"),
        lyrics_track_at("mp3", "/m/two.mp3", "1"),
    ];
    let line = |id: &str, path: &str| {
        let revision = b64(&format!("{path}\u{0}1\u{0}read4"));
        format!("{}\t{revision}\t\t\n", b64(id))
    };
    let mut storage = MemoryStorage {
        payload: Some(format!(
            "lyrics-v2\n{}{}",
            line("wave", "/m/one.WAV"),
            line("mp3", "/m/two.mp3")
        )),
        ..MemoryStorage::default()
    };
    let mut reads = Vec::new();
    for _ in 0..2 {
        load(
            &mut LyricsSearchCache::new(),
            &songs,
            &mut storage,
            |t| {
                reads.push(t.id.clone());
                text("silver moon")
            },
            "",
            |_| {},
        )
        .unwrap();
    }
    assert_eq!(reads, ["wave"]);
}

#[test]
fn failed_read_is_retried_instead_of_cached_as_missing() {
    let mut cache = LyricsSearchCache::new();
    let mut storage = MemoryStorage::default();
    let song = [lyrics_track("one")];
    load(
        &mut cache,
        &song,
        &mut storage,
        |_| Err(ReadFailure::Failed),
        "",
        |_| {},
    )
    .unwrap();
    let mut result = LyricsSnapshot::new();
    load(
        &mut cache,
        &song,
        &mut storage,
        |_| text("silver moon"),
        "",
        |s| result = s,
    )
    .unwrap();
    assert!(result["one"].snippet("silver moon").is_some());
}

#[test]
fn a_song_whose_tag_does_not_fit_in_memory_does_not_end_the_index_and_is_retried() {
    let mut cache = LyricsSearchCache::new();
    let mut storage = MemoryStorage::default();
    let songs = [lyrics_track("huge"), lyrics_track("fine")];
    let read = RefCell::new(Vec::<String>::new());
    let reader = |t: &LyricsTrack| {
        read.borrow_mut().push(t.id.clone());
        if t.id == "huge" {
            Err(ReadFailure::Failed)
        } else {
            text("silver moon")
        }
    };
    let mut result = LyricsSnapshot::new();
    load(&mut cache, &songs, &mut storage, reader, "", |s| result = s).unwrap();
    assert_eq!(keys(&result), HashSet::from(["fine".to_owned()]));
    read.borrow_mut().clear();
    load(&mut cache, &songs, &mut storage, reader, "", |s| result = s).unwrap();
    assert_eq!(*read.borrow(), ["huge"]);
}

#[test]
fn cancellation_preserves_completed_work_without_caching_the_interrupted_read() {
    let mut cache = LyricsSearchCache::new();
    let mut storage = MemoryStorage::default();
    let songs = [lyrics_track("first"), lyrics_track("second")];
    let outcome = load(
        &mut cache,
        &songs,
        &mut storage,
        |t| {
            if t.id == "second" {
                Err(ReadFailure::Cancelled)
            } else {
                text("first words")
            }
        },
        "",
        |_| {},
    );
    assert_eq!(outcome, Err(Cancelled));
    let mut read = Vec::new();
    load(
        &mut cache,
        &songs,
        &mut storage,
        |t| {
            read.push(t.id.clone());
            text("second words")
        },
        "",
        |_| {},
    )
    .unwrap();
    assert_eq!(read, ["second"]);
}

#[test]
fn failed_cache_write_is_retried_without_rereading_audio() {
    let mut cache = LyricsSearchCache::new();
    let mut storage = MemoryStorage {
        fail_write: true,
        ..MemoryStorage::default()
    };
    let reads = Cell::new(0);
    let reader = |_: &LyricsTrack| {
        reads.set(reads.get() + 1);
        text("silver moon")
    };
    let song = [lyrics_track("one")];
    load(&mut cache, &song, &mut storage, reader, "", |_| {}).unwrap();
    assert!(storage.payload.is_none());
    storage.fail_write = false;
    load(&mut cache, &song, &mut storage, reader, "", |_| {}).unwrap();
    assert!(storage.payload.is_some());
    assert_eq!(reads.get(), 1);
}

#[test]
fn a_cache_write_that_runs_out_of_memory_keeps_search_and_is_not_tried_again() {
    let mut cache = LyricsSearchCache::new();
    let mut storage = MemoryStorage {
        write_out_of_memory: true,
        ..MemoryStorage::default()
    };
    let mut result = LyricsSnapshot::new();
    load(
        &mut cache,
        &[lyrics_track("one")],
        &mut storage,
        |_| text("silver moon"),
        "",
        |s| result = s,
    )
    .unwrap();
    assert!(result["one"].snippet("silver moon").is_some());
    assert_eq!(storage.write_attempts, 1);

    storage.write_out_of_memory = false;
    load(
        &mut cache,
        &[lyrics_track("one"), lyrics_track("two")],
        &mut storage,
        |_| text("silver moon"),
        "",
        |s| result = s,
    )
    .unwrap();
    assert_eq!(
        keys(&result),
        HashSet::from(["one".to_owned(), "two".to_owned()])
    );
    assert_eq!(storage.write_attempts, 1);
    assert!(storage.payload.is_none());
}

#[test]
fn a_cache_that_does_not_fit_in_memory_when_read_back_is_rebuilt_not_fatal() {
    let mut storage = MemoryStorage {
        payload: Some("lyrics-v2\n".to_owned()),
        read_out_of_memory: true,
        ..MemoryStorage::default()
    };
    let mut result = LyricsSnapshot::new();
    let mut cache = LyricsSearchCache::new();
    let song = [lyrics_track("one")];
    load(
        &mut cache,
        &song,
        &mut storage,
        |_| text("silver moon"),
        "",
        |s| result = s,
    )
    .unwrap();
    assert!(result["one"].snippet("silver moon").is_some());
    let reads = Cell::new(0);
    load(
        &mut cache,
        &song,
        &mut storage,
        |_| {
            reads.set(reads.get() + 1);
            text("silver moon")
        },
        "",
        |s| result = s,
    )
    .unwrap();
    assert_eq!(reads.get(), 0);
    assert_eq!(storage.read_attempts, 1);
}

#[test]
fn a_large_library_read_for_the_first_time_rewrites_its_cache_few_times_and_loses_little() {
    let songs: Vec<LyricsTrack> = (0..30_000).map(|i| lyrics_track(&i.to_string())).collect();
    let storage = RefCell::new(MemoryStorage::default());
    let (mut reads, mut most_unsaved) = (0, 0);
    let started = std::time::Instant::now();
    LyricsSearchCache::with_clock(move || started)
        .load(
            &songs,
            &mut Shared(&storage),
            LoadInputs {
                read_lyrics: &mut |_| {
                    // What a program that ends here has read and not kept.
                    let unsaved = reads - storage.borrow().saved_entries;
                    if unsaved > (reads / 4).max(320) {
                        most_unsaved = most_unsaved.max(unsaved);
                    }
                    reads += 1;
                    Ok(None)
                },
                sources_revision: "",
                sidecar_fingerprints: &mut |_| Ok(HashMap::new()),
                reading: &mut |_| {},
                publish: &mut |_| {},
                cancelled: &|| false,
                gone: &|_| true,
            },
        )
        .unwrap();
    let storage = storage.borrow();
    assert!(
        storage.write_attempts < 40,
        "{} writes of the whole cache",
        storage.write_attempts
    );
    assert_eq!(most_unsaved, 0, "songs an end would lose");
    assert_eq!(storage.saved_entries, songs.len());
}

/// A storage the reader looks at too.
struct Shared<'a>(&'a RefCell<MemoryStorage>);

impl LyricsSearchStorage for Shared<'_> {
    fn read(&mut self) -> io::Result<Option<String>> {
        self.0.borrow_mut().read()
    }

    fn write(&mut self, payload: &str) -> io::Result<()> {
        self.0.borrow_mut().write(payload)
    }
}

#[test]
fn a_slow_read_is_saved_by_the_minute_however_large_the_cache_already_is() {
    let started = std::time::Instant::now();
    let passed = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let cache = || {
        let passed = passed.clone();
        LyricsSearchCache::with_clock(move || {
            started
                + std::time::Duration::from_millis(
                    passed.load(std::sync::atomic::Ordering::Relaxed),
                )
        })
    };
    let mut songs: Vec<LyricsTrack> = (0..20_000).map(|i| lyrics_track(&i.to_string())).collect();
    let mut storage = MemoryStorage::default();
    load(&mut cache(), &songs, &mut storage, |_| Ok(None), "", |_| {}).unwrap();
    let before = storage.write_attempts;
    // 3,000 songs were added, far from a quarter of the cache, and each takes a tenth of a second.
    songs.extend((0..3_000).map(|i| lyrics_track(&format!("new {i}"))));
    let slow = |_: &LyricsTrack| {
        passed.fetch_add(100, std::sync::atomic::Ordering::Relaxed);
        Ok(None)
    };
    load(&mut cache(), &songs, &mut storage, slow, "", |_| {}).unwrap();
    let writes = storage.write_attempts - before;
    assert!((4..=6).contains(&writes), "{writes} writes in five minutes");
    assert_eq!(storage.saved_entries, 23_000);
}

#[test]
fn work_left_unsaved_by_a_cancelled_pass_counts_toward_the_next_save() {
    let mut cache = LyricsSearchCache::new();
    let mut storage = MemoryStorage::default();
    let songs: Vec<LyricsTrack> = (0..600).map(|i| lyrics_track(&i.to_string())).collect();
    let mut reads = 0;
    let mut pass = |storage: &mut MemoryStorage, until: usize| {
        let reader = |_: &LyricsTrack| {
            if reads == until {
                return Err(ReadFailure::Cancelled);
            }
            reads += 1;
            Ok(None)
        };
        load(&mut cache, &songs, storage, reader, "", |_| {}).unwrap_err()
    };
    pass(&mut storage, 250);
    assert_eq!(storage.write_attempts, 0);
    // 64 songs into the next pass 314 are unsaved.
    pass(&mut storage, 320);
    assert_eq!(storage.saved_entries, 314);
}

#[test]
fn corrupted_cache_is_rebuilt() {
    let mut storage = MemoryStorage {
        payload: Some("lyrics-v1\ninvalid\t!!!\tbroken\n".to_owned()),
        ..MemoryStorage::default()
    };
    let mut result = LyricsSnapshot::new();
    load(
        &mut LyricsSearchCache::new(),
        &[lyrics_track("one")],
        &mut storage,
        |_| text("silver moon"),
        "",
        |s| result = s,
    )
    .unwrap();
    assert_eq!(result.len(), 1);
    assert!(!storage.payload.unwrap().contains("!!!"));
}

/// An index the disk has no room for leaves no half of itself in the room that is left (a rename
/// onto a folder that is not empty fails as the write would).
#[test]
fn an_index_that_cannot_be_written_leaves_nothing_behind() {
    let dir = std::env::temp_dir().join(format!("lj-lyrics-full-{}", std::process::id()));
    let target = dir.join("lyrics-search-v1");
    std::fs::create_dir_all(target.join("x")).unwrap();
    let mut storage = lj_search::lyrics_cache::FileLyricsStorage::new(target);
    let written = lj_search::lyrics_cache::LyricsSearchStorage::write(&mut storage, "lyrics-v2\n");
    assert!(written.is_err());
    assert!(!dir.join("lyrics-search-v1.tmp").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_word_with_ph_is_found_at_every_letter_typed() {
    let phone = LyricSearchDocument::build("Hold the telephone, Stefani").unwrap();
    for length in 3..="telephone".len() {
        let typed = &"telephone"[..length];
        assert!(phone.snippet(typed).is_some(), "{typed}");
    }
    assert!(phone.snippet("the telep").is_some());
    let streets = LyricSearchDocument::build("Streets of Philadelphia").unwrap();
    assert!(streets.snippet("philadelp").is_some());
    assert_eq!(phone.snippet("step"), None);
}
