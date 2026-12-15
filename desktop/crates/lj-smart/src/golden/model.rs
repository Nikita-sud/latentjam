// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The golden's records, field for field, and their strict readers: one line of
//! `out/scenarios.jsonl`, `out/calls.jsonl`, `out/queues.jsonl`, `out/traces.jsonl`, and of the
//! inputs' `library.jsonl`, `smart_history_events.jsonl` and `listen_events.jsonl`.
//!
//! Field names follow the files (camelCase there, snake_case here). Kotlin `Float`s are `f32`
//! taken from their bits; ids are strings.

use std::sync::Arc;

use lj_history::types::{ListenEvent, ListenOrigin, ListenStart, PickSurface, TrackId};

use super::json::{value, Json, JsonError, Obj};
use crate::chain::SmartEngineConfig;

/// `files.<kind>` of a scenario: one vector file the engine read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRef {
    /// Relative to the golden folder.
    pub path: String,
    /// The LJIX model version.
    pub version: String,
    /// The file's size.
    pub bytes: i64,
    /// Its SHA-256, lowercase hex.
    pub sha256: String,
}

impl FileRef {
    fn read(mut o: Obj) -> Result<FileRef, JsonError> {
        let r = FileRef {
            path: o.string("path")?,
            version: o.string("version")?,
            bytes: o.int("bytes")?,
            sha256: o.string("sha256")?,
        };
        o.finish()?;
        Ok(r)
    }
}

/// `files`: the four vector files (Engine B text absent in some scenarios).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioFiles {
    /// `audio`: LJIX v3, float32 rows the engine keeps as halves.
    pub audio: FileRef,
    /// `energy`: one float per row.
    pub energy: FileRef,
    /// `text`: 384 floats per row, kept float32.
    pub text: FileRef,
    /// `engineBText`: artist-free text rows, kept as halves; `None` when the engine had none.
    pub engine_b_text: Option<FileRef>,
}

impl ScenarioFiles {
    /// Every file, in the order above.
    pub fn all(&self) -> Vec<&FileRef> {
        let mut v = vec![&self.audio, &self.energy, &self.text];
        if let Some(b) = &self.engine_b_text {
            v.push(b);
        }
        v
    }
}

/// `loadedRows`: rows the engine loaded from each vector file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadedRows {
    /// `audio`.
    pub audio: i64,
    /// `text`.
    pub text: i64,
    /// `engineBText`.
    pub engine_b_text: i64,
}

/// `history`: the listening history files of the scenario (all `None` without a history).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryRefs {
    /// `log`: the raw v4 history log.
    pub log: Option<String>,
    /// `listenEvents`: the parsed `ListenEvent`s (PersonalModel's input).
    pub listen_events: Option<String>,
    /// `smartEvents`: the `SmartHistoryEvent`s `smartHistoryFor` hands the engine.
    pub smart_events: Option<String>,
    /// `smartEventCount`.
    pub smart_event_count: i64,
}

/// One of `playlists`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistRecord {
    /// `name`.
    pub name: String,
    /// `trackIds`, in playlist order.
    pub track_ids: Vec<String>,
    /// `includeInSmart`: marked "Keep together in SMART" (a companion group).
    pub include_in_smart: bool,
}

/// How a scenario drives the engine (`settings.kind` and its own fields).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScenarioKind {
    /// `"smartQueue"`: planned starts of each length.
    SmartQueue {
        /// `lengths`.
        lengths: Vec<i32>,
    },
    /// `"chooser"`: top-ups through `EngineNextTrackChooser`.
    Chooser {
        /// `personalLayers`: "Learn from my habits".
        personal_layers: bool,
        /// `useFavourites`.
        use_favourites: bool,
        /// `chainLength` (12).
        chain_length: i32,
        /// `recentWindow` (10).
        recent_window: i32,
        /// `hops`: picks served per queue.
        hops: i32,
        /// `presses`: queues per seed.
        presses: i32,
        /// `pressGapMs`: the clock's advance per press.
        press_gap_ms: i64,
    },
}

