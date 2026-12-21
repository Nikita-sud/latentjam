// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The snapshot against the Kotlin engine's golden export (the folder `smart-golden-2026-12-15`,
//! read from `LJ_SMART_GOLDEN` or else from `Documents/LJ` in the home folder; the test passes
//! without checking anything when it is absent).
//!
//! For each stand library it loads the stored rows as the production engine does (audio and Engine B
//! rows rounded to half, trusted text kept as floats, stored energies ranked), builds the press
//! snapshot, and checks the four trace features that depend only on this layer: the centred audio
//! cosine to the previous pick and to the seed, and the centred trusted-text cosine to the previous
//! pick and to the seed. The traces are rounded to 1e-4 by the export, so a value matches when it
//! is within half a unit of that rounding.

#![allow(clippy::needless_range_loop)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use lj_analysis::identity::{audio_vector_identity, IdentityDigests};
use lj_analysis::index::VectorTable;
use lj_analysis::store::{FileStore, IndexStore, StoredRow};
use lj_smart::snapshot::engine::{build_press_snapshot, snapshot_rows, PressInputs};
use lj_smart::snapshot::{AudioRow, Portable, SmartSnapshot, SmartTrack, AUDIO_DIM, TEXT_DIM};

const AUDIO_VERSION: &str = "mnv4-960-clean-a0-fma-v1-p50q4aq";
const ENERGY_VERSION: &str = "semantic-energy-v1-mnv4-960-clean-a0-fma-v1-p50q4aq";
const TEXT_VERSION: &str = "student-s256x3m-emb4-int8-trusted-v1";
const ENGINE_B_VERSION: &str = "student-s256x3m-emb4-int8-trusted-v1-b";

// Candidate layout: [id, score, correction, 12 features].
const AUDIO_PREVIOUS: usize = 3;
const AUDIO_SEED: usize = 5;
const TEXT_PREVIOUS: usize = 9;
const TEXT_SEED: usize = 10;

fn golden_dir() -> Option<PathBuf> {
    let dir = match std::env::var_os("LJ_SMART_GOLDEN") {
        Some(dir) => PathBuf::from(dir),
        None => {
            PathBuf::from(std::env::var_os("HOME")?).join("Documents/LJ/smart-golden-2026-12-15")
        }
    };
    dir.join("out/traces.jsonl").is_file().then_some(dir)
}

// ----------------------------------------------------------------------- a small JSON reader

#[derive(Debug, Clone)]
enum Json {
    Null,
    Bool,
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(fields) => fields.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    fn num(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }
    fn arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn parse(text: &str) -> Json {
        let mut r = Reader {
            b: text.as_bytes(),
            at: 0,
        };
        r.value()
    }
    fn ws(&mut self) {
        while self.at < self.b.len() && self.b[self.at].is_ascii_whitespace() {
            self.at += 1;
        }
    }
    fn value(&mut self) -> Json {
        self.ws();
        match self.b[self.at] {
            b'{' => {
                self.at += 1;
                let mut fields = Vec::new();
                loop {
                    self.ws();
                    if self.b[self.at] == b'}' {
                        self.at += 1;
                        return Json::Obj(fields);
                    }
                    let Json::Str(key) = self.value() else {
                        panic!("object key")
                    };
                    self.ws();
                    assert_eq!(self.b[self.at], b':');
                    self.at += 1;
                    fields.push((key, self.value()));
                    self.ws();
                    if self.b[self.at] == b',' {
                        self.at += 1;
                    }
                }
            }
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.ws();
                    if self.b[self.at] == b']' {
                        self.at += 1;
                        return Json::Arr(items);
                    }
                    items.push(self.value());
                    self.ws();
                    if self.b[self.at] == b',' {
                        self.at += 1;
                    }
                }
            }
            b'"' => {
                self.at += 1;
                let mut out = Vec::new();
                loop {
                    let c = self.b[self.at];
                    self.at += 1;
                    match c {
                        b'"' => return Json::Str(String::from_utf8(out).unwrap()),
                        b'\\' => {
                            let e = self.b[self.at];
                            self.at += 1;
                            match e {
                                b'n' => out.push(b'\n'),
                                b't' => out.push(b'\t'),
                                b'r' => out.push(b'\r'),
                                b'b' => out.push(8),
                                b'f' => out.push(12),
                                b'u' => {
                                    let hex =
                                        std::str::from_utf8(&self.b[self.at..self.at + 4]).unwrap();
                                    self.at += 4;
                                    let mut unit = u32::from_str_radix(hex, 16).unwrap();
                                    if (0xD800..0xDC00).contains(&unit) && self.b[self.at] == b'\\'
                                    {
                                        let low =
                                            std::str::from_utf8(&self.b[self.at + 2..self.at + 6])
                                                .unwrap();
                                        self.at += 6;
                                        let low = u32::from_str_radix(low, 16).unwrap();
                                        unit = 0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00);
                                    }
                                    let c = char::from_u32(unit).unwrap_or('\u{FFFD}');
                                    out.extend_from_slice(c.to_string().as_bytes());
                                }
                                other => out.push(other),
                            }
                        }
                        other => out.push(other),
                    }
                }
            }
            b't' => {
                self.at += 4;
                Json::Bool
            }
            b'f' => {
                self.at += 5;
                Json::Bool
            }
            b'n' => {
                self.at += 4;
                Json::Null
            }
            _ => {
                let start = self.at;
                while self.at < self.b.len()
                    && matches!(
                        self.b[self.at],
                        b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                    )
                {
                    self.at += 1;
                }
                Json::Num(
                    std::str::from_utf8(&self.b[start..self.at])
                        .unwrap()
                        .parse()
                        .unwrap(),
                )
            }
        }
    }
}

