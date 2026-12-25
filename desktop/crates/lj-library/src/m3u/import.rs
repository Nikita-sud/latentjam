// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: app/PlaylistM3uImport.kt (importM3u, importM3uFiles, createM3uPlaylists, m3uFileName),
// BulkFavorites.kt (M3uImportOffer.playlists: a file with no found track makes no playlist) and
// ExternalAudioOpen.kt (the file-name half of isPlaylistRequest).

//! One playlist file against the library: an [`ImportReport`] a window can show row by row, and
//! the playlist it becomes in the store.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use crate::kt;
use crate::playlist::{DefaultPlaylists, Playlist, PlaylistStore};
use crate::track::TrackId;

use super::parse::{parse_m3u, ParsedM3u};
use super::path::FilePath;
use super::resolve::{Confidence, M3uLibrary, MatchKind, Resolution, UnresolvedReason};
use super::text::{decode_playlist_bytes, other_code_page_readings, TextEncoding};

/// The largest playlist file read: 100,000 rows of 670 bytes. A file is read whole (its
/// encoding is decided over all of it, and the ANSI readings re-read it), so this bounds the
/// memory an import takes.
pub const MAX_M3U_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// A row that found its track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedEntry {
    /// The row's 1-based line number in the file.
    pub line: usize,
    pub track: TrackId,
    pub kind: MatchKind,
}

/// A row that found nothing, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnresolvedEntry {
    pub line: usize,
    /// The row as written (trimmed; only its start for an unusable line).
    pub text: String,
    pub reason: UnresolvedReason,
}

/// A stream or another device's row, which this app does not play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsupportedEntry {
    pub line: usize,
    pub text: String,
    /// The URI scheme, lower-case, without its colon (`http`, `https`, `content`).
    pub scheme: String,
}

/// What one playlist file came to against the library. Every row is in exactly one of
/// [`resolved`](Self::resolved), [`unresolved`](Self::unresolved) and
/// [`unsupported`](Self::unsupported), each in file order: nothing is dropped silently.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportReport {
    /// The nonblank `#PLAYLIST:` name, or the file's name without its M3U extension; `None`
    /// leaves the window's own default ("Imported playlist").
    pub name: Option<String>,
    /// How the bytes were read.
    pub encoding: TextEncoding,
    /// Every row of the file, repeats included.
    pub entries_total: usize,
    /// The file has more than [`super::MAX_M3U_ENTRIES`] rows and was not read: no row is
    /// reported.
    pub too_many_entries: bool,
    pub resolved: Vec<ResolvedEntry>,
    pub unresolved: Vec<UnresolvedEntry>,
    pub unsupported: Vec<UnsupportedEntry>,
}

impl ImportReport {
    /// The found tracks in file order, each once: a playlist holds a song once (the store drops
    /// a repeat on create and on add), so a file that lists one twice gives one row.
    pub fn tracks(&self) -> Vec<TrackId> {
        let mut seen = HashSet::new();
        self.resolved
            .iter()
            .filter(|r| seen.insert(&r.track))
            .map(|r| r.track.clone())
            .collect()
    }

    /// How many rows found their track by `kind`.
    pub fn count_by_kind(&self, kind: MatchKind) -> usize {
        self.resolved.iter().filter(|r| r.kind == kind).count()
    }

    /// How many rows found their track with `confidence`.
    pub fn count_by_confidence(&self, confidence: Confidence) -> usize {
        self.resolved
            .iter()
            .filter(|r| r.kind.confidence() == confidence)
            .count()
    }

    /// Whether every row found its track.
    pub fn is_complete(&self) -> bool {
        !self.too_many_entries && self.resolved.len() == self.entries_total
    }
}

/// Reads and matches the playlist file at `path`. Its folder is where relative rows resolve
/// from, and its name is the playlist's when the file names none. Fails when the file cannot be
/// read or is larger than [`MAX_M3U_FILE_BYTES`].
pub fn import_m3u_file(path: &Path, library: &M3uLibrary) -> io::Result<ImportReport> {
    let file = File::open(path)?;
    let too_large = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "the playlist file is larger than 64 MiB",
        )
    };
    if file.metadata()?.len() > MAX_M3U_FILE_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    // Bounded again while reading: the file may grow after its size was asked.
    file.take(MAX_M3U_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_M3U_FILE_BYTES {
        return Err(too_large());
    }
    // As the library writes the folders of its songs, also one that is no Unicode.
    let folder = std::path::absolute(path)
        .ok()
        .and_then(|p| Some(FilePath::parse(&p.parent()?.to_string_lossy())));
    let file_name = path.file_name().map(|n| n.to_string_lossy());
    Ok(import_m3u_bytes(
        &bytes,
        file_name.as_deref(),
        folder.as_ref(),
        library,
    ))
}

/// Matches a playlist's bytes against `library`. `file_name` names the playlist when the file
/// names none; `playlist_folder` (absolute) is where relative rows resolve from.
///
/// Bytes that are neither UTF-8 nor UTF-16 are first read as Windows-1252; the Cyrillic and
/// Central European readings of the same bytes are matched too, and the one whose rows find the
/// most tracks is the one reported (Windows-1252 unless another finds more).
pub fn import_m3u_bytes(
    bytes: &[u8],
    file_name: Option<&str>,
    playlist_folder: Option<&FilePath>,
    library: &M3uLibrary,
) -> ImportReport {
    let decoded = decode_playlist_bytes(bytes);
    let mut report = report_of(
        &parse_m3u(&decoded.text),
        decoded.encoding,
        playlist_folder,
        library,
    );
    drop(decoded.text);
    // Nothing to gain once every row found its track.
    if report.encoding == TextEncoding::Windows1252 && !report.is_complete() {
        for (encoding, text) in other_code_page_readings(bytes) {
            let candidate = report_of(&parse_m3u(&text), encoding, playlist_folder, library);
            if candidate.resolved.len() > report.resolved.len() {
                report = candidate;
            }
        }
    }
    if report.name.is_none() {
        report.name = file_name.and_then(playlist_name_from_file_name);
    }
    report
}

