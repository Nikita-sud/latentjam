// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The personal layer against the Kotlin golden run (`smart-golden-2026-12-15`): the history
//! projection SMART read (`smartHistoryFor`), the playlist policy (personal playlists and
//! companion groups), the chooser's personal inputs (hearts, playlists, recency, model clock), and
//! a model build per history over the real library in Europe/Berlin. Which picks the personal
//! term changed (`out.personalChanged`) needs the whole chain and waits for its port.
//!
//! Skipped when the folder is absent; `LJ_SMART_GOLDEN` names another location.

mod personal_support;

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lj_history::history::{ListeningHistory, MemoryHistoryStore};
use lj_history::types::{ListenEvent, TrackId};
use lj_smart::personal::app::chooser_personal_inputs;
use lj_smart::personal::{
    smart_companion_memberships, smart_history_for, smart_personal_playlists, PersonalModelCache,
    SmartPlaylist, TrackDescriptor,
};
use personal_support::berlin_day;

// ---- A small JSON reader (the crate has no JSON dependency) ----

#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    /// The number's text, so integers keep every digit.
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> &Json {
        match self {
            Json::Obj(fields) => fields
                .iter()
                .find(|(k, _)| k == key)
                .map_or(&Json::Null, |(_, v)| v),
            _ => &Json::Null,
        }
    }

    fn str(&self) -> &str {
        match self {
            Json::Str(s) => s,
            other => panic!("not a string: {other:?}"),
        }
    }

    fn opt_str(&self) -> Option<String> {
        match self {
            Json::Str(s) => Some(s.clone()),
            _ => None,
        }
    }

    fn i64(&self) -> i64 {
        match self {
            Json::Num(n) => n.parse().unwrap_or_else(|_| panic!("not an integer: {n}")),
            other => panic!("not a number: {other:?}"),
        }
    }

    fn opt_i64(&self) -> Option<i64> {
        match self {
            Json::Num(n) => n.parse().ok(),
            _ => None,
        }
    }

    fn bool(&self) -> bool {
        match self {
            Json::Bool(b) => *b,
            other => panic!("not a bool: {other:?}"),
        }
    }

    fn arr(&self) -> &[Json] {
        match self {
            Json::Arr(items) => items,
            Json::Null => &[],
            other => panic!("not an array: {other:?}"),
        }
    }

    fn strings(&self) -> Vec<String> {
        self.arr().iter().map(|s| s.str().to_string()).collect()
    }

    fn is_null(&self) -> bool {
        matches!(self, Json::Null)
    }
}

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn parse(text: &str) -> Json {
        let mut r = Reader {
            s: text.as_bytes(),
            i: 0,
        };
        let v = r.value();
        r.ws();
        assert_eq!(r.i, r.s.len(), "trailing text");
        v
    }

    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) {
        self.ws();
        assert_eq!(self.s[self.i], c, "at {}", self.i);
        self.i += 1;
    }

    fn value(&mut self) -> Json {
        self.ws();
        match self.s[self.i] {
            b'n' => {
                self.i += 4;
                Json::Null
            }
            b't' => {
                self.i += 4;
                Json::Bool(true)
            }
            b'f' => {
                self.i += 5;
                Json::Bool(false)
            }
            b'"' => Json::Str(self.string()),
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.s[self.i] == b']' {
                    self.i += 1;
                    return Json::Arr(items);
                }
                loop {
                    items.push(self.value());
                    self.ws();
                    let c = self.s[self.i];
                    self.i += 1;
                    if c == b']' {
                        return Json::Arr(items);
                    }
                    assert_eq!(c, b',');
                }
            }
            b'{' => {
                self.i += 1;
                let mut fields = Vec::new();
                self.ws();
                if self.s[self.i] == b'}' {
                    self.i += 1;
                    return Json::Obj(fields);
                }
                loop {
                    self.ws();
                    let k = self.string();
                    self.eat(b':');
                    fields.push((k, self.value()));
                    self.ws();
                    let c = self.s[self.i];
                    self.i += 1;
                    if c == b'}' {
                        return Json::Obj(fields);
                    }
                    assert_eq!(c, b',');
                }
            }
            _ => {
                let start = self.i;
                while self.i < self.s.len() && b"+-0123456789.eE".contains(&self.s[self.i]) {
                    self.i += 1;
                }
                Json::Num(String::from_utf8(self.s[start..self.i].to_vec()).unwrap())
            }
        }
    }

    fn string(&mut self) -> String {
        assert_eq!(self.s[self.i], b'"');
        self.i += 1;
        let mut units: Vec<u16> = Vec::new();
        let mut raw: Vec<u8> = Vec::new();
        let flush = |raw: &mut Vec<u8>, units: &mut Vec<u16>| {
            units.extend(std::str::from_utf8(raw).unwrap().encode_utf16());
            raw.clear();
        };
        loop {
            let c = self.s[self.i];
            self.i += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    flush(&mut raw, &mut units);
                    let e = self.s[self.i];
                    self.i += 1;
                    let unit = match e {
                        b'n' => 0x0a,
                        b't' => 0x09,
                        b'r' => 0x0d,
                        b'b' => 0x08,
                        b'f' => 0x0c,
                        b'u' => {
                            let hex = std::str::from_utf8(&self.s[self.i..self.i + 4]).unwrap();
                            self.i += 4;
                            u16::from_str_radix(hex, 16).unwrap()
                        }
                        other => u16::from(other),
                    };
                    units.push(unit);
                }
                _ => raw.push(c),
            }
        }
        flush(&mut raw, &mut units);
        String::from_utf16(&units).expect("valid UTF-16")
    }
}

