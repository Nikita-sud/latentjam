// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The analysis state of a library: the four tables the phone keeps (sound vectors, text vectors,
//! engine B's artist-free text vectors, energy scores), the identity each row was made under, the
//! remembered failures, and their files. The bookkeeping is `DefaultSimilarityEngine`'s
//! (initialize 298-361, indexLibrary 406-552, synchronizeLibrary 603-712, ensureEnergies 904-935,
//! the persist functions 2051-2115, validateAndUpsert 1843-1877, encodeMetadataEntry 1815-1840).
//!
//! Not thread-safe: the [`crate::scheduler`] holds it behind one lock, as the phone holds its
//! engine mutex.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use crate::audio::{AudioError, AUDIO_MODEL_VERSION, EMBEDDING_DIM};
use crate::identity::{
    audio_failure_identity, audio_vector_identity, semantic_text_vector_identity,
    text_vector_identity, IdentityDigests,
};
use crate::index::VectorTable;
use crate::semantic::{energy, energy_version, SemanticSession, BATCH_SIZE};
use crate::store::{
    FileStore, IndexStore, RowRef, RowSource, SaveError, SegmentedStore, Snapshot, StoredRow,
    VersionedStore,
};
use crate::text::{
    foreign_entity, metadata_string, ArtistKnowledge, TextSession, TEXT_DIM, TEXT_INDEX_VERSION,
};
use crate::unicode::kotlin_is_blank;

/// The engine-B text store's version (`SEM_TEXT_INDEX_VERSION`).
pub const SEM_TEXT_INDEX_VERSION: &str = "student-s256x3m-emb4-int8-trusted-v1-b";

/// Text encoder outputs kept by input string (`TEXT_ENCODE_CACHE`).
const TEXT_ENCODE_CACHE: usize = 256;

/// One track as the analysis sees it (the phone's `TrackDescriptor`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    /// The library's stable key for the track.
    pub id: String,
    /// The audio file; `None` when the track has no readable file.
    pub path: Option<PathBuf>,
    /// The length the library knows (tags or container), in ms.
    pub duration_ms: Option<i64>,
    /// Changes when the file's bytes change (size and modification time, or a content hash).
    pub source_revision: Option<String>,
    /// Title tag.
    pub title: Option<String>,
    /// Artist tag as written.
    pub artist: Option<String>,
    /// The artist tag split into its artists (feat., &, …), the first being the primary.
    pub artists: Vec<String>,
    /// Genre tag.
    pub genre: Option<String>,
    /// Release year.
    pub year: Option<i32>,
    /// Original release year.
    pub original_year: Option<i32>,
    /// Language tag.
    pub language: Option<String>,
}

impl Track {
    /// The string identities use for the file (the phone's container-relative URI; here the path).
    pub fn uri(&self) -> Option<String> {
        self.path.as_ref().map(|p| p.to_string_lossy().into_owned())
    }

    /// The identity a sound vector of this track is made under.
    pub fn audio_vector_identity(&self) -> String {
        audio_vector_identity(
            self.uri().as_deref(),
            self.duration_ms,
            self.source_revision.as_deref(),
        )
    }

    /// The identity a failure of this track is remembered under.
    pub fn audio_failure_identity(&self) -> String {
        audio_failure_identity(
            self.uri().as_deref(),
            self.duration_ms,
            self.source_revision.as_deref(),
        )
    }

    /// The trusted text string (`textString`): with the pack's language and decade unless the pack's
    /// artist is a foreign entity for this title.
    pub fn text_string(&self, knowledge: Option<&ArtistKnowledge>, include_artist: bool) -> String {
        let facts = knowledge
            .and_then(|k| {
                k.facts(
                    self.artist.as_deref(),
                    self.artists.first().map(String::as_str),
                )
            })
            .filter(|f| !foreign_entity(f.language, self.title.as_deref()));
        metadata_string(
            self.genre.as_deref(),
            self.artist.as_deref(),
            self.title.as_deref(),
            self.year,
            self.original_year,
            self.language.as_deref(),
            facts.as_ref().and_then(|f| f.language),
            facts.as_ref().and_then(|f| f.decade),
            include_artist,
        )
    }
}