fn report_of(
    parsed: &ParsedM3u,
    encoding: TextEncoding,
    playlist_folder: Option<&FilePath>,
    library: &M3uLibrary,
) -> ImportReport {
    let mut report = ImportReport {
        name: parsed.name.clone(),
        encoding,
        entries_total: parsed.entries.len(),
        too_many_entries: parsed.too_many_entries,
        resolved: Vec::new(),
        unresolved: Vec::new(),
        unsupported: Vec::new(),
    };
    for entry in &parsed.entries {
        match library.resolve(entry, playlist_folder) {
            Resolution::Found { track, kind } => report.resolved.push(ResolvedEntry {
                line: entry.line,
                track,
                kind,
            }),
            Resolution::NotFound(reason) => report.unresolved.push(UnresolvedEntry {
                line: entry.line,
                text: entry.locator.clone(),
                reason,
            }),
            Resolution::Unsupported { scheme } => report.unsupported.push(UnsupportedEntry {
                line: entry.line,
                text: entry.locator.clone(),
                scheme,
            }),
        }
    }
    report
}

/// A playlist's name from its file's name: the last path segment without an `.m3u`, `.m3u8` or
/// `.vlc` extension (any case, see [`is_m3u_file_name`]), trimmed; dots and other extensions stay part of the name. `None` when
/// nothing is left.
pub fn playlist_name_from_file_name(file_name: &str) -> Option<String> {
    let name = kt::trim(kt::substring_after_last(
        kt::substring_after_last(file_name, '/'),
        '\\',
    ));
    let lower = name.to_ascii_lowercase();
    let stem = if lower.ends_with(".m3u8") {
        &name[..name.len() - 5]
    } else if lower.ends_with(".m3u") || lower.ends_with(".vlc") {
        &name[..name.len() - 4]
    } else {
        name
    };
    let stem = kt::trim(stem);
    (!stem.is_empty()).then(|| stem.to_string())
}

/// Whether a file or URI's name says it is an M3U playlist (`.m3u` or `.m3u8`, any case; a
/// URI's query or fragment aside), as the phone decides for a file opened without a useful type.
///
/// Also `.vlc` (the desktop's addition): shared-mime-info's `freedesktop.org.xml` gives `*.vlc`
/// the M3U type itself, `audio/x-mpegurl` ("Media playlist", a sub-class of `text/plain`, magic
/// `#EXTM3U`), which the Linux launcher claims, so a file manager hands such files over as M3U.
pub fn is_m3u_file_name(name: &str) -> bool {
    let says_so = |name: &str| {
        let lower = name.to_ascii_lowercase();
        lower.ends_with(".m3u") || lower.ends_with(".m3u8") || lower.ends_with(".vlc")
    };
    // In a plain path `#` and `?` are letters like any other ("Best #1.m3u8").
    says_so(name) || says_so(name.split(['#', '?']).next().unwrap_or(""))
}

/// Creates a playlist from `report`'s found tracks in file order, named as the report says or
/// `fallback_name`. A file none of whose rows found a track makes no playlist: `None`.
pub fn create_playlist_from_import<S: PlaylistStore>(
    playlists: &DefaultPlaylists<S>,
    report: &ImportReport,
    fallback_name: &str,
) -> io::Result<Option<Playlist>> {
    let tracks = report.tracks();
    if tracks.is_empty() {
        return Ok(None);
    }
    let name = report.name.as_deref().unwrap_or(fallback_name);
    playlists.create(name, &tracks).map(Some)
}

/// Appends `report`'s found tracks to the playlist `playlist_id`, in file order after what it
/// holds; tracks it already holds are not added again. The number of tracks added (0 when the
/// playlist is gone).
pub fn add_import_to_playlist<S: PlaylistStore>(
    playlists: &DefaultPlaylists<S>,
    playlist_id: &str,
    report: &ImportReport,
) -> io::Result<usize> {
    let Some(playlist) = playlists.all()?.into_iter().find(|p| p.id == playlist_id) else {
        return Ok(0);
    };
    let held: HashSet<&str> = playlist.track_ids.iter().map(String::as_str).collect();
    let additions: Vec<TrackId> = report
        .tracks()
        .into_iter()
        .filter(|t| !held.contains(t.value()))
        .collect();
    playlists.add_tracks(playlist_id, &additions)?;
    Ok(additions.len())
}

/// How [`create_playlists_from_imports`] went.
#[derive(Debug)]
pub struct PlaylistsCreated {
    /// The playlists made, in the files' order.
    pub created: Vec<Playlist>,
    /// The failure that stopped the run, if one did.
    pub failure: Option<io::Error>,
}

/// One playlist per report that found tracks, in order. A failure stops the run but keeps what
/// was made: importing the same files again would make the first playlists a second time, so
/// the caller says how far it got instead of offering a retry.
pub fn create_playlists_from_imports<S: PlaylistStore>(
    playlists: &DefaultPlaylists<S>,
    reports: &[ImportReport],
    fallback_name: &str,
) -> PlaylistsCreated {
    let mut created = Vec::new();
    for report in reports {
        match create_playlist_from_import(playlists, report, fallback_name) {
            Ok(Some(playlist)) => created.push(playlist),
            Ok(None) => {}
            Err(failure) => {
                return PlaylistsCreated {
                    created,
                    failure: Some(failure),
                };
            }
        }
    }
    PlaylistsCreated {
        created,
        failure: None,
    }
}