/// One library's traces by call (scenario, engine, seq).
type CallTraces = BTreeMap<(String, String, i64), Vec<Json>>;

// ------------------------------------------------------------------------------- the engine

fn load(dir: &Path, file: &str, version: &str) -> Vec<(String, Vec<f32>)> {
    load_rows(dir, file, version)
        .into_iter()
        .map(|r| (r.id, r.vector))
        .collect()
}

fn load_rows(dir: &Path, file: &str, version: &str) -> Vec<StoredRow> {
    let mut store = FileStore::new(dir, file, false);
    match store.load_snapshot(version) {
        Ok(Some(s)) => s.rows,
        other => panic!(
            "{} {file}: {:?}",
            dir.display(),
            other.map(|s| s.map(|s| s.rows.len()))
        ),
    }
}

/// The rows adopted into the engine's table (normalised; halves where the engine keeps halves).
fn table(rows: &[(String, Vec<f32>)], dim: usize, half: bool) -> HashMap<String, Vec<f32>> {
    let mut t = VectorTable::new(dim, half);
    for (id, v) in rows {
        let _ = t.upsert(id, v);
    }
    t.entries().map(|(id, v)| (id.to_string(), v)).collect()
}

struct Built {
    snapshot: SmartSnapshot,
    /// Reading and adopting the stored rows.
    load_seconds: f64,
    /// The press snapshot alone (rows, centring, typicality, hub penalty).
    build_seconds: f64,
}

fn build_library(dir: &Path) -> Built {
    let descriptors: Vec<Json> = std::fs::read_to_string(dir.join("library.jsonl"))
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(Reader::parse)
        .collect();
    let library: Vec<String> = descriptors
        .iter()
        .map(|d| d.get("id").and_then(Json::str).unwrap().to_string())
        .collect();
    let started = Instant::now();
    // synchronizeLibrary: a row whose stored identity is not the track's current audio identity is
    // dropped (as a changed file's).
    let stored_audio = load_rows(dir, "audio_index.ljix", AUDIO_VERSION);
    let mut identities = IdentityDigests::new();
    for row in &stored_audio {
        if let Some(identity) = &row.identity {
            identities.put_persisted(&row.id, identity);
        }
    }
    let current: HashMap<&str, String> = descriptors
        .iter()
        .map(|d| {
            let identity = audio_vector_identity(
                d.get("audioUri").and_then(Json::str),
                d.get("durationMs").and_then(Json::num).map(|n| n as i64),
                d.get("sourceRevision").and_then(Json::str),
            );
            (d.get("id").and_then(Json::str).unwrap(), identity)
        })
        .collect();
    let kept: Vec<(String, Vec<f32>)> = stored_audio
        .into_iter()
        .filter(|r| {
            current
                .get(r.id.as_str())
                .is_none_or(|i| identities.matches(&r.id, i))
        })
        .map(|r| (r.id, r.vector))
        .collect();
    let audio = table(&kept, AUDIO_DIM, true);
    let text = table(&load(dir, "text_index.ljix", TEXT_VERSION), TEXT_DIM, false);
    let engine_b = table(
        &load(dir, "engineb_text_index.ljix", ENGINE_B_VERSION),
        TEXT_DIM,
        true,
    );
    let stored: HashMap<String, f32> = load(dir, "energy.ljix", ENERGY_VERSION)
        .into_iter()
        .filter_map(|(id, v)| v.first().map(|&e| (id, e)))
        .collect();
    let known = library.iter().map(|id| {
        audio.get(id).map(|a| SmartTrack {
            text: text.get(id).map(Vec::as_slice),
            sem_text: engine_b.get(id).map(|v| AudioRow::Floats(v)),
            ..SmartTrack::new(id, a)
        })
    });
    let load_seconds = started.elapsed().as_secs_f64();
    let started = Instant::now();
    let rows = snapshot_rows(known, &[], &HashSet::new(), |_| None);
    let snapshot = build_press_snapshot::<()>(
        rows,
        PressInputs {
            semantics: &HashMap::new(),
            stored_energies: &stored,
            kernel: Arc::new(Portable),
            descriptor_key_of: None,
            descriptor_of: None,
            background_hub: false,
            audio_revision: 0,
            hub_cache: None,
            text_rows: None,
        },
    )
    .expect("a snapshot")
    .snapshot;
    Built {
        snapshot,
        load_seconds,
        build_seconds: started.elapsed().as_secs_f64(),
    }
}