/// The phone's store files in `dir`, under the phone's names (a backup's files move both ways).
pub struct Stores {
    /// `smart_index-<encoder>.bin` segmented, halves (`smart_index.bin` is the legacy file).
    pub audio: Box<dyn IndexStore + Send>,
    /// `smart_text_index.bin`, floats; segments of it past one file's 64 MiB.
    pub text: Box<dyn IndexStore + Send>,
    /// `smart_energy-<encoder>.bin`, floats.
    pub energy: Box<dyn IndexStore + Send>,
    /// `smart_semantic_text-<version>.bin`, floats; segments of it past one file's 64 MiB.
    pub sem_text: Box<dyn IndexStore + Send>,
}

impl Stores {
    /// The four stores in `dir`, wired as `smartEngineBackendModule` wires them
    /// (EmbeddingBackend.android.kt:588-639), except that the two text tables go on in segments
    /// where the phone's single file ends (64 MiB, about 41,000 tracks):
    /// [`SegmentedStore::floats`].
    pub fn in_dir(dir: &Path) -> Stores {
        let d = dir.to_path_buf();
        let audio_dir = d.clone();
        let audio = VersionedStore::new(
            "smart_index",
            Box::new(move |name: &str| -> Box<dyn IndexStore + Send> {
                if name == "smart_index.bin" {
                    Box::new(FileStore::new(&audio_dir, name, true))
                } else {
                    let seg_dir = audio_dir.clone();
                    let list_dir = audio_dir.clone();
                    Box::new(SegmentedStore::new(
                        name,
                        Box::new(move |file: &str| -> Box<dyn IndexStore + Send> {
                            Box::new(FileStore::new(&seg_dir, file, true))
                        }),
                        Box::new(move || list_names(&list_dir)),
                    ))
                }
            }),
        );
        let energy_dir = d.clone();
        let sem_dir = d.clone();
        Stores {
            audio: Box::new(audio),
            text: Box::new(float_segments(&d, "smart_text_index.bin")),
            energy: Box::new(VersionedStore::new(
                "smart_energy",
                Box::new(move |name: &str| -> Box<dyn IndexStore + Send> {
                    Box::new(FileStore::new(&energy_dir, name, false))
                }),
            )),
            sem_text: Box::new(VersionedStore::new(
                "smart_semantic_text",
                Box::new(move |name: &str| -> Box<dyn IndexStore + Send> {
                    if name == "smart_semantic_text.bin" {
                        Box::new(FileStore::new(&sem_dir, name, false))
                    } else {
                        Box::new(float_segments(&sem_dir, name))
                    }
                }),
            )),
        }
    }
}

/// `file_name` in `dir` as one float file while it fits, else float segments.
fn float_segments(dir: &Path, file_name: &str) -> SegmentedStore {
    let seg_dir = dir.to_path_buf();
    let list_dir = dir.to_path_buf();
    SegmentedStore::floats(
        file_name,
        Box::new(move |file: &str| -> Box<dyn IndexStore + Send> {
            Box::new(FileStore::new(&seg_dir, file, false))
        }),
        Box::new(move || list_names(&list_dir)),
    )
}

fn list_names(dir: &Path) -> std::io::Result<Vec<String>> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e),
    }
}

/// How one track came out of a pass.
#[derive(Debug, Clone, PartialEq)]
pub enum TrackOutcome {
    /// A sound vector was stored.
    Indexed,
    /// It already had one.
    Skipped,
    /// It failed; `remembered` when the failure is kept until the file changes.
    Failed {
        /// What failed.
        error: AudioError,
        /// Whether it is not tried again while the file is unchanged.
        remembered: bool,
    },
}

/// What a pass must embed, and what it settled without the model.
#[derive(Debug, Default)]
pub struct Plan {
    /// Tracks that need a sound vector, in order.
    pub to_embed: Vec<Track>,
    /// Tracks settled now: already indexed, a remembered failure, no file.
    pub settled: Vec<(String, TrackOutcome)>,
}

/// The analysis tables of a library and their files.
pub struct Library {
    stores: Stores,
    audio: VectorTable,
    audio_identities: IdentityDigests,
    failures: IdentityDigests,
    text: VectorTable,
    text_identities: IdentityDigests,
    sem_text: VectorTable,
    sem_text_identities: IdentityDigests,
    energies: HashMap<String, f32>,
    energy_identities: HashMap<String, String>,
    known: HashMap<String, Track>,
    text_cache: VecDeque<(String, Vec<f32>)>,
    audio_restore_failed: bool,
    audio_dirty: bool,
    text_dirty: bool,
    sem_text_dirty: bool,
    energies_dirty: bool,
    revision: u64,
}