fn read_lines(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect()
}

fn read_jsonl(path: &Path) -> Vec<Json> {
    read_lines(path).iter().map(|l| Reader::parse(l)).collect()
}

fn golden_dir() -> Option<PathBuf> {
    let dir = match std::env::var_os("LJ_SMART_GOLDEN") {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(std::env::var_os("HOME")?)
            .join("Documents")
            .join("LJ")
            .join("smart-golden-2026-12-15"),
    };
    dir.join("out").join("calls.jsonl").is_file().then_some(dir)
}

fn playlists_of(scenario: &Json) -> Vec<SmartPlaylist> {
    scenario
        .get("playlists")
        .arr()
        .iter()
        .map(|p| SmartPlaylist {
            track_ids: p.get("trackIds").strings(),
            include_in_smart: p.get("includeInSmart").bool(),
        })
        .collect()
}

fn as_strings(lists: &[Vec<TrackId>]) -> Vec<Vec<String>> {
    lists
        .iter()
        .map(|l| l.iter().map(|t| t.as_str().to_string()).collect())
        .collect()
}

fn descriptor(row: &Json) -> TrackDescriptor {
    TrackDescriptor {
        title: row.get("title").opt_str(),
        artist: row.get("artist").opt_str(),
        album: row.get("album").opt_str(),
        duration_ms: row.get("durationMs").opt_i64(),
        artists: row.get("artists").strings(),
        track_number: row.get("trackNumber").opt_i64().map(|n| n as i32),
        disc_number: row.get("discNumber").opt_i64().map(|n| n as i32),
        album_artist: row.get("albumArtist").opt_str(),
        scanner_album: row.get("scannerAlbum").opt_str(),
        ..TrackDescriptor::new(row.get("id").str())
    }
}

