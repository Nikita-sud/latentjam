// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/PlaylistM3u.kt (exportTracksAsM3u, encodeM3u, anchoredM3uLine, toM3uLine).

//! "Export as M3U": extended M3U, UTF-8 by contract of the `.m3u8` extension, without a byte
//! order mark, lines ending in LF.
//!
//! ```text
//! #EXTM3U
//! #PLAYLIST:<name>
//! #EXTINF:<whole seconds, or -1>,<Artist - Title>
//! <path>
//! ```
//!
//! Paths are written with forward slashes on every system, which every player reads: `/Users/me/
//! Music/a.flac`, `C:/Music/a.flac` for a Windows drive, `//nas/music/a.flac` for a share, or
//! relative to the playlist's folder (`../Music/a.flac`) where [`PathStyle::Relative`] asks and
//! [`FilePath::relative_to`] allows. A path no plain row can carry (a control character, or
//! white space at an end, which readers trim) is written as a percent-encoded `file://` URI.
//! A track whose file is unknown falls back to its folder and title, then to a private locator
//! of its id, so no entry is dropped.

use std::collections::HashMap;
use std::io;
use std::path::Path;

use crate::kt;
use crate::track::{TrackDescriptor, TrackId};

use super::parse::PRIVATE_ID_HINT_PREFIX;
use super::path::{percent_encode_path, FilePath, PathRoot, Platform, PRIVATE_ID_LOCATOR_PREFIX};
use super::resolve::{is_m3u_line_safe, track_file_path};

/// How rows name their files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PathStyle {
    /// From the playlist's folder where both are on one volume, so the playlist and its music
    /// can move together; absolute where that cannot be.
    Relative,
    /// Every row absolute.
    Absolute,
}

/// How a playlist is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ExportOptions {
    pub paths: PathStyle,
    /// The path rules of the system the files are on (see [`Platform::current`]).
    pub platform: Platform,
}

/// The file name an export of the playlist `name` is offered under: the name made safe for every
/// desktop system (`lj_core::filename`), `playlist` when blank, and `.m3u8`.
pub fn export_file_name(name: &str) -> String {
    let one_line = one_line(name);
    if kt::is_blank(&one_line) {
        return "playlist.m3u8".to_string();
    }
    format!(
        "{}.m3u8",
        lj_core::filename::safe_file_name(kt::trim(&one_line))
    )
}

/// Encodes `tracks` in the order given as an M3U8 playlist called `name`. `paths` holds each
/// track's absolute path where the caller has it (`MusicLibrary::file_paths`); otherwise
/// [`track_file_path`] makes it from the descriptor. `playlist_folder` is the folder the file
/// will be saved in, needed for relative rows.
pub fn encode_m3u<'a>(
    name: &str,
    tracks: impl IntoIterator<Item = &'a TrackDescriptor>,
    paths: &HashMap<TrackId, String>,
    playlist_folder: Option<&FilePath>,
    options: ExportOptions,
) -> String {
    let mut out = String::from("#EXTM3U\n#PLAYLIST:");
    out.push_str(&to_m3u_line(name));
    out.push('\n');
    let relative_to =
        playlist_folder.filter(|f| options.paths == PathStyle::Relative && f.is_absolute());
    for track in tracks {
        let seconds = match track.duration_ms {
            Some(ms) if ms > 0 => ms / 1000,
            // The desktop catalog says 0 for a length it does not know.
            _ => -1,
        };
        let label: Vec<&str> = [track.artist.as_deref(), track.title.as_deref()]
            .into_iter()
            .flatten()
            .collect();
        out.push_str(&format!(
            "#EXTINF:{seconds},{}\n",
            to_m3u_line(&label.join(" - "))
        ));

        let title = track.title.as_deref().filter(|t| is_m3u_line_safe(t));
        let real_path = paths
            .get(&track.id)
            .cloned()
            .or_else(|| track_file_path(track))
            .and_then(|path| path_row(&path, relative_to, options.platform));
        // A real path is the most useful locator for other players, and import finds it again
        // while the file keeps its name. Without a safe title there is no metadata fallback once
        // it does not, so the exact identity goes along as an ignorable comment.
        if real_path.is_some() && title.is_none() {
            out.push_str(PRIVATE_ID_HINT_PREFIX);
            out.push_str(&kt::encode_hex(track.id.value()));
            out.push('\n');
        }
        let locator = real_path
            .or_else(|| {
                track
                    .audio_uri
                    .clone()
                    .filter(|u| is_m3u_line_safe(u) && !has_control(u))
            })
            .or_else(|| {
                title.map(|title| {
                    match track
                        .folder_path
                        .as_deref()
                        .filter(|f| is_m3u_line_safe(f) && !has_control(f))
                    {
                        Some(folder) => format!("{folder}/{title}"),
                        None => title.to_string(),
                    }
                })
            })
            .unwrap_or_else(|| {
                format!(
                    "{PRIVATE_ID_LOCATOR_PREFIX}{}",
                    kt::encode_hex(track.id.value())
                )
            });
        out.push_str(&locator);
        out.push('\n');
    }
    out
}

