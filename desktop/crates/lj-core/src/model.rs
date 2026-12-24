// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Stable identity of a track. Built only by [`track_key`]; what counts as the same path on each
/// OS (Windows compares without case) is decided in [`crate::pathcodec::key`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TrackId(pub String);

/// The id of the track stored at `path`.
pub fn track_key(path: &Path) -> TrackId {
    TrackId(crate::pathcodec::key(path))
}

/// What a tag reader finds in a file. Every field is optional because real files lack any of them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TagInfo {
    pub title: Option<String>,
    /// A set, not one string: "A feat. B" is two artists once tags say so. One credit as written
    /// when they do not.
    pub artists: Vec<String>,
    /// The credit as written, where the tags also list the artists one by one: `artists` is that
    /// list then, and one credit without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<i32>,
    /// The year of the first release, when the tags keep it apart from `year` (a reissue's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_year: Option<i32>,
    pub genre: Option<String>,
    pub duration_ms: u64,
    /// Part of the file could not be read just then (not: is damaged), so something may be missing
    /// here. The file is read again by the next scan.
    #[serde(skip)]
    pub incomplete: bool,
}

/// One playable file of the library.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: TrackId,
    pub path: PathBuf,
    pub title: String,
    pub artists: Vec<String>,
    /// As [`TagInfo::credit`].
    pub credit: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub year: Option<i32>,
    /// As [`TagInfo::original_year`].
    pub original_year: Option<i32>,
    pub genre: Option<String>,
    pub duration_ms: u64,
    pub file_size: u64,
    /// Modification time in milliseconds since the Unix epoch; only compared, never shown.
    pub mtime_ms: i64,
    /// When the song joined the library ("Date added"), in the same measure: what the scan knows
    /// of it, `mtime_ms` for a file no scan has seen.
    pub added_ms: i64,
}

impl Track {
    /// Builds a track from a file's tags. A missing title falls back to the file name so the list
    /// never shows an empty row.
    pub fn from_tags(path: PathBuf, tags: TagInfo, file_size: u64, mtime_ms: i64) -> Track {
        let title = tags
            .title
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| file_stem(&path));
        Track {
            id: track_key(&path),
            path,
            title,
            artists: tags.artists,
            credit: tags.credit,
            album: tags.album,
            album_artist: tags.album_artist,
            track_number: tags.track_number,
            disc_number: tags.disc_number,
            year: tags.year,
            original_year: tags.original_year,
            genre: tags.genre,
            duration_ms: tags.duration_ms,
            file_size,
            mtime_ms,
            added_ms: mtime_ms,
        }
    }

    /// The artists joined, as SMART and the listening history know the song.
    pub fn artist_line(&self) -> String {
        self.artists.join(", ")
    }

    /// The credit as the tags write it, for display.
    pub fn credit_line(&self) -> String {
        self.credit.clone().unwrap_or_else(|| self.artist_line())
    }

    pub fn tags(&self) -> TagInfo {
        TagInfo {
            title: Some(self.title.clone()),
            artists: self.artists.clone(),
            credit: self.credit.clone(),
            album: self.album.clone(),
            album_artist: self.album_artist.clone(),
            track_number: self.track_number,
            disc_number: self.disc_number,
            year: self.year,
            original_year: self.original_year,
            genre: self.genre.clone(),
            duration_ms: self.duration_ms,
            incomplete: false,
        }
    }
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `m:ss` or `h:mm:ss`.
pub fn format_duration(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_falls_back_to_file_name() {
        let t = Track::from_tags(PathBuf::from("x/Song name.mp3"), TagInfo::default(), 1, 2);
        assert_eq!(t.title, "Song name");
    }

    #[test]
    fn durations_format() {
        assert_eq!(format_duration(0), "0:00");
        assert_eq!(format_duration(65_400), "1:05");
        assert_eq!(format_duration(3_725_000), "1:02:05");
    }
}
