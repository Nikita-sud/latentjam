// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TrackIdentityTags.kt

use std::cell::Cell;
use std::collections::BTreeSet;

use crate::kt;
use crate::tag_codec;
use crate::tag_io::{RandomAccessSource, Reader, Source};

/// Evidence for relocating a file, never a replacement for the app's own track id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackIdentityTags {
    pub release_track: Option<String>,
    pub recording: Option<String>,
}

/// Lower-case hex UUID, whole string.
fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, &c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_digit() || (b'a'..=b'f').contains(&c),
        })
}

/// `[A-Z]{2}[A-Z0-9]{3}[0-9]{7}`, whole string.
fn is_isrc(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 12
        && b.iter().enumerate().all(|(i, &c)| match i {
            0 | 1 => c.is_ascii_uppercase(),
            2..=4 => c.is_ascii_uppercase() || c.is_ascii_digit(),
            _ => c.is_ascii_digit(),
        })
}

fn identity_key(name: &str) -> String {
    let filtered: String = name.chars().filter(|&c| c != ' ' && c != '_').collect();
    kt::uppercase(&filtered)
}

impl TrackIdentityTags {
    /// Repeated identical tags are fine; conflicting, malformed or multi-valued ids are not.
    pub fn from(comments: &[(String, String)]) -> TrackIdentityTags {
        let mut malformed = false;
        let mut unique = |key: &str| -> Option<String> {
            let values: Vec<String> = comments
                .iter()
                .filter(|(name, _)| identity_key(name) == key)
                .map(|(_, v)| kt::lowercase(kt::trim(v)))
                .collect();
            let mut distinct: Vec<&String> = Vec::new();
            for v in &values {
                if !distinct.contains(&v) {
                    distinct.push(v);
                }
            }
            let result = match distinct.as_slice() {
                [only]
                    if is_uuid(only) && only.as_str() != "00000000-0000-0000-0000-000000000000" =>
                {
                    Some((*only).clone())
                }
                _ => None,
            };
            if !values.is_empty() && result.is_none() {
                malformed = true;
            }
            result
        };
        let release = unique("MUSICBRAINZRELEASETRACKID");
        let recording = unique("MUSICBRAINZTRACKID");
        if malformed {
            TrackIdentityTags::default()
        } else {
            TrackIdentityTags {
                release_track: release,
                recording,
            }
        }
    }
}

/// Bounded metadata reads only.
pub fn read_track_identity_tags(
    source: &dyn RandomAccessSource,
) -> std::io::Result<Option<TrackIdentityTags>> {
    let reader = Reader::new(source);
    let tags = bounded_identity_comments(&reader).map(|c| TrackIdentityTags::from(&c));
    reader.finish(tags)
}

/// What says two files hold one recording: the MusicBrainz recording id and the ISRCs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackRecordingIds {
    pub recording: Option<String>,
    /// Every valid ISRC, normalised (upper case, no hyphens). Kotlin keeps a set; order here is sorted.
    pub isrcs: BTreeSet<String>,
}

impl TrackRecordingIds {
    pub fn is_empty(&self) -> bool {
        self.recording.is_none() && self.isrcs.is_empty()
    }
}

/// The recording ids in the source's tags (at most 8 MiB read, never the audio); `None` when the
/// metadata cannot be read completely.
pub fn read_track_recording_ids(
    source: &dyn RandomAccessSource,
) -> std::io::Result<Option<TrackRecordingIds>> {
    let reader = Reader::new(source);
    let ids = bounded_identity_comments(&reader).map(|c| track_recording_ids_of(&c));
    reader.finish(ids)
}

/// A file listing more ISRCs than this is not describing one recording: none is trusted.
const MAX_ISRCS: usize = 16;

pub fn track_recording_ids_of(comments: &[(String, String)]) -> TrackRecordingIds {
    // The recording id alone: a malformed release-track id must not erase it here.
    let recording_only: Vec<(String, String)> = comments
        .iter()
        .filter(|(k, _)| identity_key(k) == "MUSICBRAINZTRACKID")
        .cloned()
        .collect();
    let recording = TrackIdentityTags::from(&recording_only).recording;
    let mut isrcs: Vec<String> = Vec::new();
    'outer: for (_, value) in comments.iter().filter(|(k, _)| identity_key(k) == "ISRC") {
        for part in value.split([';', ',', '/', '\0']) {
            let filtered: String = part
                .chars()
                .filter(|&c| c != '-' && c != ' ' && c != '\t')
                .collect();
            let normal = kt::uppercase(&filtered);
            if is_isrc(&normal) && !isrcs.contains(&normal) {
                isrcs.push(normal);
                if isrcs.len() > MAX_ISRCS {
                    break 'outer;
                }
            }
        }
    }
    let isrcs = if isrcs.len() > MAX_ISRCS {
        BTreeSet::new()
    } else {
        isrcs.into_iter().collect()
    };
    TrackRecordingIds { recording, isrcs }
}

/// A source that hands out at most 8 MiB in all; past that a read answers `None`.
struct Bounded<'a> {
    source: &'a dyn Source,
    remaining: Cell<i64>,
}

impl Source for Bounded<'_> {
    fn length(&self) -> i64 {
        self.source.length()
    }

    fn read(&self, offset: i64, count: i64) -> Option<Vec<u8>> {
        if count < 0 || count > self.remaining.get() {
            return None;
        }
        self.remaining.set(self.remaining.get() - count);
        self.source.read(offset, count)
    }
}

pub fn bounded_identity_comments(source: &dyn Source) -> Option<Vec<(String, String)>> {
    let bounded = Bounded {
        source,
        remaining: Cell::new(8 * 1024 * 1024),
    };
    // Incomplete or oversized metadata is unknown.
    match tag_codec::for_source_inner(&bounded) {
        None => Some(Vec::new()),
        Some(codec) => codec.identity_comments_from(&bounded),
    }
}
