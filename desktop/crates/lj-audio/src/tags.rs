// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::path::Path;

use lj_core::{Error, Result, TagInfo, TagReader};
use lofty::prelude::*;
use lofty::tag::{ItemKey, Tag};

/// Reads tags and duration with lofty. lofty knows more tag formats than symphonia's own metadata
/// readers (Opus files included) and does not decode audio to find the length.
#[derive(Default)]
pub struct LoftyTagReader;

impl TagReader for LoftyTagReader {
    fn read(&self, path: &Path) -> Result<TagInfo> {
        let file = lofty::read_from_path(path).map_err(|e| Error::Decode(e.to_string()))?;
        let duration_ms = file.properties().duration().as_millis() as u64;
        let mut info = TagInfo {
            duration_ms,
            ..Default::default()
        };
        // The primary tag is the format's own; files with only a foreign tag (ID3 in a FLAC) still
        // count.
        if let Some(tag) = file.primary_tag().or_else(|| file.first_tag()) {
            fill(&mut info, tag);
        }
        Ok(info)
    }
}

fn clean(s: &str) -> Option<String> {
    let t = s.trim().trim_matches('\0').trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn fill(info: &mut TagInfo, tag: &Tag) {
    info.title = tag.title().and_then(|s| clean(&s));
    info.album = tag.album().and_then(|s| clean(&s));
    info.genre = tag.genre().and_then(|s| clean(&s));
    info.album_artist = tag.get_string(ItemKey::AlbumArtist).and_then(clean);
    info.track_number = tag.track();
    info.disc_number = tag.disk();
    info.year = tag.date().map(|d| i32::from(d.year));
    // Some formats store several artist values; keep each as its own entry.
    let mut artists: Vec<String> = tag
        .get_strings(ItemKey::TrackArtist)
        .filter_map(clean)
        .collect();
    if artists.is_empty() {
        artists = tag
            .get_strings(ItemKey::TrackArtists)
            .filter_map(clean)
            .collect();
    }
    artists.dedup();
    info.artists = artists;
}