#[derive(Default)]
struct Tally {
    checked: usize,
    off: usize,
    worst: f64,
    first_off: Option<String>,
}

impl Tally {
    fn check(&mut self, what: &str, ours: Option<f32>, golden: Option<f64>) {
        let (Some(ours), Some(golden)) = (ours, golden) else {
            return;
        };
        self.checked += 1;
        let diff = (f64::from(ours) - golden).abs();
        self.worst = self.worst.max(diff);
        if diff > 0.5e-4 + 1e-6 {
            self.off += 1;
            if self.first_off.is_none() {
                self.first_off = Some(format!("{what}: ours {ours} golden {golden}"));
            }
        }
    }
}

#[test]
fn snapshots_of_the_golden_libraries_reproduce_the_traced_cosines() {
    let Some(golden) = golden_dir() else {
        println!("golden export absent; nothing checked");
        return;
    };
    // The traces, grouped by library and by call (scenario, engine, seq), in pick order.
    let mut calls: BTreeMap<String, CallTraces> = BTreeMap::new();
    for line in std::fs::read_to_string(golden.join("out/traces.jsonl"))
        .unwrap()
        .lines()
    {
        if line.trim().is_empty() {
            continue;
        }
        let d = Reader::parse(line);
        let scenario = d.get("scenario").and_then(Json::str).unwrap().to_string();
        let library = scenario
            .split('/')
            .find(|p| p.starts_with('L'))
            .unwrap()
            .to_string();
        let key = (
            scenario,
            d.get("engine").and_then(Json::str).unwrap().to_string(),
            d.get("seq").and_then(Json::num).unwrap() as i64,
        );
        calls
            .entry(library)
            .or_default()
            .entry(key)
            .or_default()
            .push(d.get("trace").unwrap().clone());
    }

    let mut libraries: Vec<PathBuf> = std::fs::read_dir(golden.join("inputs"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.join("library.jsonl").is_file())
        .collect();
    libraries.sort();
    let mut total = Tally::default();
    for dir in &libraries {
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        let built = build_library(dir);
        let s = &built.snapshot;
        let mut tally = Tally::default();
        for traces in calls.get(&name).into_iter().flat_map(|c| c.values()) {
            let mut by_position: Vec<&Json> = traces.iter().collect();
            by_position.sort_by_key(|t| t.get("position").and_then(Json::num).unwrap() as i64);
            let mut previous: Option<String> = None;
            for trace in by_position {
                let seed = trace.get("seed").and_then(Json::str).unwrap();
                let seed_row = s.row_of(seed);
                let previous_row = s.row_of(previous.as_deref().unwrap_or(seed));
                for c in trace.get("candidates").and_then(Json::arr).unwrap() {
                    let c = c.arr().unwrap();
                    let row = s.row_of(c[0].str().unwrap());
                    let f = |i: usize| c.get(i).and_then(Json::num);
                    tally.check(
                        "audio previous",
                        Some(s.centered_cosine(previous_row, row)),
                        f(AUDIO_PREVIOUS),
                    );
                    tally.check(
                        "audio seed",
                        Some(s.centered_cosine(seed_row, row)),
                        f(AUDIO_SEED),
                    );
                    tally.check(
                        "text previous",
                        Some(s.text_cosine(previous_row, row).unwrap_or(0.0)),
                        f(TEXT_PREVIOUS),
                    );
                    tally.check(
                        "text seed",
                        Some(s.text_cosine(seed_row, row).unwrap_or(0.0)),
                        f(TEXT_SEED),
                    );
                }
                previous = trace.get("pick").and_then(Json::str).map(str::to_string);
            }
        }
        println!(
            "{name}: {} rows, loaded in {:.3} s, built in {:.3} s; {} traced values, {} off, worst {:.2e}{}",
            s.size(),
            built.load_seconds,
            built.build_seconds,
            tally.checked,
            tally.off,
            tally.worst,
            tally
                .first_off
                .as_deref()
                .map(|f| format!(" (first: {f})"))
                .unwrap_or_default(),
        );
        total.checked += tally.checked;
        total.off += tally.off;
        total.worst = total.worst.max(tally.worst);
        if total.first_off.is_none() {
            total.first_off = tally.first_off.map(|f| format!("{name} {f}"));
        }
    }
    println!(
        "all: {} traced values, {} off, worst {:.2e}",
        total.checked, total.off, total.worst
    );
    assert!(libraries.len() >= 16, "the export's 16 libraries");
    assert_eq!(0, total.off, "{}", total.first_off.unwrap_or_default());
}
