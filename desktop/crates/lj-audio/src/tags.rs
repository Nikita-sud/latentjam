// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;

use lj_core::{Error, Result, TagInfo, TagReader};
use lj_tags::tag_values::parse_year;
use lj_tags::FileSource;

use crate::durations::duration_ms;

/// Reads tags with the app's own tag code (the same rules as on the phones) and the playing time
/// from the container's header.
#[derive(Default)]
pub struct OwnTagReader;

impl TagReader for OwnTagReader {
    fn read(&self, path: &Path) -> Result<TagInfo> {
        let source = FileSource::open(path).map_err(|e| Error::Decode(e.to_string()))?;
        let mut info = TagInfo {
            duration_ms: duration_ms(&source).unwrap_or(0),
            ..Default::default()
        };
        let tags = lj_tags::read_tags(&source).map_err(|e| Error::Decode(e.to_string()))?;
        if let Some(t) = tags {
            info.title = t.title;
            // The credited individuals when the tag lists them, else the one display credit.
            info.artists = if t.artists.is_empty() {
                t.artist.into_iter().collect()
            } else {
                t.artists
            };
            info.album = t.album;
            info.album_artist = t.album_artist;
            info.genre = t.genre;
            info.year = t.year.as_deref().and_then(parse_year);
            info.track_number = t.track_number.and_then(|n| u32::try_from(n).ok());
            info.disc_number = t.disc_number.and_then(|n| u32::try_from(n).ok());
        } else if let Some(t) =
            lj_tags::matroska::read_tags(&source).map_err(|e| Error::Decode(e.to_string()))?
        {
            // Matroska and WebM: read only (no tag codec edits them), same field rules.
            info.title = t.title;
            info.artists = if t.artists.is_empty() {
                t.artist.into_iter().collect()
            } else {
                t.artists
            };
            info.album = t.album;
            info.album_artist = t.album_artist;
            info.genre = t.genre;
            info.year = t.year.as_deref().and_then(parse_year);
            info.track_number = t.track_number.and_then(|n| u32::try_from(n).ok());
            info.disc_number = t.disc_number.and_then(|n| u32::try_from(n).ok());
        }
        info.original_year = lj_tags::read_facts(&source).and_then(|f| f.original_year);
        Ok(info)
    }
}
