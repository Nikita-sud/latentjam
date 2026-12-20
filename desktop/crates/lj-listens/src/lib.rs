// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Listening history from other services, files only and fully offline: a ListenBrainz export (the
//! site's ZIP, JSON Lines or the older JSON array) or a Last.fm history saved as CSV, read as a
//! stream with bounded memory, matched to the library and folded into the history without
//! duplicates; the imported listens removed again; and the desktop's own history written as a
//! ListenBrainz export. A port of the app's ListenBrainzExport.kt, LastFmCsv.kt and
//! ListenBrainzImport.kt; nothing here talks to a server.
//!
//! The calls a settings page needs:
//! - [`Importer::import`]: a file in, an [`ImportReport`] out (read, matched, already present,
//!   not in the library, unreadable), or an [`ImportError`] (not an export, unreadable file, empty
//!   library, cancelled, history not written). Run it off the UI thread; its progress callback gets
//!   the rows read and can cancel.
//! - [`remove_imported`]: every imported listen out of the history.
//! - [`export_history`]: the history as ListenBrainz JSON Lines, with an [`ExportReport`].

mod bytes;
pub mod export;
mod forms;
pub mod importer;
mod json;
mod lastfm;
pub mod matcher;
pub mod reader;

pub use export::{export_history, export_listens, ExportOptions, ExportReport};
pub use forms::{loose_form, strict_form, version_marks};
pub use importer::{
    merged_copy_redirects, remove_imported, ImportError, ImportReport, Importer, WriteLock,
    MAX_HISTORY_EVENTS,
};
pub use lastfm::date_seconds as last_fm_date_seconds;
pub use matcher::{ListenMatcher, Match};
pub use reader::{read, read_with_limits, Limits, ListenRow, ReadError, ReadSummary, Stop};

#[cfg(test)]
mod tests;