impl Library {
    /// Reads the stored tables (`initialize`). A sound-vector file that cannot be read now (I/O,
    /// not content) blocks embedding until [`retry_restore`](Self::retry_restore) reads it, so a
    /// good file is never overwritten by a fresh pass.
    pub fn open(stores: Stores) -> Library {
        let mut lib = Library {
            stores,
            audio: VectorTable::new(EMBEDDING_DIM, true),
            audio_identities: IdentityDigests::new(),
            failures: IdentityDigests::new(),
            text: VectorTable::new(TEXT_DIM, false),
            text_identities: IdentityDigests::new(),
            sem_text: VectorTable::new(TEXT_DIM, true),
            sem_text_identities: IdentityDigests::new(),
            energies: HashMap::new(),
            energy_identities: HashMap::new(),
            known: HashMap::new(),
            text_cache: VecDeque::new(),
            audio_restore_failed: false,
            audio_dirty: false,
            text_dirty: false,
            sem_text_dirty: false,
            energies_dirty: false,
            revision: 0,
        };
        lib.restore_audio();
        lib.restore_energies();
        lib.restore_text();
        // Sized by the stored rows; a store that could not tell them grew its table by doubling.
        lib.audio.shrink_to_fit();
        lib.text.shrink_to_fit();
        lib.sem_text.shrink_to_fit();
        lib
    }

    /// The phone's files in `dir`.
    pub fn open_dir(dir: &Path) -> Library {
        Library::open(Stores::in_dir(dir))
    }

    fn restore_audio(&mut self) {
        if !self.audio.is_empty() && !self.audio_restore_failed {
            return;
        }
        let started_empty = self.audio.is_empty();
        if started_empty {
            let stored = &mut self.stores.audio;
            self.audio
                .reserve(stored.stored_rows(AUDIO_MODEL_VERSION, EMBEDDING_DIM));
        }
        let mut adopted = Vec::new();
        let audio = &mut self.audio;
        let identities = &mut self.audio_identities;
        let result =
            self.stores
                .audio
                .load_rows(AUDIO_MODEL_VERSION, &mut |id, vector, identity| {
                    if audio.contains(&id) {
                        return;
                    }
                    if audio.upsert(&id, &vector).is_ok() {
                        if let Some(i) = identity {
                            identities.put_persisted(&id, &i);
                        }
                        adopted.push(id);
                    }
                });
        let discard = |lib: &mut Library, adopted: &[String]| {
            if started_empty {
                lib.audio.clear();
                lib.audio_identities.clear();
            } else {
                for id in adopted {
                    lib.audio.remove(id);
                    lib.audio_identities.remove(id);
                }
            }
        };
        match result {
            Err(_) => {
                discard(self, &adopted);
                self.audio_restore_failed = true;
            }
            Ok(None) => {
                discard(self, &adopted);
                self.audio_restore_failed = false;
            }
            Ok(Some(failed)) => {
                self.audio_restore_failed = false;
                for (id, identity) in failed {
                    if !self.audio.contains(&id)
                        && !self.failures.contains(&id)
                        && !kotlin_is_blank(&identity)
                    {
                        self.failures.put_persisted(&id, &identity);
                    }
                }
                self.revision += 1;
            }
        }
    }

    /// Reads a sound-vector file that could not be read at [`open`](Self::open); whether it is
    /// readable now.
    pub fn retry_restore(&mut self) -> bool {
        if self.audio_restore_failed {
            self.restore_audio();
            if !self.audio_restore_failed {
                self.restore_energies();
            }
        }
        !self.audio_restore_failed
    }

    /// Whether the stored sound vectors could not be read (embedding is held back meanwhile).
    pub fn audio_restore_failed(&self) -> bool {
        self.audio_restore_failed
    }

    fn restore_energies(&mut self) {
        let Ok(Some(stored)) = self
            .stores
            .energy
            .load_snapshot(&energy_version(AUDIO_MODEL_VERSION))
        else {
            return;
        };
        for row in stored.rows {
            // Only scores computed from the vector the table holds now.
            let Some(identity) = row.identity else {
                continue;
            };
            if row.vector.len() != 1
                || !row.vector[0].is_finite()
                || !self.audio_identities.matches_stored(&row.id, &identity)
            {
                continue;
            }
            self.energies.insert(row.id.clone(), row.vector[0]);
            self.energy_identities.insert(row.id, identity);
        }
    }

