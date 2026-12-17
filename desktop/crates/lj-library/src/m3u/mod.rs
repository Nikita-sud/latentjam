// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/PlaylistM3u.kt, app/PlaylistM3uImport.kt, app/ImportedText.kt and the platform
// parts in PlaylistM3u.android.kt / PlaylistM3u.ios.kt. The phone keeps these in its app module;
// the desktop keeps them beside the playlist store they feed.

//! M3U / M3U8 playlists in and out of the library.
//!
//! - [`text`]: a file's bytes as text (UTF-16 by its mark, UTF-8, else an ANSI code page).
//! - [`parse`]: the text as entries (`#EXTINF`, `#PLAYLIST`, `#EXTALB`, `#EXTART`, locators).
//! - [`path`]: what a locator names, and the path rules of each [`Platform`].
//! - [`resolve`]: the library track each row names, and the evidence it was found by.
//! - [`export`]: a playlist written as M3U8, with relative or absolute rows.

pub mod export;
pub mod parse;
pub mod path;
pub mod resolve;
pub mod text;

pub use export::{encode_m3u, export_file_name, export_m3u_file, ExportOptions, PathStyle};
pub use parse::{parse_m3u, LineFlaw, M3uEntry, ParsedM3u, MAX_LOCATOR_BYTES, MAX_M3U_ENTRIES};
pub use path::{classify_locator, FilePath, Locator, PathRoot, Platform};
pub use resolve::{
    track_file_path, Confidence, M3uLibrary, MatchKind, Resolution, UnresolvedReason,
};
pub use text::{decode_playlist_bytes, other_code_page_readings, DecodedText, TextEncoding};

#[cfg(test)]
mod tests;