/// `settings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScenarioSettings {
    /// `artistVarietyLevel`.
    pub artist_variety_level: i32,
    /// `artistRunPenalty`, its float bits.
    pub artist_run_penalty_bits: u32,
    /// `engineBText`.
    pub engine_b_text: bool,
    /// `markFirstPlaylist`.
    pub mark_first_playlist: bool,
    /// `kind` and its fields.
    pub kind: ScenarioKind,
}

impl ScenarioSettings {
    fn read(mut o: Obj) -> Result<ScenarioSettings, JsonError> {
        let artist_variety_level = o.int32("artistVarietyLevel")?;
        let artist_run_penalty_bits = o.float("artistRunPenalty")?.to_bits();
        let engine_b_text = o.boolean("engineBText")?;
        let mark_first_playlist = o.boolean("markFirstPlaylist")?;
        let kind_name = o.string("kind")?;
        let kind = match kind_name.as_str() {
            "smartQueue" => ScenarioKind::SmartQueue {
                lengths: o.with("lengths", |v, p| value::list(v, p, value::int32))?,
            },
            "chooser" => ScenarioKind::Chooser {
                personal_layers: o.boolean("personalLayers")?,
                use_favourites: o.boolean("useFavourites")?,
                chain_length: o.int32("chainLength")?,
                recent_window: o.int32("recentWindow")?,
                hops: o.int32("hops")?,
                presses: o.int32("presses")?,
                press_gap_ms: o.int("pressGapMs")?,
            },
            other => {
                return Err(JsonError {
                    path: o.path_of("kind"),
                    message: format!("unknown kind {other:?}"),
                })
            }
        };
        o.finish()?;
        Ok(ScenarioSettings {
            artist_variety_level,
            artist_run_penalty_bits,
            engine_b_text,
            mark_first_playlist,
            kind,
        })
    }

    /// `artistRunPenalty`.
    pub fn artist_run_penalty(&self) -> f32 {
        f32::from_bits(self.artist_run_penalty_bits)
    }
}

/// One line of `out/scenarios.jsonl`: one fresh engine.
#[derive(Debug, Clone, PartialEq)]
pub struct Scenario {
    /// `scenario`: `family/variant/library[/...]`.
    pub scenario: String,
    /// `engine`: `E001`...
    pub engine: String,
    /// `library`: the input folder's name.
    pub library: String,
    /// `variant`: `empty`, `full` or `meta`.
    pub variant: String,
    /// `libraryFile`: the `library.jsonl` the engine was given (relative path).
    pub library_file: String,
    /// `libraryRows`.
    pub library_rows: i64,
    /// `files`.
    pub files: ScenarioFiles,
    /// `loadedRows`.
    pub loaded_rows: LoadedRows,
    /// `history`.
    pub history: HistoryRefs,
    /// `favourites`.
    pub favourites: Vec<String>,
    /// `playlists`.
    pub playlists: Vec<PlaylistRecord>,
    /// `companionGroups`: the marked playlists' tracks.
    pub companion_groups: Vec<Vec<String>>,
    /// `personalPlaylists`: the unmarked playlists' tracks.
    pub personal_playlists: Vec<Vec<String>>,
    /// `clockMs`: the engine's clock at the start.
    pub clock_ms: i64,
    /// `timeZone`.
    pub time_zone: String,
    /// `settings`.
    pub settings: ScenarioSettings,
    /// `engineConfig`: the full `SmartEngineConfig`, floats from their bits.
    pub engine_config: SmartEngineConfig,
}