    fn restore_text(&mut self) {
        if self.text.is_empty() {
            let text = &mut self.text;
            text.reserve(self.stores.text.stored_rows(TEXT_INDEX_VERSION, TEXT_DIM));
            let ids = &mut self.text_identities;
            let restored =
                self.stores
                    .text
                    .load_rows(TEXT_INDEX_VERSION, &mut |id, v, identity| {
                        if text.upsert(&id, &v).is_ok() {
                            if let Some(i) = identity {
                                ids.put_persisted(&id, &i);
                            }
                        }
                    });
            if !matches!(restored, Ok(Some(_))) {
                self.text.clear();
                self.text_identities.clear();
            }
        }
        if self.sem_text.is_empty() {
            let sem = &mut self.sem_text;
            sem.reserve(
                self.stores
                    .sem_text
                    .stored_rows(SEM_TEXT_INDEX_VERSION, TEXT_DIM),
            );
            let ids = &mut self.sem_text_identities;
            let restored =
                self.stores
                    .sem_text
                    .load_rows(SEM_TEXT_INDEX_VERSION, &mut |id, v, identity| {
                        if let Some(i) = identity {
                            if sem.upsert(&id, &v).is_ok() {
                                ids.put_persisted(&id, &i);
                            }
                        }
                    });
            if !matches!(restored, Ok(Some(_))) {
                self.sem_text.clear();
                self.sem_text_identities.clear();
            }
        }
    }

    /// Changes whenever a table changes.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Keeps the sound vector, the energy and the remembered failure of `track` (`carryOverAudio`)
    /// when they were made under one of the source revisions `earlier`, which had the same sound:
    /// they are recorded under the one the track has now, the rows themselves untouched. Anything
    /// else the identity holds must be as it was. Whether any was; the next
    /// [`synchronize`](Self::synchronize) saves it.
    pub fn carry_over(&mut self, track: &Track, earlier: &[String]) -> bool {
        let carries = |kept: &IdentityDigests, identity: fn(&Track) -> String| {
            kept.contains(&track.id)
                && !kept.matches(&track.id, &identity(track))
                && earlier.iter().any(|revision| {
                    let before = Track {
                        source_revision: Some(revision.clone()),
                        ..track.clone()
                    };
                    kept.matches(&track.id, &identity(&before))
                })
        };
        let vector = self.audio.contains(&track.id)
            && carries(&self.audio_identities, Track::audio_vector_identity);
        let failure = carries(&self.failures, Track::audio_failure_identity);
        if vector {
            self.audio_identities
                .put(&track.id, &track.audio_vector_identity());
            // The energies file follows the table: saved after it, and read back only where the
            // two agree.
            if self.energies.contains_key(&track.id) {
                if let Some(token) = self.audio_identities.token_for(&track.id) {
                    self.energy_identities.insert(track.id.clone(), token);
                }
                self.energies_dirty = true;
            }
        }
        if failure {
            self.failures
                .put(&track.id, &track.audio_failure_identity());
        }
        self.audio_dirty |= vector || failure;
        vector || failure
    }

    /// Reconciles the tables with the library (`synchronizeLibrary`): rows of a changed file or of
    /// changed text (built with `knowledge`, as the pass builds it) go; with `prune_missing`, rows
    /// of tracks no longer listed go too. Returns how many sound vectors were dropped. Saves what
    /// changed.
    pub fn synchronize(
        &mut self,
        library: &[Track],
        prune_missing: bool,
        knowledge: Option<&ArtistKnowledge>,
    ) -> Result<usize, SaveError> {
        self.synchronize_vouched(library, &|_| prune_missing, knowledge)
    }

