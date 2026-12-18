// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// No Kotlin counterpart: the phone has no export of its own history. Written for the desktop in the
// format the phone's reader (ListenBrainzExport.kt, here crate::reader) reads.

//! Writes the desktop's own listening history as a ListenBrainz export: JSON Lines, one listen a
//! line, as the files under `listens/` in the site's export ZIP:
//!
//! ```text
//! {"listened_at": 1700000000, "track_metadata": {"artist_name": "…", "track_name": "…",
//!  "release_name": "…", "additional_info": {"duration_ms": 200000, "submission_client": "LatentJam"}}}
//! ```
//!
//! A listen is exported as ListenBrainz and Last.fm count one: a resumed half is first joined to
//! the listen it continues; the track lasts more than 30 s, and the listen was completed or heard
//! for half the track or four minutes, whichever is less (four minutes when the length is
//! unknown). Listens imported from ListenBrainz or Last.fm are left out by default, since they came
//! from there. A listen whose track the library no longer knows by artist and title cannot be
//! named and is left out. Everything is counted in the [`ExportReport`].

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::Arc;

use lj_history::normalization::join_resumed;
use lj_history::{HistoryStore, ListenEvent, ListeningHistory};
use lj_smart::TrackDescriptor;

/// What an export may leave in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportOptions {
    /// Also write the listens imported from ListenBrainz or Last.fm.
    pub include_imported: bool,
}

/// What an export wrote and left out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportReport {
    /// Listens written.
    pub written: u64,
    /// Plays too short to count as a listen (skips included).
    pub not_listens: u64,
    /// Imported listens left out.
    pub imported_left_out: u64,
    /// Listens of tracks the library no longer names (no artist or title, or gone).
    pub unknown_tracks: u64,
}

/// Tracks of 30 s or less are not counted as listens.
const MIN_TRACK_MS: i64 = 30_000;
/// Heard this long, a listen counts whatever the track's length.
const ALWAYS_COUNTS_MS: i64 = 4 * 60_000;

/// Whether `event` counts as a listen, by ListenBrainz's and Last.fm's rule.
fn counts(event: &ListenEvent) -> bool {
    if event.skipped {
        return false;
    }
    let heard = event.listened_ms.unwrap_or(event.played_ms);
    match event.track_duration_ms.filter(|&d| d > 0) {
        Some(duration) => {
            duration > MIN_TRACK_MS
                && (event.completed || heard >= (duration / 2).min(ALWAYS_COUNTS_MS))
        }
        None => event.completed || heard >= ALWAYS_COUNTS_MS,
    }
}

/// Writes `events` (log order) for the tracks of `library`.
pub fn export_listens(
    events: &[Arc<ListenEvent>],
    library: &[TrackDescriptor],
    options: ExportOptions,
    mut out: impl Write,
) -> io::Result<ExportReport> {
    let by_id: HashMap<&str, &TrackDescriptor> =
        library.iter().map(|t| (t.id.as_str(), t)).collect();
    let mut report = ExportReport::default();
    let mut line = String::with_capacity(512);
    for event in join_resumed(events) {
        if event.is_imported() && !options.include_imported {
            report.imported_left_out += 1;
            continue;
        }
        if !counts(&event) {
            report.not_listens += 1;
            continue;
        }
        let track = by_id.get(event.track_id.as_str());
        let named = track.and_then(|t| {
            let artist = t
                .artist
                .as_deref()
                .filter(|a| !lj_library::kt::is_blank(a))?;
            let title = t
                .title
                .as_deref()
                .filter(|a| !lj_library::kt::is_blank(a))?;
            Some((*t, artist, title))
        });
        let Some((track, artist, title)) = named else {
            report.unknown_tracks += 1;
            continue;
        };
        line.clear();
        line.push_str("{\"listened_at\": ");
        line.push_str(&event.started_at_ms.div_euclid(1000).to_string());
        line.push_str(", \"track_metadata\": {\"artist_name\": ");
        push_json_string(&mut line, artist);
        line.push_str(", \"track_name\": ");
        push_json_string(&mut line, title);
        if let Some(album) = track
            .album
            .as_deref()
            .filter(|a| !lj_library::kt::is_blank(a))
        {
            line.push_str(", \"release_name\": ");
            push_json_string(&mut line, album);
        }
        line.push_str(", \"additional_info\": {");
        let duration = event
            .track_duration_ms
            .or(track.duration_ms)
            .filter(|&d| d > 0);
        if let Some(duration) = duration {
            line.push_str("\"duration_ms\": ");
            line.push_str(&duration.to_string());
            line.push_str(", ");
        }
        line.push_str("\"submission_client\": \"LatentJam\"}}}\n");
        out.write_all(line.as_bytes())?;
        report.written += 1;
    }
    out.flush()?;
    Ok(report)
}

/// [`export_listens`] of the whole history.
pub fn export_history<S: HistoryStore>(
    history: &ListeningHistory<S>,
    library: &[TrackDescriptor],
    options: ExportOptions,
    out: impl Write,
) -> Result<ExportReport, lj_history::Error> {
    let events = history.all_events()?;
    Ok(export_listens(&events, library, options, out)?)
}

/// `text` as a JSON string: quotes, backslashes and control characters escaped.
fn push_json_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