impl Scenario {
    /// The family as the README's table groups it (`tools/summarize.py`): the first two parts of
    /// [`Self::scenario`] (`start/empty`), except `variety/<level>/<start|topup>/...`, which
    /// groups across levels as `variety/<start|topup>`.
    pub fn family(&self) -> String {
        let parts: Vec<&str> = self.scenario.split('/').collect();
        if parts.first() == Some(&"variety") {
            format!("variety/{}", parts.get(2).copied().unwrap_or(""))
        } else {
            parts.iter().take(2).copied().collect::<Vec<_>>().join("/")
        }
    }

    /// Reads one line.
    pub fn read(v: Json) -> Result<Scenario, JsonError> {
        let mut o = Obj::new(v, "scenario")?;
        let scenario = o.string("scenario")?;
        let engine = o.string("engine")?;
        let library = o.string("library")?;
        let variant = o.string("variant")?;
        let library_file = o.string("libraryFile")?;
        let library_rows = o.int("libraryRows")?;
        let mut f = o.obj("files")?;
        let files = ScenarioFiles {
            audio: FileRef::read(f.obj("audio")?)?,
            energy: FileRef::read(f.obj("energy")?)?,
            text: FileRef::read(f.obj("text")?)?,
            engine_b_text: f.opt_obj("engineBText")?.map(FileRef::read).transpose()?,
        };
        f.finish()?;
        let mut l = o.obj("loadedRows")?;
        let loaded_rows = LoadedRows {
            audio: l.int("audio")?,
            text: l.int("text")?,
            engine_b_text: l.int("engineBText")?,
        };
        l.finish()?;
        let mut h = o.obj("history")?;
        let history = HistoryRefs {
            log: h.opt_string("log")?,
            listen_events: h.opt_string("listenEvents")?,
            smart_events: h.opt_string("smartEvents")?,
            smart_event_count: h.int("smartEventCount")?,
        };
        h.finish()?;
        let favourites = o.string_list("favourites")?;
        let playlists = o.with("playlists", |v, p| {
            value::list(v, p, |item, path| {
                let mut po = Obj::new(item, path)?;
                let r = PlaylistRecord {
                    name: po.string("name")?,
                    track_ids: po.string_list("trackIds")?,
                    include_in_smart: po.boolean("includeInSmart")?,
                };
                po.finish()?;
                Ok(r)
            })
        })?;
        let companion_groups = o.string_lists("companionGroups")?;
        let personal_playlists = o.string_lists("personalPlaylists")?;
        let clock_ms = o.int("clockMs")?;
        let time_zone = o.string("timeZone")?;
        let settings = ScenarioSettings::read(o.obj("settings")?)?;
        let engine_config = read_engine_config(o.obj("engineConfig")?)?;
        o.finish()?;
        Ok(Scenario {
            scenario,
            engine,
            library,
            variant,
            library_file,
            library_rows,
            files,
            loaded_rows,
            history,
            favourites,
            playlists,
            companion_groups,
            personal_playlists,
            clock_ms,
            time_zone,
            settings,
            engine_config,
        })
    }
}

/// `engineConfig`: every `SmartEngineConfig` field, by its Kotlin name.
fn read_engine_config(mut o: Obj) -> Result<SmartEngineConfig, JsonError> {
    let floats = |v: Json, p: &str| value::list(v, p, value::float);
    let opt_floats = |v: Json, p: &str| match v {
        Json::Null => Ok(None),
        other => floats(other, p).map(Some),
    };
    let c = SmartEngineConfig {
        embedding_dim: o.int32("embeddingDim")?,
        model_locator: o.opt_string("modelLocator")?,
        model_version: o.string("modelVersion")?,
        typicality_weight: o.float("typicalityWeight")?,
        continue_after_exhaustion: o.boolean("continueAfterExhaustion")?,
        judged_scoring: o.boolean("judgedScoring")?,
        artist_run_penalty: o.float("artistRunPenalty")?,
        queue_class_penalty: o.float("queueClassPenalty")?,
        judged_correction: o.boolean("judgedCorrection")?,
        correction_weights: o.with("correctionWeights", opt_floats)?,
        artist_sets: o.boolean("artistSets")?,
        theme_weights: o.with("themeWeights", opt_floats)?,
        theme_slots: o.int32("themeSlots")?,
        theme_bonus: o.float("themeBonus")?,
        background_hub: o.boolean("backgroundHub")?,
        engine_b: o.boolean("engineB")?,
    };
    o.finish()?;
    Ok(c)
}