    /// [`synchronize`](Self::synchronize) where a track not listed loses its rows only when
    /// `gone` says it is gone (a scan's `lj_core::ScanReach::vouches_gone`): one in a folder that
    /// was away for the scan keeps them.
    pub fn synchronize_vouched(
        &mut self,
        library: &[Track],
        gone: &dyn Fn(&str) -> bool,
        knowledge: Option<&ArtistKnowledge>,
    ) -> Result<usize, SaveError> {
        let live: HashSet<&str> = library.iter().map(|t| t.id.as_str()).collect();
        let stale = |ids: Vec<String>| -> Vec<String> {
            ids.into_iter()
                .filter(|id| !live.contains(id.as_str()) && gone(id))
                .collect()
        };
        let stale_audio = stale(self.audio.ids());
        let stale_text = stale(self.text.ids());
        let stale_sem = stale(self.sem_text.ids());
        let stale_failures = stale(self.failures.ids());
        let mut changed_audio = Vec::new();
        let mut changed_text = Vec::new();
        let mut changed_sem = Vec::new();
        let mut changed_failures = Vec::new();
        for t in library {
            if self.text.contains(&t.id)
                && !self.text_identities.matches(
                    &t.id,
                    &text_vector_identity(&t.text_string(knowledge, true)),
                )
            {
                changed_text.push(t.id.clone());
            }
            if self.sem_text.contains(&t.id)
                && !self.sem_text_identities.matches(
                    &t.id,
                    &semantic_text_vector_identity(&t.text_string(knowledge, false)),
                )
            {
                changed_sem.push(t.id.clone());
            }
            if self.audio.contains(&t.id)
                && !self
                    .audio_identities
                    .matches(&t.id, &t.audio_vector_identity())
            {
                changed_audio.push(t.id.clone());
            }
            if self.failures.contains(&t.id)
                && !self.failures.matches(&t.id, &t.audio_failure_identity())
            {
                changed_failures.push(t.id.clone());
            }
        }
        self.apply_sync(
            Changes {
                stale_audio,
                changed_audio,
                stale_text,
                changed_text,
                stale_sem,
                changed_sem,
                stale_failures,
                changed_failures,
            },
            gone,
            &live,
        )
    }

    fn apply_sync(
        &mut self,
        c: Changes,
        gone: &dyn Fn(&str) -> bool,
        live: &HashSet<&str>,
    ) -> Result<usize, SaveError> {
        let Changes {
            stale_audio,
            changed_audio,
            stale_text,
            changed_text,
            stale_sem,
            changed_sem,
            stale_failures,
            changed_failures,
        } = c;
        let gone_audio: Vec<String> = stale_audio.iter().chain(&changed_audio).cloned().collect();
        for id in &gone_audio {
            self.audio.remove(id);
            self.audio_identities.remove(id);
            self.energies.remove(id);
            self.energy_identities.remove(id);
        }
        for id in stale_failures.iter().chain(&changed_failures) {
            self.failures.remove(id);
        }
        for id in stale_text.iter().chain(&changed_text) {
            self.text.remove(id);
            self.text_identities.remove(id);
        }
        for id in stale_sem.iter().chain(&changed_sem) {
            self.sem_text.remove(id);
            self.sem_text_identities.remove(id);
        }
        self.known
            .retain(|id, _| live.contains(id.as_str()) || !gone(id));
        if !gone_audio.is_empty() || !stale_failures.is_empty() || !changed_failures.is_empty() {
            self.audio_dirty = true;
        }
        if !stale_text.is_empty() || !changed_text.is_empty() {
            self.text_dirty = true;
        }
        if !stale_sem.is_empty() || !changed_sem.is_empty() {
            self.sem_text_dirty = true;
        }
        if !gone_audio.is_empty()
            || !stale_text.is_empty()
            || !changed_text.is_empty()
            || !stale_sem.is_empty()
            || !changed_sem.is_empty()
        {
            self.revision += 1;
        }
        if !gone_audio.is_empty() {
            // The energies file follows the table (`energiesMoved`).
            self.energies_dirty = true;
        }
        self.persist()?;
        let mut distinct: Vec<&String> = gone_audio.iter().collect();
        distinct.sort();
        distinct.dedup();
        Ok(distinct.len())
    }

    /// Phase 1 of a pass (`indexLibrary`): what is already done, what is remembered as failed,
    /// what has no file, and what needs the model.
    pub fn plan(&mut self, tracks: &[Track]) -> Plan {
        let mut plan = Plan::default();
        for t in tracks {
            self.known.insert(t.id.clone(), t.clone());
        }
        if self.audio_restore_failed {
            self.retry_restore();
        }
        for t in tracks {
            if self.audio.contains(&t.id) {
                plan.settled.push((t.id.clone(), TrackOutcome::Skipped));
            } else if self.failures.matches(&t.id, &t.audio_failure_identity()) {
                plan.settled.push((
                    t.id.clone(),
                    TrackOutcome::Failed {
                        error: AudioError::Invalid(String::new()),
                        remembered: true,
                    },
                ));
            } else if t.path.is_none() {
                self.remember_failure(t);
                plan.settled.push((
                    t.id.clone(),
                    TrackOutcome::Failed {
                        error: AudioError::Invalid("No audio URI".into()),
                        remembered: true,
                    },
                ));
            } else if !self.audio_restore_failed {
                plan.to_embed.push(t.clone());
            }
        }
        self.audio.reserve(plan.to_embed.len());
        plan
    }

