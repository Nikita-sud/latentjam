// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! SMART's on-device impression and outcome log (port of `SmartImpressionLog.kt` and
//! `SmartLogStore.android.kt`).
//!
//! File `smart_impressions.log`, append-only, every line ended by `\n`:
//!
//! * `si1|at|queue|plan|hop|track|rank|score|probability|tie|source|model`
//! * `so1|at|queue|plan|hop|track|OUTCOME|elapsedMs|fraction` (empty = unknown)
//! * `sf1|at|track|1` (hearted) or `sf1|at|track|0` (un-hearted)
//!
//! Text fields are ASCII tokens (`|`, control characters and anything outside 0x20..0x7E become
//! `_`); numbers are Java's `Double.toString`, `NaN` for none. Past 4 MiB the oldest lines are
//! dropped to the last 3 MiB, starting on a line boundary, by streaming the tail into a replacement
//! file. Writes are best effort; a torn last line is skipped when reading.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use crate::files;
use crate::kotlin;

pub const DEFAULT_CAP_BYTES: u64 = 4 * 1024 * 1024;
pub const DEFAULT_KEEP_BYTES: u64 = 3 * 1024 * 1024;
const IMPRESSION: &str = "si1";
const OUTCOME: &str = "so1";
const FAVORITE: &str = "sf1";
const CHUNK: usize = 64 * 1024;

/// The impression log's file (`SmartLogStore`).
pub trait SmartLogStore: Send {
    /// Appends [text] (whole lines, each ending in a line feed) durably.
    fn append(&mut self, text: &str) -> io::Result<()>;
    /// The file's size in bytes; 0 when it does not exist.
    fn size(&mut self) -> io::Result<u64>;
    /// Drops the oldest lines so that at most [max_bytes] remain, starting on a line boundary.
    fn keep_tail(&mut self, max_bytes: u64) -> io::Result<()>;
    /// Calls [line] for every complete line, oldest first.
    fn for_each_line(&mut self, line: &mut dyn FnMut(&str)) -> io::Result<()>;
    fn clear(&mut self) -> io::Result<()>;
}

/// One track SMART offered (`SmartImpression`).
#[derive(Clone, Debug, PartialEq)]
pub struct SmartImpression {
    pub at_ms: i64,
    pub queue: String,
    pub plan: i32,
    pub hop: i32,
    pub track: String,
    pub rank: i32,
    pub score: f64,
    pub probability: f64,
    pub tie: bool,
    pub source: String,
    pub model: String,
}

/// What became of an offered track (`SmartOutcomeKind`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SmartOutcomeKind {
    Played,
    Skipped,
    Removed,
    Replaced,
    Unreached,
}

impl SmartOutcomeKind {
    pub const ALL: [SmartOutcomeKind; 5] = [
        SmartOutcomeKind::Played,
        SmartOutcomeKind::Skipped,
        SmartOutcomeKind::Removed,
        SmartOutcomeKind::Replaced,
        SmartOutcomeKind::Unreached,
    ];