/// `kind` of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallKind {
    /// `smartQueue`: a planned start.
    SmartQueue,
    /// `continueSmartQueue`: a top-up.
    ContinueSmartQueue,
}

/// `via` of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Via {
    /// `direct`: the call as `ForYouPlayback` makes it.
    Direct,
    /// `chooser`: through `EngineNextTrackChooser`.
    Chooser,
}

/// `library` of a call: the library in `library.jsonl` order minus `excluded`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibrarySelection {
    /// `base`: always `"all"` (the scenario's whole library file).
    pub base: String,
    /// `excluded`: ids left out (everything queued).
    pub excluded: Vec<String>,
    /// `count`: rows handed to the engine.
    pub count: i64,
}

/// `history.current`: the event of the track playing as the call is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentEvent {
    /// `trackId` (the seed).
    pub track_id: String,
    /// `startedAtMs`.
    pub started_at_ms: i64,
}

/// `history` of a call: the base file's events, then the current event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallHistory {
    /// `base`: the `smart_history_events.jsonl` the events come from, `None` for none.
    pub base: Option<String>,
    /// `baseCount`.
    pub base_count: i64,
    /// `current`.
    pub current: CurrentEvent,
}

/// `RecencyMode` (`PersonalModel.kt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecencyMode {
    /// `NOVELTY`.
    Novelty,
    /// `CREDIT`.
    Credit,
}

/// `personal`: the call's `PersonalInputs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonalInputs {
    /// `hearts`: the favourites.
    pub hearts: Vec<String>,
    /// `playlists`: the unmarked playlists.
    pub playlists: Vec<Vec<String>>,
    /// `recency`.
    pub recency: RecencyMode,
    /// `artistTerm`.
    pub artist_term: bool,
    /// `modelNowMs`: the personal model's clock.
    pub model_now_ms: i64,
}

/// How the engine labelled its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueueLabel {
    /// `audio-geometry`: the chain.
    AudioGeometry,
    /// `metadata`: `MetadataFallbackQueue`.
    Metadata,
    /// `metadata-seed-unanalysed`: the seed's embed failed, so the fallback answered.
    MetadataSeedUnanalysed,
}

impl QueueLabel {
    /// The label as written.
    pub fn name(self) -> &'static str {
        match self {
            QueueLabel::AudioGeometry => "audio-geometry",
            QueueLabel::Metadata => "metadata",
            QueueLabel::MetadataSeedUnanalysed => "metadata-seed-unanalysed",
        }
    }
}

/// `out` of a call: what the engine returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallOutput {
    /// `ids`, in queue order.
    pub ids: Vec<String>,
    /// `label`.
    pub label: QueueLabel,
    /// `engineB`: whether the snapshot ran Engine B; `None` for metadata answers.
    pub engine_b: Option<bool>,
    /// `personalChanged`: the picks the personal term changed; `None` without personal inputs.
    pub personal_changed: Option<Vec<String>>,
}

/// One line of `out/calls.jsonl`: one engine call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    /// `scenario`.
    pub scenario: String,
    /// `engine`.
    pub engine: String,
    /// `seq`: global execution order.
    pub seq: i64,
    /// `kind`.
    pub kind: CallKind,
    /// `via`.
    pub via: Via,
    /// `seed`.
    pub seed: String,
    /// `length`.
    pub length: i32,
    /// `library`.
    pub library: LibrarySelection,
    /// `history`.
    pub history: CallHistory,
    /// `companionGroups`.
    pub companion_groups: Vec<Vec<String>>,
    /// `precedingTrackIds`: the queue before the seed (top-ups only).
    pub preceding_track_ids: Option<Vec<String>>,
    /// `personal`.
    pub personal: Option<PersonalInputs>,
    /// `clockMs`.
    pub clock_ms: i64,
    /// `traced`: whether the trace hook was attached.
    pub traced: bool,
    /// `seedEmbedAttempts`: embeds the call attempted for its seed.
    pub seed_embed_attempts: i32,
    /// `out`.
    pub out: CallOutput,
}

