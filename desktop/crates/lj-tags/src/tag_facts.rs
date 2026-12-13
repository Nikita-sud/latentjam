// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagFacts.kt

use crate::genre_tags::{self, ByteSource};
use crate::id3_codec;
use crate::id3_tag_codec;
use crate::id3_tags;
use crate::id3v22_album_probe;
use crate::kt;
use crate::mp4_album_probe;
use crate::tag_codec;
use crate::tag_io::Source;

/// The tag facts the system scanner loses, read in one pass over a file's metadata.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedTagFacts {
    pub genres: Vec<String>,
    /// The credited individuals (Picard `ARTISTS`, `TXXX:ARTISTS`, or a multi-valued `TPE1`).
    pub artists: Vec<String>,
    pub original_year: Option<i32>,
    /// The `LANGUAGE`/`TLAN` value verbatim.
    pub language: Option<String>,
    /// The album's artist verbatim (`ALBUMARTIST`, ID3 `TPE2`).
    pub album_artist: Option<String>,
    /// The file's own year (`DATE`/`YEAR`, ID3 `TDRC`/`TYER`).
    pub year: Option<i32>,
    /// The album the file names (`ALBUM`, ID3 `TALB`).
    pub album: Option<String>,
    /// False when the tag was read only in part, so a `None` album may be one not reached.
    pub album_known: bool,
    /// How long the file plays, from its own header; only MP4 has a path for it. Not a tag.
    pub duration_ms: Option<i64>,
}

impl Default for EmbeddedTagFacts {
    fn default() -> EmbeddedTagFacts {
        EmbeddedTagFacts {
            genres: Vec::new(),
            artists: Vec::new(),
            original_year: None,
            language: None,
            album_artist: None,
            year: None,
            album: None,
            album_known: true,
            duration_ms: None,
        }
    }
}

impl EmbeddedTagFacts {
    pub fn is_empty(&self) -> bool {
        self.genres.is_empty()
            && self.artists.is_empty()
            && self.original_year.is_none()
            && self.language.is_none()
            && self.album_artist.is_none()
            && self.year.is_none()
            && self.album.is_none()
    }

    pub fn album_only(album: Option<String>) -> EmbeddedTagFacts {
        EmbeddedTagFacts {
            album,
            ..EmbeddedTagFacts::default()
        }
    }
}

/// Rejects placeholder garbage ("0000", "9999"), nothing more.
const YEAR_RANGE: std::ops::RangeInclusive<i32> = 1000..=2999;
const MAX_ARTISTS: usize = 10;
const MAX_GENRES: usize = 8;
const MAX_LANGUAGE_CHARS: usize = 32;

/// Container-sniffing single-pass read over a stream.
pub fn embedded_stream(source: &mut dyn ByteSource) -> Option<EmbeddedTagFacts> {
    genre_tags::embedded_comments_stream(source).map(|c| from_comments(&c))
}

/// Kotlin's `TagFacts.embedded(RandomAccessSource)` over the internal source.
pub fn embedded(source: &dyn Source) -> EmbeddedTagFacts {
    match genre_tags::embedded_comments(source) {
        Some(comments) => from_comments(&comments),
        None => mp4_album_probe::read(source).unwrap_or_else(|| album_alone(source)),
    }
}

/// What a file none of the facts readers takes says of its album, and nothing else.
fn album_alone(source: &dyn Source) -> EmbeddedTagFacts {
    if let Some(facts) = id3v22_album_probe::read(source) {
        return facts;
    }
    let head = source.read(0, source.length().min(i64::from(tag_codec::HEAD_BYTES)));
    if let Some(head) = head {
        if !id3_codec::looks_like_tag(&head) && id3_tags::can_prepend_tag(&head) {
            let snapshot = id3_tag_codec::read(source);
            if snapshot.refusal.is_none() {
                let album = snapshot
                    .album
                    .as_deref()
                    .map(|a| kt::trim(a).to_string())
                    .filter(|a| !a.is_empty());
                return EmbeddedTagFacts::album_only(album);
            }
        }
    }
    EmbeddedTagFacts {
        album_known: false,
        ..EmbeddedTagFacts::default()
    }
}

fn trimmed(value: &str) -> Option<String> {
    let t = kt::trim(value);
    (!t.is_empty()).then(|| t.to_string())
}

/// Facts from decoded `KEY=value`-style entries (Vorbis comments or mapped ID3 frames).
pub fn from_comments(comments: &[(String, String)]) -> EmbeddedTagFacts {
    let mut genres: Vec<String> = Vec::new();
    let mut artists_plural: Vec<String> = Vec::new();
    let mut artist_fields: Vec<String> = Vec::new();
    let mut original_year: Option<i32> = None;
    let mut language: Option<String> = None;
    let mut album_artist: Option<String> = None;
    let mut year: Option<i32> = None;
    let mut album: Option<String> = None;
    let mut complete = true;
    for (raw_key, value) in comments {
        let key = kt::uppercase(raw_key);
        match key.as_str() {
            "GENRE" => genres.push(value.clone()),
            "ARTISTS" => artists_plural.extend(split_artists(value)),
            "ARTIST" => artist_fields.push(kt::trim(value).to_string()),
            "ORIGINALYEAR" | "ORIGINALDATE" | "TDOR" | "TORY" => {
                if original_year.is_none() {
                    original_year = parse_year(value);
                }
            }
            "DATE" | "YEAR" | "TDRC" | "TYER" => {
                if year.is_none() {
                    year = parse_year(value);
                }
            }
            "ALBUMARTIST" | "ALBUM ARTIST" | "ALBUM_ARTIST" | "TPE2" => {
                if album_artist.is_none() {
                    album_artist = trimmed(value);
                }
            }
            k if k == genre_tags::INCOMPLETE => complete = false,
            "ALBUM" | "TALB" => {
                if album.is_none() {
                    album = trimmed(value);
                }
            }
            "LANGUAGE" | "TLAN" => {
                if language.is_none() {
                    language = trimmed(value).filter(|l| kt::len16(l) <= MAX_LANGUAGE_CHARS);
                }
            }
            _ => {}
        }
    }
    // Several ARTIST fields are a real multi-credit; a single one is the display string.
    let artists = if !artists_plural.is_empty() {
        artists_plural
    } else if artist_fields.len() > 1 {
        artist_fields
    } else {
        Vec::new()
    };
    let mut genres = kt::distinct_by_lowercase(
        genres
            .iter()
            .flat_map(|g| genre_tags::split(Some(g)))
            .collect(),
    );
    genres.truncate(MAX_GENRES);
    let mut artists = kt::distinct_by_lowercase(
        artists
            .iter()
            .map(|a| kt::trim(a).to_string())
            .filter(|a| !a.is_empty())
            .collect(),
    );
    artists.truncate(MAX_ARTISTS);
    let album_known = complete || album.is_some();
    EmbeddedTagFacts {
        genres,
        artists,
        original_year,
        language,
        album_artist,
        year,
        album,
        album_known,
        duration_ms: None,
    }
}

/// `TXXX:ARTISTS` values arrive NUL- or semicolon-joined; a space never separates.
pub fn split_artists(value: &str) -> Vec<String> {
    value
        .split(['\0', ';'])
        .map(|v| kt::trim(v).to_string())
        .filter(|v| !v.is_empty())
        .collect()
}

/// The first four UTF-16 units of the trimmed value as a year in 1000..=2999.
pub fn parse_year(value: &str) -> Option<i32> {
    let digits = kt::take16(kt::trim(value), 4);
    kt::to_int_or_null(&digits).filter(|y| YEAR_RANGE.contains(y))
}