    pub fn name(self) -> &'static str {
        match self {
            SmartOutcomeKind::Played => "PLAYED",
            SmartOutcomeKind::Skipped => "SKIPPED",
            SmartOutcomeKind::Removed => "REMOVED",
            SmartOutcomeKind::Replaced => "REPLACED",
            SmartOutcomeKind::Unreached => "UNREACHED",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// The listener hearted or un-hearted [track] (`SmartFavoriteEvent`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmartFavoriteEvent {
    pub at_ms: i64,
    pub track: String,
    pub favourite: bool,
}

/// The outcome of one impression (`SmartOutcome`).
#[derive(Clone, Debug, PartialEq)]
pub struct SmartOutcome {
    pub at_ms: i64,
    pub queue: String,
    pub plan: i32,
    pub hop: i32,
    pub track: String,
    pub kind: SmartOutcomeKind,
    pub elapsed_ms: Option<i64>,
    pub fraction: Option<f64>,
}

/// A parsed log line.
#[derive(Clone, Debug, PartialEq)]
pub enum SmartLogLine {
    Impression(SmartImpression),
    Outcome(SmartOutcome),
    Favorite(SmartFavoriteEvent),
}

/// Identifiers and labels are ASCII tokens; anything that could break a line or a field is `_`.
/// Per UTF-16 unit, as on the phone: a character above U+FFFF becomes two `_`.
fn token(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let code = c as u32;
        let replace = c == '|' || c == '\n' || c == '\r' || !(0x20..=0x7e).contains(&code);
        if replace {
            for _ in 0..c.len_utf16() {
                out.push('_');
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn number(x: f64) -> String {
    if x.is_nan() {
        "NaN".to_owned()
    } else {
        kotlin::java_double_to_string(x)
    }
}

pub fn serialize_favorite(f: &SmartFavoriteEvent) -> String {
    [
        FAVORITE.to_owned(),
        f.at_ms.to_string(),
        token(&f.track),
        if f.favourite { "1" } else { "0" }.to_owned(),
    ]
    .join("|")
}

pub fn serialize_impression(i: &SmartImpression) -> String {
    [
        IMPRESSION.to_owned(),
        i.at_ms.to_string(),
        token(&i.queue),
        i.plan.to_string(),
        i.hop.to_string(),
        token(&i.track),
        i.rank.to_string(),
        number(i.score),
        number(i.probability),
        if i.tie { "1" } else { "0" }.to_owned(),
        token(&i.source),
        token(&i.model),
    ]
    .join("|")
}

pub fn serialize_outcome(o: &SmartOutcome) -> String {
    [
        OUTCOME.to_owned(),
        o.at_ms.to_string(),
        token(&o.queue),
        o.plan.to_string(),
        o.hop.to_string(),
        token(&o.track),
        o.kind.name().to_owned(),
        o.elapsed_ms.map(|e| e.to_string()).unwrap_or_default(),
        o.fraction.map(number).unwrap_or_default(),
    ]
    .join("|")
}

/// A parsed line, or `None` for a torn or foreign one (`SmartImpressionLog.parse`).
pub fn parse(line: &str) -> Option<SmartLogLine> {
    let p: Vec<&str> = line.split('|').collect();
    let long = kotlin::to_long;
    let int = kotlin::to_int;
    let double = kotlin::java_parse_double;
    if p[0] == IMPRESSION && p.len() == 12 {
        Some(SmartLogLine::Impression(SmartImpression {
            at_ms: long(p[1])?,
            queue: p[2].to_owned(),
            plan: int(p[3])?,
            hop: int(p[4])?,
            track: p[5].to_owned(),
            rank: int(p[6])?,
            score: double(p[7])?,
            probability: double(p[8])?,
            tie: p[9] == "1",
            source: p[10].to_owned(),
            model: p[11].to_owned(),
        }))
    } else if p[0] == OUTCOME && p.len() == 9 {
        Some(SmartLogLine::Outcome(SmartOutcome {
            at_ms: long(p[1])?,
            queue: p[2].to_owned(),
            plan: int(p[3])?,
            hop: int(p[4])?,
            track: p[5].to_owned(),
            kind: SmartOutcomeKind::from_name(p[6])?,
            elapsed_ms: if p[7].is_empty() {
                None
            } else {
                Some(long(p[7])?)
            },
            fraction: if p[8].is_empty() {
                None
            } else {
                Some(double(p[8])?)
            },
        }))
    } else if p[0] == FAVORITE && p.len() == 4 && (p[3] == "1" || p[3] == "0") {
        Some(SmartLogLine::Favorite(SmartFavoriteEvent {
            at_ms: long(p[1])?,
            track: p[2].to_owned(),
            favourite: p[3] == "1",
        }))
    } else {
        None
    }
}

/// `SmartImpressionLog`: bounded, best-effort, local only.
pub struct SmartImpressionLog<S: SmartLogStore> {
    store: Mutex<S>,
    cap_bytes: u64,
    keep_bytes: u64,
}

impl<S: SmartLogStore> SmartImpressionLog<S> {
    pub fn new(store: S) -> Self {
        Self::with_limits(store, DEFAULT_CAP_BYTES, DEFAULT_KEEP_BYTES)
    }

    /// Panics unless `1 <= keep_bytes <= cap_bytes` (Kotlin's `require`).
    pub fn with_limits(store: S, cap_bytes: u64, keep_bytes: u64) -> Self {
        assert!(
            (1..=cap_bytes).contains(&keep_bytes),
            "keep_bytes must be in 1..=cap_bytes"
        );
        SmartImpressionLog {
            store: Mutex::new(store),
            cap_bytes,
            keep_bytes,
        }
    }

    pub fn record_impressions(&self, impressions: &[SmartImpression]) {
        self.write(impressions.iter().map(serialize_impression).collect());
    }

    pub fn record_outcomes(&self, outcomes: &[SmartOutcome]) {
        self.write(outcomes.iter().map(serialize_outcome).collect());
    }

    pub fn record_favorites(&self, events: &[SmartFavoriteEvent]) {
        self.write(events.iter().map(serialize_favorite).collect());
    }

    /// Streams every line, oldest first (the debug export). A store that fails ends the stream
    /// with its error: the lines before it are not the whole log.
    pub fn for_each_line(&self, line: &mut dyn FnMut(&str)) -> io::Result<()> {
        self.store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .for_each_line(line)
    }

    /// Empties the log, or returns what the store failed with: the listener asked for it gone.
    pub fn clear(&self) -> io::Result<()> {
        self.store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear()
    }

    fn write(&self, lines: Vec<String>) {
        if lines.is_empty() {
            return;
        }
        let mut store = self.store.lock().unwrap_or_else(PoisonError::into_inner);
        let mut text = lines.join("\n");
        text.push('\n');
        let result = (|| {
            store.append(&text)?;
            if store.size()? > self.cap_bytes {
                store.keep_tail(self.keep_bytes)?;
            }
            Ok::<(), io::Error>(())
        })();
        if let Err(error) = result {
            eprintln!(
                "SMART log: write failed ({:?}); the queue is unaffected",
                error.kind()
            );
        }
    }
}

/// `smart_impressions.log` (`FileSmartLogStore`): every pass streamed in 64 KiB chunks.
#[derive(Clone, Debug)]
pub struct FileSmartLogStore {
    path: PathBuf,
}

impl FileSmartLogStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        FileSmartLogStore { path: path.into() }
    }

    pub fn in_directory(directory: &Path) -> Self {
        Self::new(directory.join(files::names::SMART_IMPRESSIONS))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl SmartLogStore for FileSmartLogStore {
    fn append(&mut self, text: &str) -> io::Result<()> {
        let separator = if files::ends_inside_a_line(&self.path)? {
            "\n"
        } else {
            ""
        };
        files::durable_append(&self.path, &format!("{separator}{text}"))
    }

    fn size(&mut self) -> io::Result<u64> {
        match fs::metadata(&self.path) {
            Ok(metadata) => Ok(metadata.len()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(0),
            Err(error) => Err(error),
        }
    }

    fn keep_tail(&mut self, max_bytes: u64) -> io::Result<()> {
        let length = self.size()?;
        if length <= max_bytes {
            return Ok(());
        }
        let mut input = File::open(&self.path)?;
        let mut start = length - max_bytes;
        // Start on a line boundary: after the first line feed at or past the cut.
        input.seek(SeekFrom::Start(start - 1))?;
        {
            let mut reader = io::BufReader::with_capacity(CHUNK, &mut input);
            let mut byte = [0u8; 1];
            while start < length {
                let n = reader.read(&mut byte)?;
                if n == 0 || byte[0] == b'\n' {
                    break;
                }
                start += 1;
            }
        }
        input.seek(SeekFrom::Start(start))?;
        files::atomic_replace(&self.path, |out| {
            let mut buffer = vec![0u8; CHUNK];
            loop {
                let n = input.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buffer[..n])?;
            }
            Ok(())
        })
    }

    fn for_each_line(&mut self, line: &mut dyn FnMut(&str)) -> io::Result<()> {
        // A torn last line (no line feed) is left out, as the parser would refuse it.
        let torn = files::ends_inside_a_line(&self.path)?;
        let mut pending: Option<String> = None;
        files::for_each_line(&self.path, &mut |l| {
            if let Some(previous) = pending.replace(l.to_owned()) {
                line(&previous);
            }
        })?;
        if !torn {
            if let Some(last) = pending {
                line(&last);
            }
        }
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        files::delete_durably(&self.path)
    }
}