impl Call {
    /// Reads one line.
    pub fn read(v: Json) -> Result<Call, JsonError> {
        let mut o = Obj::new(v, "call")?;
        let scenario = o.string("scenario")?;
        let engine = o.string("engine")?;
        let seq = o.int("seq")?;
        let kind = match o.string("kind")?.as_str() {
            "smartQueue" => CallKind::SmartQueue,
            "continueSmartQueue" => CallKind::ContinueSmartQueue,
            other => return bad(&o, "kind", other),
        };
        let via = match o.string("via")?.as_str() {
            "direct" => Via::Direct,
            "chooser" => Via::Chooser,
            other => return bad(&o, "via", other),
        };
        let seed = o.string("seed")?;
        let length = o.int32("length")?;
        let mut l = o.obj("library")?;
        let library = LibrarySelection {
            base: l.string("base")?,
            excluded: l.string_list("excluded")?,
            count: l.int("count")?,
        };
        l.finish()?;
        let mut h = o.obj("history")?;
        let base = h.opt_string("base")?;
        let base_count = h.int("baseCount")?;
        let mut c = h.obj("current")?;
        let current = CurrentEvent {
            track_id: c.string("trackId")?,
            started_at_ms: c.int("startedAtMs")?,
        };
        c.finish()?;
        h.finish()?;
        let history = CallHistory {
            base,
            base_count,
            current,
        };
        let companion_groups = o.string_lists("companionGroups")?;
        let preceding_track_ids = o.with("precedingTrackIds", |v, p| match v {
            Json::Null => Ok(None),
            other => value::string_list(other, p).map(Some),
        })?;
        let personal = match o.opt_obj("personal")? {
            None => None,
            Some(mut p) => {
                let hearts = p.string_list("hearts")?;
                let playlists = p.string_lists("playlists")?;
                let recency = match p.string("recency")?.as_str() {
                    "NOVELTY" => RecencyMode::Novelty,
                    "CREDIT" => RecencyMode::Credit,
                    other => return bad(&p, "recency", other),
                };
                let r = PersonalInputs {
                    hearts,
                    playlists,
                    recency,
                    artist_term: p.boolean("artistTerm")?,
                    model_now_ms: p.int("modelNowMs")?,
                };
                p.finish()?;
                Some(r)
            }
        };
        let clock_ms = o.int("clockMs")?;
        let traced = o.boolean("traced")?;
        let seed_embed_attempts = o.int32("seedEmbedAttempts")?;
        let mut out = o.obj("out")?;
        let ids = out.string_list("ids")?;
        let label = match out.string("label")?.as_str() {
            "audio-geometry" => QueueLabel::AudioGeometry,
            "metadata" => QueueLabel::Metadata,
            "metadata-seed-unanalysed" => QueueLabel::MetadataSeedUnanalysed,
            other => return bad(&out, "label", other),
        };
        let engine_b = out.opt_boolean("engineB")?;
        let personal_changed = out.with("personalChanged", |v, p| match v {
            Json::Null => Ok(None),
            other => value::string_list(other, p).map(Some),
        })?;
        out.finish()?;
        o.finish()?;
        Ok(Call {
            scenario,
            engine,
            seq,
            kind,
            via,
            seed,
            length,
            library,
            history,
            companion_groups,
            preceding_track_ids,
            personal,
            clock_ms,
            traced,
            seed_embed_attempts,
            out: CallOutput {
                ids,
                label,
                engine_b,
                personal_changed,
            },
        })
    }
}