#[test]
fn the_personal_layer_reads_what_the_kotlin_golden_run_read() {
    let Some(dir) = golden_dir() else {
        eprintln!("skipped: no SMART golden folder (set LJ_SMART_GOLDEN)");
        return;
    };
    let scenarios = read_jsonl(&dir.join("out").join("scenarios.jsonl"));
    let calls = read_jsonl(&dir.join("out").join("calls.jsonl"));
    let by_name: BTreeMap<String, &Json> = scenarios
        .iter()
        .map(|s| (s.get("scenario").str().to_string(), s))
        .collect();

    // 1. The playlist policy, every scenario.
    let mut policy_checked = 0;
    for s in &scenarios {
        let playlists = playlists_of(s);
        let personal: Vec<Vec<String>> = s
            .get("personalPlaylists")
            .arr()
            .iter()
            .map(Json::strings)
            .collect();
        let groups: Vec<Vec<String>> = s
            .get("companionGroups")
            .arr()
            .iter()
            .map(Json::strings)
            .collect();
        let name = s.get("scenario").str();
        assert_eq!(
            personal,
            as_strings(&smart_personal_playlists(&playlists)),
            "{name}"
        );
        assert_eq!(
            groups,
            as_strings(&smart_companion_memberships(&playlists)),
            "{name}"
        );
        assert_eq!("Europe/Berlin", s.get("timeZone").str(), "{name}");
        policy_checked += 1;
    }

    // 2. Each history: the log against the exported events and SMART's projection.
    let mut histories: BTreeMap<String, ListeningHistory<MemoryHistoryStore>> = BTreeMap::new();
    let mut newest: BTreeMap<String, i64> = BTreeMap::new();
    for s in &scenarios {
        let h = s.get("history");
        let Some(log) = h.get("log").opt_str() else {
            continue;
        };
        if histories.contains_key(&log) {
            continue;
        }
        let lines = read_lines(&dir.join(&log));
        let exported = read_jsonl(&dir.join(h.get("listenEvents").str()));
        assert_eq!(lines.len(), exported.len(), "{log}");
        for (line, e) in lines.iter().zip(&exported) {
            let parsed = ListenEvent::parse(line).unwrap_or_else(|| panic!("{log}: {line}"));
            assert_eq!(e.get("trackId").str(), parsed.track_id.as_str(), "{line}");
            assert_eq!(e.get("startedAtMs").i64(), parsed.started_at_ms, "{line}");
            assert_eq!(e.get("playedMs").i64(), parsed.played_ms, "{line}");
            assert_eq!(
                e.get("trackDurationMs").opt_i64(),
                parsed.track_duration_ms,
                "{line}"
            );
            assert_eq!(e.get("completed").bool(), parsed.completed, "{line}");
            assert_eq!(e.get("skipped").bool(), parsed.skipped, "{line}");
            assert_eq!(e.get("listenedMs").opt_i64(), parsed.listened_ms, "{line}");
        }
        let history = ListeningHistory::new(MemoryHistoryStore::new(lines));
        let all = history.all_events().unwrap();
        newest.insert(
            log.clone(),
            all.iter().map(|e| e.started_at_ms).max().unwrap_or(0),
        );
        histories.insert(log, history);
    }

    // 3. Every call with personal inputs: the projection, hearts, playlists, recency, model clock.
    let mut personal_calls = 0;
    let mut projections: HashSet<(String, String, i64)> = HashSet::new();
    let mut changed_calls = 0;
    for c in &calls {
        let personal = c.get("personal");
        if personal.is_null() {
            continue;
        }
        let s = by_name[c.get("scenario").str()];
        let log = s.get("history").get("log").str().to_string();
        let history = &histories[&log];
        let clock = c.get("clockMs").i64();
        let current = c.get("history").get("current");
        let current_id = TrackId::new(current.get("trackId").str());

        let projected = smart_history_for(history, &current_id, clock).unwrap();
        let last = projected.last().unwrap();
        assert_eq!(current_id, last.track_id);
        assert_eq!(current.get("startedAtMs").i64(), last.started_at_ms);
        assert_eq!(
            c.get("history").get("baseCount").i64() as usize + 1,
            projected.len()
        );
        if projections.insert((log.clone(), current_id.as_str().to_string(), clock)) {
            let base = read_jsonl(&dir.join(c.get("history").get("base").str()));
            for (e, p) in base.iter().zip(&projected) {
                assert_eq!(e.get("trackId").str(), p.track_id.as_str());
                assert_eq!(e.get("startedAtMs").i64(), p.started_at_ms);
                let bits = e.get("playedFraction").get("bits").str();
                let bits = u32::from_str_radix(bits.trim_start_matches("0x"), 16).unwrap();
                assert_eq!(bits, p.played_fraction.to_bits(), "{}", p.track_id.as_str());
                assert_eq!(e.get("completed").bool(), p.completed);
                assert_eq!(e.get("skipped").bool(), p.skipped);
            }
        }

        let favourites: Vec<TrackId> = s
            .get("favourites")
            .strings()
            .iter()
            .map(TrackId::new)
            .collect();
        let personal_playlists = smart_personal_playlists(&playlists_of(s));
        let inputs = chooser_personal_inputs(
            true,
            Some(Arc::new(lj_smart::personal::PersonalModel::empty())),
            true,
            &favourites,
            &personal_playlists,
            personal.get("artistTerm").bool(),
            None,
        )
        .unwrap();
        let hearts: Vec<String> = inputs
            .hearts
            .iter()
            .map(|t| t.as_str().to_string())
            .collect();
        assert_eq!(personal.get("hearts").strings(), hearts);
        let lists: Vec<Vec<String>> = personal
            .get("playlists")
            .arr()
            .iter()
            .map(Json::strings)
            .collect();
        assert_eq!(lists, as_strings(&inputs.playlists));
        assert_eq!(personal.get("recency").str(), inputs.recency.name());
        assert_eq!(personal.get("modelNowMs").i64(), clock.max(newest[&log]));
        if !c.get("out").get("personalChanged").is_null() {
            changed_calls += 1;
        }
        personal_calls += 1;
    }

    // 4. A model per history over the scenario's library, as the cache builds it in Berlin. The
    // artist and version keys are stand-ins until the text module lands, so only the build itself
    // and its size are checked here.
    let mut models = Vec::new();
    for (log, history) in &histories {
        let s = scenarios
            .iter()
            .find(|s| s.get("history").get("log").opt_str().as_deref() == Some(log.as_str()))
            .unwrap();
        let library: Vec<TrackDescriptor> = read_jsonl(&dir.join(s.get("libraryFile").str()))
            .iter()
            .map(descriptor)
            .collect();
        let clock = s.get("clockMs").i64();
        let mut cache = PersonalModelCache::new(
            Box::new(|t: &TrackDescriptor| {
                Ok(vec![t
                    .artist
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase()])
            }),
            Box::new(|t: &TrackDescriptor, artist: &str| {
                format!(
                    "{artist}|{}",
                    t.title.as_deref().unwrap_or_default().trim().to_lowercase()
                )
            }),
            Box::new(berlin_day),
            Box::new(move || clock),
        );
        let model = cache.model(history, &library, false).unwrap().unwrap();
        assert!(!model.is_empty, "{log}");
        assert!(model.song_count() > 0, "{log}");
        models.push(format!(
            "{log}: songs {} habit pairs {} bytes {}",
            model.song_count(),
            model.habit_pairs(),
            model.retained_bytes()
        ));
    }

    eprintln!(
        "golden: {policy_checked} scenarios' playlist policy, {} histories, {personal_calls} personal calls \
         ({} projections compared event by event), {changed_calls} personalChanged outputs deferred to the chain",
        histories.len(),
        projections.len()
    );
    for line in models {
        eprintln!("  {line}");
    }
    assert_eq!(4, histories.len());
    assert_eq!(336, personal_calls);
}