    /// Whether `t` has a sound vector made from another state of its file: a pass over the whole
    /// library drops it first ([`synchronize`](Self::synchronize)).
    pub fn is_outdated(&self, t: &Track) -> bool {
        self.audio.contains(&t.id)
            && !self
                .audio_identities
                .matches(&t.id, &t.audio_vector_identity())
    }

    fn remember_failure(&mut self, t: &Track) {
        if self.failures.put(&t.id, &t.audio_failure_identity()) {
            self.audio_dirty = true;
        }
    }

    /// Phase 3 for one track: stores the vector (`validateAndUpsert`) or records the failure. A
    /// track whose file or duration changed since the pass began is dropped (`None`).
    pub fn install(
        &mut self,
        track: &Track,
        result: Result<Vec<f32>, AudioError>,
    ) -> Option<TrackOutcome> {
        if self.known.get(&track.id).map(Track::audio_vector_identity)
            != Some(track.audio_vector_identity())
        {
            return None;
        }
        Some(match result {
            Ok(vector) => match self.validate_and_upsert(track, &vector) {
                None => TrackOutcome::Indexed,
                Some(error) => TrackOutcome::Failed {
                    error,
                    remembered: false,
                },
            },
            Err(error) => {
                let remembered = matches!(error, AudioError::Invalid(_));
                if remembered {
                    self.remember_failure(track);
                } else if self.failures.remove(&track.id) {
                    self.audio_dirty = true;
                }
                TrackOutcome::Failed { error, remembered }
            }
        })
    }

    fn validate_and_upsert(&mut self, track: &Track, vector: &[f32]) -> Option<AudioError> {
        let id = &track.id;
        if vector.len() != EMBEDDING_DIM {
            return Some(AudioError::Backend(format!(
                "Backend produced a {}-dim vector for {id}, expected {EMBEDDING_DIM}",
                vector.len()
            )));
        }
        let mut norm_squared = 0f64;
        for &c in vector {
            if !c.is_finite() {
                return Some(AudioError::Backend(format!(
                    "Backend produced a non-finite embedding for {id}"
                )));
            }
            norm_squared += f64::from(c) * f64::from(c);
        }
        if !norm_squared.is_finite() || norm_squared <= 1e-12 {
            return Some(AudioError::Backend(format!(
                "Backend produced a zero-norm embedding for {id}"
            )));
        }
        if self.audio.upsert(id, vector).is_err() {
            return Some(AudioError::Backend(format!(
                "The index refused the vector for {id}"
            )));
        }
        self.audio_identities
            .put(id, &track.audio_vector_identity());
        self.failures.remove(id);
        self.energies.remove(id);
        self.energy_identities.remove(id);
        self.audio_dirty = true;
        self.revision += 1;
        None
    }

    /// Encodes the text vectors the tracks lack (`indexTextVector` and `indexSemanticTextVector`
    /// for every track of a pass). Returns how many rows were added.
    pub fn index_text(
        &mut self,
        tracks: &[Track],
        encoder: &mut TextSession<'_>,
        knowledge: Option<&ArtistKnowledge>,
    ) -> usize {
        let mut added = 0;
        for t in tracks {
            let text = t.text_string(knowledge, true);
            if self.encode_entry(t, &text, false, encoder) {
                self.text_identities
                    .put(&t.id, &text_vector_identity(&text));
                self.text_dirty = true;
                added += 1;
            }
            let sem = t.text_string(knowledge, false);
            if self.encode_entry(t, &sem, true, encoder) {
                self.sem_text_identities
                    .put(&t.id, &semantic_text_vector_identity(&sem));
                self.sem_text_dirty = true;
                added += 1;
            }
        }
        if added > 0 {
            self.revision += 1;
        }
        added
    }

    fn encode_entry(
        &mut self,
        t: &Track,
        metadata: &str,
        semantic: bool,
        encoder: &mut TextSession<'_>,
    ) -> bool {
        let table = if semantic { &self.sem_text } else { &self.text };
        if table.contains(&t.id) || kotlin_is_blank(metadata) {
            return false;
        }
        let cached = self
            .text_cache
            .iter()
            .position(|(k, _)| k == metadata)
            .and_then(|i| self.text_cache.remove(i));
        let vector = match cached {
            Some((k, v)) => {
                self.text_cache.push_back((k, v.clone()));
                v
            }
            None => {
                let Some(v) = encoder.encode(metadata) else {
                    return false;
                };
                if v.len() == TEXT_DIM {
                    self.text_cache.push_back((metadata.to_string(), v.clone()));
                    if self.text_cache.len() > TEXT_ENCODE_CACHE {
                        self.text_cache.pop_front();
                    }
                }
                v
            }
        };
        if vector.len() != TEXT_DIM {
            return false;
        }
        let table = if semantic {
            &mut self.sem_text
        } else {
            &mut self.text
        };
        table.upsert(&t.id, &vector).is_ok()
    }