fn bad<T>(o: &Obj, field: &str, found: &str) -> Result<T, JsonError> {
    Err(JsonError {
        path: o.path_of(field),
        message: format!("unknown value {found:?}"),
    })
}

/// One of a queue's `picks`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuePick {
    /// `id`.
    pub id: String,
    /// `planPosition`: 1 is the first track of its plan.
    pub plan_position: i32,
    /// `plannedBy`: the call `seq` that planned it, on a plan's first pick only.
    pub planned_by: Option<i64>,
}

/// One line of `out/queues.jsonl`: a chooser queue (seed, press) and its served picks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Queue {
    /// `scenario`.
    pub scenario: String,
    /// `engine`.
    pub engine: String,
    /// `seed`.
    pub seed: String,
    /// `press`: 0-based.
    pub press: i32,
    /// `clockMs`.
    pub clock_ms: i64,
    /// `picks`.
    pub picks: Vec<QueuePick>,
    /// `stopped`: why the queue ended (`hops`).
    pub stopped: String,
}

impl Queue {
    /// Reads one line.
    pub fn read(v: Json) -> Result<Queue, JsonError> {
        let mut o = Obj::new(v, "queue")?;
        let q = Queue {
            scenario: o.string("scenario")?,
            engine: o.string("engine")?,
            seed: o.string("seed")?,
            press: o.int32("press")?,
            clock_ms: o.int("clockMs")?,
            picks: o.with("picks", |v, p| {
                value::list(v, p, |item, path| {
                    let mut po = Obj::new(item, path)?;
                    let r = QueuePick {
                        id: po.string("id")?,
                        plan_position: po.int32("planPosition")?,
                        planned_by: po.opt_int("plannedBy")?,
                    };
                    po.finish()?;
                    Ok(r)
                })
            })?,
            stopped: o.string("stopped")?,
        };
        o.finish()?;
        Ok(q)
    }
}

/// One candidate of a traced hop: `[id, score, correction, 12 Rerank features]`, rounded to 1e-4
/// by the hook (kept as the decimals written).
#[derive(Debug, Clone, PartialEq)]
pub struct TraceCandidate {
    /// The candidate.
    pub id: String,
    /// Its score.
    pub score: f64,
    /// The learned correction (0 in production).
    pub correction: f64,
    /// The 12 `Rerank` features, in `Rerank` order.
    pub features: [f64; 12],
}

/// One line of `out/traces.jsonl`: one pick of a traced call.
#[derive(Debug, Clone, PartialEq)]
pub struct Trace {
    /// `scenario`.
    pub scenario: String,
    /// `engine`.
    pub engine: String,
    /// `seq`: the call.
    pub seq: i64,
    /// `trace.seed`.
    pub seed: String,
    /// `trace.pick`.
    pub pick: String,
    /// `trace.position`: the pick's index in the chain before journey ordering.
    pub position: i32,
    /// `trace.candidates`.
    pub candidates: Vec<TraceCandidate>,
}

impl Trace {
    /// Reads one line.
    pub fn read(v: Json) -> Result<Trace, JsonError> {
        let mut o = Obj::new(v, "trace")?;
        let scenario = o.string("scenario")?;
        let engine = o.string("engine")?;
        let seq = o.int("seq")?;
        let mut t = o.obj("trace")?;
        let seed = t.string("seed")?;
        let pick = t.string("pick")?;
        let position = t.int32("position")?;
        let candidates = t.with("candidates", |v, p| {
            value::list(v, p, |item, path| {
                let items = value::array(item, path)?;
                if items.len() != 15 {
                    return Err(JsonError {
                        path: path.to_string(),
                        message: format!("expected 15 entries, found {}", items.len()),
                    });
                }
                let mut it = items.into_iter();
                let id = value::string(it.next().unwrap_or(Json::Null), &format!("{path}[0]"))?;
                let mut numbers = [0f64; 14];
                for (k, n) in it.enumerate() {
                    numbers[k] = value::number(n, &format!("{path}[{}]", k + 1))?;
                }
                let mut features = [0f64; 12];
                features.copy_from_slice(&numbers[2..]);
                Ok(TraceCandidate {
                    id,
                    score: numbers[0],
                    correction: numbers[1],
                    features,
                })
            })
        })?;
        t.finish()?;
        o.finish()?;
        Ok(Trace {
            scenario,
            engine,
            seq,
            seed,
            pick,
            position,
            candidates,
        })
    }
}