/// Encodes the playlist and writes it to `target` whole: beside it first, synced, then renamed
/// over it, so a crash leaves the old file or the new one. Relative rows are written from
/// `target`'s folder.
pub fn export_m3u_file<'a>(
    target: &Path,
    name: &str,
    tracks: impl IntoIterator<Item = &'a TrackDescriptor>,
    paths: &HashMap<TrackId, String>,
    options: ExportOptions,
) -> io::Result<()> {
    // A folder whose name is not Unicode cannot be compared with the tracks' paths (which are
    // strings): the rows stay absolute.
    let folder = target.parent().and_then(Path::to_str).map(FilePath::parse);
    let text = encode_m3u(name, tracks, paths, folder.as_ref(), options);
    lj_core::atomic_file::write(target, text.as_bytes())
}

/// The row for a track's file at `path`: relative to `relative_to` where it can be, else
/// absolute with forward slashes, else a `file://` URI. `None` for a path that is not absolute
/// and cannot stand on a row.
fn path_row(path: &str, relative_to: Option<&FilePath>, platform: Platform) -> Option<String> {
    if platform != Platform::Windows && path.starts_with('/') && path.contains('\\') {
        // Part of a name here, though a playlist's reader takes it for a separator.
        return Some(format!("file://{}", percent_encode_path(path)));
    }
    let file = FilePath::parse(path);
    if file.names.is_empty() {
        return None;
    }
    if !file.is_absolute() {
        // A library that knows only a relative path (the phone's folder and file name): written
        // as it is when a row can carry it, as the phone does.
        return (is_m3u_line_safe(path) && !has_control(path)).then(|| file.to_slash_string());
    }
    if let Some(relative) = relative_to.and_then(|folder| file.relative_to(folder, platform)) {
        let row = relative.to_slash_string();
        // Lines are read back trimmed, and one that opens with `#` is a comment, so a relative
        // path whose first name starts with either is anchored as `./#1 Hit.mp3`.
        let row = match row.chars().next() {
            Some(c) if c == '#' || kt::is_whitespace(c) => format!("./{row}"),
            _ => row,
        };
        if plain_row(&row) {
            return Some(row);
        }
    }
    let row = file.to_slash_string();
    if plain_row(&row) {
        return Some(row);
    }
    // `file:///C:/Music/a.flac`, `file:///Users/a.flac`, and a share as the URI's authority:
    // `file://nas/music/a.flac`.
    let encoded = match file.root {
        PathRoot::Drive(_) => percent_encode_path(&format!("/{row}")),
        _ => percent_encode_path(&row),
    };
    Some(match file.root {
        PathRoot::Unc { .. } => format!("file:{encoded}"),
        _ => format!("file://{encoded}"),
    })
}

/// Whether a path can stand on a row as it is: read back trimmed and split at line breaks, it
/// must come back unchanged.
fn plain_row(row: &str) -> bool {
    !has_control(row) && kt::trim(row) == row
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| c != '\t' && c.is_control()) || s.contains(['\u{2028}', '\u{2029}'])
}

/// Kotlin's `toM3uLine`: a line break inside a label or name becomes a space.
fn to_m3u_line(s: &str) -> String {
    s.replace(['\r', '\n'], " ")
}

/// The phone's `onOneLine`: every line break and tab a text field can hold becomes a space.
fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}' => ' ',
            _ => c,
        })
        .collect()
}