    /// Scores the sound vectors that have no energy yet (`ensureEnergies`), 128 at a time, from the
    /// vectors as stored. Returns how many were added; saves them.
    pub fn ensure_energies(&mut self, head: &mut SemanticSession<'_>) -> usize {
        let missing: Vec<String> = self
            .audio_identities
            .ids()
            .into_iter()
            .filter(|id| !self.energies.contains_key(id))
            .collect();
        let mut added = 0;
        for batch in missing.chunks(BATCH_SIZE) {
            let rows: Vec<(String, Vec<f32>)> = batch
                .iter()
                .filter_map(|id| self.audio.vector(id).map(|v| (id.clone(), v)))
                .collect();
            let vectors: Vec<Vec<f32>> = rows.iter().map(|(_, v)| v.clone()).collect();
            let Ok(outputs) = head.classify(&vectors) else {
                continue;
            };
            if outputs.len() != rows.len() {
                continue;
            }
            for ((id, _), out) in rows.iter().zip(&outputs) {
                let Some(e) = energy(out) else { continue };
                self.energies.insert(id.clone(), e);
                if let Some(token) = self.audio_identities.token_for(id) {
                    self.energy_identities.insert(id.clone(), token);
                }
                added += 1;
            }
        }
        if added > 0 {
            self.energies_dirty = true;
            let _ = self.persist_energies();
        }
        added
    }

    fn persist_energies(&mut self) -> Result<(), SaveError> {
        if self.audio_restore_failed || !self.energies_dirty || self.audio_dirty {
            return Ok(());
        }
        // In the table's order, so the file is the same for the same library.
        let rows = self
            .audio
            .ids()
            .into_iter()
            .filter_map(|id| {
                self.energies.get(&id).map(|&e| StoredRow {
                    identity: self.energy_identities.get(&id).cloned(),
                    vector: vec![e],
                    id,
                })
            })
            .collect();
        self.stores.energy.save_snapshot(
            &energy_version(AUDIO_MODEL_VERSION),
            &Snapshot {
                rows,
                failed: Vec::new(),
            },
        )?;
        self.energies_dirty = false;
        Ok(())
    }