/// One row of `library.jsonl`: the `TrackDescriptor` the engine was given (`TrackTypes.kt`),
/// every field.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackDescriptor {
    /// `id`.
    pub id: String,
    /// `title`.
    pub title: Option<String>,
    /// `artist`: the display credit.
    pub artist: Option<String>,
    /// `album`.
    pub album: Option<String>,
    /// `genre`.
    pub genre: Option<String>,
    /// `durationMs`.
    pub duration_ms: Option<i64>,
    /// `audioUri`.
    pub audio_uri: Option<String>,
    /// `artworkUri`.
    pub artwork_uri: Option<String>,
    /// `addedAtMs`.
    pub added_at_ms: Option<i64>,
    /// `folderPath`.
    pub folder_path: Option<String>,
    /// `year`.
    pub year: Option<i32>,
    /// `energy`.
    pub energy: Option<f32>,
    /// `sourceRevision`.
    pub source_revision: Option<String>,
    /// `artists`: credited individuals from the file's own tags.
    pub artists: Vec<String>,
    /// `originalYear`.
    pub original_year: Option<i32>,
    /// `sizeBytes`.
    pub size_bytes: Option<i64>,
    /// `fileName`.
    pub file_name: Option<String>,
    /// `language`.
    pub language: Option<String>,
    /// `trackNumber`.
    pub track_number: Option<i32>,
    /// `discNumber`.
    pub disc_number: Option<i32>,
    /// `albumArtist`.
    pub album_artist: Option<String>,
    /// `albumArtworkUri`.
    pub album_artwork_uri: Option<String>,
    /// `storageVolume`.
    pub storage_volume: Option<String>,
    /// `modifiedAtMs`.
    pub modified_at_ms: Option<i64>,
    /// `scannerAlbum`.
    pub scanner_album: Option<String>,
}

impl TrackDescriptor {
    /// `rankingAlbum`: `scannerAlbum ?: album`.
    pub fn ranking_album(&self) -> Option<&str> {
        self.scanner_album.as_deref().or(self.album.as_deref())
    }

    /// Reads one line; the written `rankingAlbum` must equal [`Self::ranking_album`].
    pub fn read(v: Json) -> Result<TrackDescriptor, JsonError> {
        let mut o = Obj::new(v, "track")?;
        let t = TrackDescriptor {
            id: o.string("id")?,
            title: o.opt_string("title")?,
            artist: o.opt_string("artist")?,
            album: o.opt_string("album")?,
            genre: o.opt_string("genre")?,
            duration_ms: o.opt_int("durationMs")?,
            audio_uri: o.opt_string("audioUri")?,
            artwork_uri: o.opt_string("artworkUri")?,
            added_at_ms: o.opt_int("addedAtMs")?,
            folder_path: o.opt_string("folderPath")?,
            year: o.opt_int32("year")?,
            energy: o.opt_float("energy")?,
            source_revision: o.opt_string("sourceRevision")?,
            artists: o.string_list("artists")?,
            original_year: o.opt_int32("originalYear")?,
            size_bytes: o.opt_int("sizeBytes")?,
            file_name: o.opt_string("fileName")?,
            language: o.opt_string("language")?,
            track_number: o.opt_int32("trackNumber")?,
            disc_number: o.opt_int32("discNumber")?,
            album_artist: o.opt_string("albumArtist")?,
            album_artwork_uri: o.opt_string("albumArtworkUri")?,
            storage_volume: o.opt_string("storageVolume")?,
            modified_at_ms: o.opt_int("modifiedAtMs")?,
            scanner_album: o.opt_string("scannerAlbum")?,
        };
        let ranking = o.opt_string("rankingAlbum")?;
        o.finish()?;
        if ranking.as_deref() != t.ranking_album() {
            return Err(JsonError {
                path: format!("track {}.rankingAlbum", t.id),
                message: format!(
                    "{ranking:?} is not scannerAlbum ?: album ({:?})",
                    t.ranking_album()
                ),
            });
        }
        Ok(t)
    }
}

