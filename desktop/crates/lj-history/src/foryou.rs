// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the For You page offered, one line per (card, section, local day) (port of
//! `ForYouImpressions.kt`).
//!
//! File `foryou_impressions.txt`: lines `v1|<hex of the card key>|<section>|<epoch day>`. The first
//! write after a load rewrites the file (lines joined by `\n`, no final line feed), dropping lines
//! that do not parse; later writes append (`\n` first when the file ends inside a line, every line
//! ended by `\n`). Past 14,000 lines the oldest are trimmed to 12,000 in one rewrite.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Mutex, PoisonError};

use crate::files::LinesStore;
use crate::kotlin;
use crate::types::TrackId;

const MAX_LINES: usize = 12_000;
const TRIM_SLACK: usize = 2_000;
const FORMAT_V1: &str = "v1";

/// One offer: which card, in which section, on which local day (`ForYouImpression`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ForYouImpression {
    pub track_id: TrackId,
    /// Stable section identifier, e.g. "daypart"; free-form, and written as is (a `|` in it makes
    /// the line unreadable, as on the phone).
    pub section: String,
    pub epoch_day: i64,
}

fn serialize(impression: &ForYouImpression) -> String {
    [
        FORMAT_V1.to_owned(),
        kotlin::encode_hex(impression.track_id.as_str()),
        impression.section.clone(),
        impression.epoch_day.to_string(),
    ]
    .join("|")
}

fn parse(line: &str) -> Option<ForYouImpression> {
    let parts: Vec<&str> = line.split('|').collect();
    if parts.len() != 4 || parts[0] != FORMAT_V1 {
        return None;
    }
    let id = kotlin::decode_hex(parts[1])?;
    let day = kotlin::to_long(parts[3])?;
    Some(ForYouImpression {
        track_id: TrackId::new(id),
        section: parts[2].to_owned(),
        epoch_day: day,
    })
}

struct Inner<S> {
    store: S,
    loaded: bool,
    lines: Vec<String>,
    entries: Vec<ForYouImpression>,
    seen: HashSet<String>,
    rewritten: bool,
}

/// `ForYouImpressions`.
pub struct ForYouImpressions<S: LinesStore> {
    inner: Mutex<Inner<S>>,
}

impl<S: LinesStore> ForYouImpressions<S> {
    pub fn new(store: S) -> Self {
        ForYouImpressions {
            inner: Mutex::new(Inner {
                store,
                loaded: false,
                lines: Vec::new(),
                entries: Vec::new(),
                seen: HashSet::new(),
                rewritten: false,
            }),
        }
    }

    fn loaded(&self) -> io::Result<std::sync::MutexGuard<'_, Inner<S>>> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if !inner.loaded {
            let raw = inner.store.read()?;
            let mut kept_lines = Vec::new();
            let mut kept_entries = Vec::new();
            for line in raw {
                let Some(impression) = parse(&line) else {
                    continue;
                };
                kept_lines.push(line);
                kept_entries.push(impression);
            }
            inner.seen = kept_lines.iter().cloned().collect();
            inner.lines = kept_lines;
            inner.entries = kept_entries;
            inner.loaded = true;
        }
        Ok(inner)
    }

    /// Forgets every offer (part of clearing the listening history).
    pub fn clear(&self) -> io::Result<()> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.lines.clear();
        inner.entries.clear();
        inner.seen.clear();
        inner.store.write(&[])?;
        inner.loaded = true;
        inner.rewritten = true;
        Ok(())
    }

    /// Records today's offers, skipping (card, section, day) lines already on file.
    pub fn record(&self, impressions: &[ForYouImpression]) -> io::Result<()> {
        let mut inner = self.loaded()?;
        let mut added = Vec::new();
        for impression in impressions {
            let line = serialize(impression);
            if !inner.seen.insert(line.clone()) {
                continue;
            }
            inner.lines.push(line.clone());
            inner.entries.push(impression.clone());
            added.push(line);
        }
        if added.is_empty() {
            return Ok(());
        }
        if !inner.rewritten || inner.lines.len() > MAX_LINES + TRIM_SLACK {
            let excess = inner.lines.len().saturating_sub(MAX_LINES);
            let dropped: Vec<String> = inner.lines.drain(..excess).collect();
            for line in &dropped {
                inner.seen.remove(line);
            }
            inner.entries.drain(..excess);
            let lines = inner.lines.clone();
            inner.store.write(&lines)?;
            inner.rewritten = true;
        } else {
            inner.store.append(&added)?;
        }
        Ok(())
    }

    /// The most recent prior-day offer of each card, before [before_epoch_day].
    pub fn last_shown_days(&self, before_epoch_day: i64) -> io::Result<HashMap<TrackId, i64>> {
        let inner = self.loaded()?;
        let mut result: HashMap<TrackId, i64> = HashMap::new();
        for impression in &inner.entries {
            if impression.epoch_day >= before_epoch_day {
                continue;
            }
            let prior = result.get(&impression.track_id).copied();
            if prior.is_none_or(|p| impression.epoch_day > p) {
                result.insert(impression.track_id.clone(), impression.epoch_day);
            }
        }
        Ok(result)
    }

    /// Every prior day each card was shown, by section and card key, oldest first, without repeats.
    pub fn shown_days_by_section(
        &self,
        before_epoch_day: i64,
    ) -> io::Result<HashMap<String, HashMap<String, Vec<i64>>>> {
        let inner = self.loaded()?;
        let mut result: HashMap<String, HashMap<String, Vec<i64>>> = HashMap::new();
        for impression in &inner.entries {
            if impression.epoch_day >= before_epoch_day {
                continue;
            }
            result
                .entry(impression.section.clone())
                .or_default()
                .entry(impression.track_id.as_str().to_owned())
                .or_default()
                .push(impression.epoch_day);
        }
        for by_key in result.values_mut() {
            for days in by_key.values_mut() {
                days.sort_unstable();
                days.dedup();
            }
        }
        Ok(result)
    }
}