    /// Saves every table that changed (`persistAudioIndex`, `persistTextIndex`,
    /// `persistSemTextIndex`, then the energies).
    pub fn persist(&mut self) -> Result<(), SaveError> {
        let mut first_error = None;
        if self.audio_dirty && !self.audio_restore_failed {
            let failed = self.failures.persisted(|id| !self.audio.contains(id));
            let rows = TableRows::new(&self.audio, &self.audio_identities);
            match self
                .stores
                .audio
                .save_rows(AUDIO_MODEL_VERSION, &rows, &failed)
            {
                Ok(()) => self.audio_dirty = false,
                Err(e) => first_error = first_error.or(Some(e)),
            }
        }
        if self.text_dirty {
            let rows = TableRows::new(&self.text, &self.text_identities);
            match self.stores.text.save_rows(TEXT_INDEX_VERSION, &rows, &[]) {
                Ok(()) => self.text_dirty = false,
                Err(e) => first_error = first_error.or(Some(e)),
            }
        }
        if self.sem_text_dirty {
            let rows = TableRows::new(&self.sem_text, &self.sem_text_identities);
            match self
                .stores
                .sem_text
                .save_rows(SEM_TEXT_INDEX_VERSION, &rows, &[])
            {
                Ok(()) => self.sem_text_dirty = false,
                Err(e) => first_error = first_error.or(Some(e)),
            }
        }
        if let Err(e) = self.persist_energies() {
            first_error = first_error.or(Some(e));
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Whether memory holds what the files do not: a save failed, or none came since.
    pub fn unsaved(&self) -> bool {
        self.audio_dirty || self.text_dirty || self.sem_text_dirty || self.energies_dirty
    }

    /// Deletes every stored table and empties memory (`clearAnalysis`).
    pub fn clear(&mut self) -> std::io::Result<()> {
        self.stores.audio.clear()?;
        self.stores.text.clear()?;
        self.stores.sem_text.clear()?;
        self.stores.energy.clear()?;
        self.audio.clear();
        self.audio_identities.clear();
        self.failures.clear();
        self.text.clear();
        self.text_identities.clear();
        self.sem_text.clear();
        self.sem_text_identities.clear();
        self.energies.clear();
        self.energy_identities.clear();
        self.text_cache.clear();
        self.audio_restore_failed = false;
        self.audio_dirty = false;
        self.text_dirty = false;
        self.sem_text_dirty = false;
        self.energies_dirty = false;
        self.revision += 1;
        Ok(())
    }

    /// Forgets the remembered failures of `ids` so the next pass tries them (`retryFailedTracks`).
    pub fn retry_failed(&mut self, ids: &[String]) -> usize {
        let n = ids.iter().filter(|id| self.failures.remove(id)).count();
        if n > 0 {
            self.audio_dirty = true;
        }
        n
    }

    /// A track's sound vector as SMART and the map read it (unit length, half precision).
    pub fn audio_vector(&self, id: &str) -> Option<Vec<f32>> {
        self.audio.vector(id)
    }

    /// A track's trusted-text vector.
    pub fn text_vector(&self, id: &str) -> Option<Vec<f32>> {
        self.text.vector(id)
    }

    /// A track's artist-free text vector (engine B).
    pub fn semantic_text_vector(&self, id: &str) -> Option<Vec<f32>> {
        self.sem_text.vector(id)
    }

    /// A track's energy score.
    pub fn energy(&self, id: &str) -> Option<f32> {
        self.energies.get(id).copied()
    }

    /// Every track with a sound vector, in table order (for the map's layout).
    pub fn audio_ids(&self) -> Vec<String> {
        self.audio.ids()
    }

    /// Every sound vector in table order.
    pub fn audio_entries(&self) -> impl Iterator<Item = (&str, Vec<f32>)> + '_ {
        self.audio.entries()
    }

    /// Tracks remembered as failed.
    pub fn failed_ids(&self) -> Vec<String> {
        self.failures.ids()
    }

    /// Counts: sound vectors, text vectors, artist-free text vectors, energies, failures.
    pub fn counts(&self) -> [usize; 5] {
        [
            self.audio.len(),
            self.text.len(),
            self.sem_text.len(),
            self.energies.len(),
            self.failures.len(),
        ]
    }

    /// Bytes of vectors held in memory.
    pub fn memory_bytes(&self) -> usize {
        self.audio.row_bytes() + self.text.row_bytes() + self.sem_text.row_bytes()
    }
}

struct Changes {
    stale_audio: Vec<String>,
    changed_audio: Vec<String>,
    stale_text: Vec<String>,
    changed_text: Vec<String>,
    stale_sem: Vec<String>,
    changed_sem: Vec<String>,
    stale_failures: Vec<String>,
    changed_failures: Vec<String>,
}

/// A table's rows as a save reads them, in place: only the positions of its rows are gathered
/// (eight bytes a row), not the rows.
struct TableRows<'a> {
    table: &'a VectorTable,
    identities: &'a IdentityDigests,
    slots: Vec<usize>,
}

impl<'a> TableRows<'a> {
    fn new(table: &'a VectorTable, identities: &'a IdentityDigests) -> TableRows<'a> {
        TableRows {
            slots: table.live_slots(),
            table,
            identities,
        }
    }
}

impl RowSource for TableRows<'_> {
    fn len(&self) -> usize {
        self.slots.len()
    }

    fn row(&self, index: usize) -> RowRef<'_> {
        let (id, vector) = self
            .table
            .slot_row(self.slots[index])
            .expect("a live slot of a table borrowed for the save");
        RowRef {
            id,
            vector,
            identity: self.identities.token_for(id).map(std::borrow::Cow::Owned),
        }
    }

    fn id(&self, index: usize) -> &str {
        self.table
            .slot_id(self.slots[index])
            .expect("a live slot of a table borrowed for the save")
    }

    fn identity(&self, index: usize) -> Option<std::borrow::Cow<'_, str>> {
        self.identities
            .token_for(self.id(index))
            .map(std::borrow::Cow::Owned)
    }

    fn width(&self, _index: usize) -> usize {
        self.table.dim()
    }

    fn halves(&self, index: usize) -> Option<&[u16]> {
        self.table.slot_halves(self.slots[index])
    }
}

#[cfg(test)]
mod tests;