/// `SmartHistoryEvent` (`TrackTypes.kt`): one listening observation as the engine sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct SmartHistoryEvent {
    /// `trackId`.
    pub track_id: String,
    /// `startedAtMs`.
    pub started_at_ms: i64,
    /// `playedFraction`.
    pub played_fraction: f32,
    /// `completed`.
    pub completed: bool,
    /// `skipped`.
    pub skipped: bool,
}

impl SmartHistoryEvent {
    /// Reads one line of `smart_history_events.jsonl`.
    pub fn read(v: Json) -> Result<SmartHistoryEvent, JsonError> {
        let mut o = Obj::new(v, "event")?;
        let e = SmartHistoryEvent {
            track_id: o.string("trackId")?,
            started_at_ms: o.int("startedAtMs")?,
            played_fraction: o.float("playedFraction")?,
            completed: o.boolean("completed")?,
            skipped: o.boolean("skipped")?,
        };
        o.finish()?;
        Ok(e)
    }
}

/// Reads one line of `listen_events.jsonl` as `lj_history`'s `ListenEvent` (`HistoryTypes.kt`).
/// A start or pick surface this reader does not know is an error (the app would read it as
/// unknown; here it means the format moved).
pub fn read_listen_event(v: Json) -> Result<ListenEvent, JsonError> {
    let mut o = Obj::new(v, "listen")?;
    let track_id = o.string("trackId")?;
    let started_at_ms = o.int("startedAtMs")?;
    let played_ms = o.int("playedMs")?;
    let track_duration_ms = o.opt_int("trackDurationMs")?;
    let completed = o.boolean("completed")?;
    let skipped = o.boolean("skipped")?;
    let shuffle_mode = o.opt_string("shuffleMode")?;
    let listened_ms = o.opt_int("listenedMs")?;
    let origin = match o.opt_obj("origin")? {
        None => None,
        Some(mut g) => {
            let start = match g.opt_string("start")? {
                None => None,
                Some(name) => match ListenStart::from_name(&name) {
                    Some(s) => Some(s),
                    None => return bad(&g, "start", &name),
                },
            };
            let smart_plan_position = g.opt_int32("smartPlanPosition")?;
            let parent_id = g.opt_string("parentId")?;
            let pick_surface = match g.opt_string("pickSurface")? {
                None => None,
                Some(name) => match PickSurface::from_name(&name) {
                    Some(s) => Some(s),
                    None => return bad(&g, "pickSurface", &name),
                },
            };
            let personal_changed = g.opt_boolean("personalChanged")?;
            g.finish()?;
            Some(ListenOrigin {
                start,
                smart_plan_position,
                parent_id: parent_id.map(|p| Arc::from(p.as_str())),
                pick_surface,
                personal_changed,
            })
        }
    };
    o.finish()?;
    Ok(ListenEvent {
        track_id: TrackId::new(track_id),
        started_at_ms,
        played_ms,
        track_duration_ms,
        completed,
        skipped,
        shuffle_mode: shuffle_mode.map(|s| Arc::from(s.as_str())),
        listened_ms,
        origin,
    })
}
