// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What the For You page offered, one line per (card, section, local day) (port of
//! `ForYouImpressions.kt`).
//!
//! File `foryou_impressions.txt`: lines `v1|<hex of the card key>|<section>|<epoch day>`. The first
//! write after a load rewrites the file (lines joined by `\n`, no final line feed); later writes
//! append (`\n` first when the file ends inside a line, every line ended by `\n`). Past 14,000
//! lines the oldest are trimmed to 12,000 in one rewrite. A line that does not parse (a later
//! build's, a damaged one) is kept as it was read and written back after the offers by every
//! rewrite (only empty lines are dropped, and [clear](ForYouImpressions::clear) removes them).
//! Every record starts from the file as it is now: read again when another writer changed it
//! since, and a rewrite another writer came in before is made again on what it wrote.

use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::{Mutex, PoisonError};

use crate::files::{changed_meanwhile, LinesStore, SinceRead, CHANGE_ATTEMPTS};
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
    /// The file's lines that do not parse, written back after the offers by every rewrite.
    unread: Vec<String>,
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
                unread: Vec::new(),
                rewritten: false,
            }),
        }
    }

    fn loaded(&self) -> io::Result<std::sync::MutexGuard<'_, Inner<S>>> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if !inner.loaded {
            Self::reread(&mut inner)?;
            inner.loaded = true;
        }
        Ok(inner)
    }

    /// The offers as the store holds them now; a failed read keeps those held.
    fn reread(inner: &mut Inner<S>) -> io::Result<()> {
        let raw = inner.store.read()?;
        let mut kept_lines = Vec::new();
        let mut kept_entries = Vec::new();
        let mut unread = Vec::new();
        for line in raw {
            match parse(&line) {
                Some(impression) => {
                    kept_lines.push(line);
                    kept_entries.push(impression);
                }
                None if line.is_empty() => {}
                None => unread.push(line),
            }
        }
        inner.seen = kept_lines.iter().cloned().collect();
        inner.lines = kept_lines;
        inner.entries = kept_entries;
        inner.unread = unread;
        Ok(())
    }

    /// Drops the offers read: the next use reads the store as it is now (another writer cleared
    /// it, the player clearing the listening history). Nothing is written.
    pub fn reload(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.loaded = false;
        inner.lines.clear();
        inner.entries.clear();
        inner.seen.clear();
        inner.unread.clear();
        inner.rewritten = false;
    }

    /// Forgets every offer (part of clearing the listening history).
    pub fn clear(&self) -> io::Result<()> {
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.lines.clear();
        inner.entries.clear();
        inner.seen.clear();
        inner.unread.clear();
        inner.store.write(&[])?;
        inner.loaded = true;
        inner.rewritten = true;
        Ok(())
    }

    /// Records today's offers, skipping (card, section, day) lines already on file.
    pub fn record(&self, impressions: &[ForYouImpression]) -> io::Result<()> {
        let mut inner = self.loaded()?;
        for _ in 0..CHANGE_ATTEMPTS {
            if inner.store.since_read()? == SinceRead::Changed {
                Self::reread(&mut inner)?;
            }
            let mut added = Vec::new();
            let mut fresh = HashSet::new();
            for impression in impressions {
                let line = serialize(impression);
                if inner.seen.contains(&line) || !fresh.insert(line.clone()) {
                    continue;
                }
                added.push((line, impression.clone()));
            }
            if added.is_empty() {
                return Ok(());
            }
            let total = inner.lines.len() + added.len();
            if !inner.rewritten || total > MAX_LINES + TRIM_SLACK {
                let excess = total.saturating_sub(MAX_LINES);
                let mut lines = inner.lines.clone();
                let mut entries = inner.entries.clone();
                for (line, impression) in &added {
                    lines.push(line.clone());
                    entries.push(impression.clone());
                }
                lines.drain(..excess);
                entries.drain(..excess);
                let mut written = lines.clone();
                written.extend(inner.unread.iter().cloned());
                if !inner.store.write_if_unchanged(&written)? {
                    continue;
                }
                inner.seen = lines.iter().cloned().collect();
                inner.lines = lines;
                inner.entries = entries;
                inner.rewritten = true;
            } else {
                let new_lines: Vec<String> = added.iter().map(|(line, _)| line.clone()).collect();
                inner.store.append(&new_lines)?;
                for (line, impression) in added {
                    inner.seen.insert(line.clone());
                    inner.lines.push(line);
                    inner.entries.push(impression);
                }
            }
            return Ok(());
        }
        Err(changed_meanwhile())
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
