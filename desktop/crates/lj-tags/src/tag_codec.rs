// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagCodec.kt (TagCodec.recognizes/read/readCover, TagCodecs.forSource/read/readCover;
// plan, planSafely, audioDigest, inventory, EditChecks and Digests are write path)

use crate::flac_tag_codec;
use crate::id3_tag_codec;
use crate::mp4_tag_codec;
use crate::ogg_tag_codec;
use crate::pictures::ImageProbe;
use crate::tag_io::{RandomAccessSource, Reader, Source};
use crate::tag_model::{CoverPicture, TagSnapshot};

/// Bytes a codec is shown to recognise its container.
pub const HEAD_BYTES: i32 = 64;

/// The largest cover [`read_cover`] hands out by default.
pub const MAX_COVER_BYTES: i32 = 16 << 20;

/// One container format's tags. Kotlin's `TagCodec` objects, as a closed set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Flac,
    Ogg,
    Mp4,
    Id3,
}

// ID3 last: an ID3v2 tag in front of FLAC, Ogg or MP4 must reach the ID3 codec, which refuses it.
const ALL: [Codec; 4] = [Codec::Flac, Codec::Ogg, Codec::Mp4, Codec::Id3];

impl Codec {
    /// True when `head` (the first [`HEAD_BYTES`] bytes, or fewer) is this container.
    pub fn recognizes(self, head: &[u8]) -> bool {
        match self {
            Codec::Flac => flac_tag_codec::recognizes(head),
            Codec::Ogg => ogg_tag_codec::recognizes(head),
            Codec::Mp4 => mp4_tag_codec::recognizes(head),
            Codec::Id3 => id3_tag_codec::recognizes(head),
        }
    }

    pub fn read_from(self, source: &dyn Source) -> TagSnapshot {
        match self {
            Codec::Flac => flac_tag_codec::read(source),
            Codec::Ogg => ogg_tag_codec::read(source),
            Codec::Mp4 => mp4_tag_codec::read(source),
            Codec::Id3 => id3_tag_codec::read(source),
        }
    }

    pub fn read_cover_from(self, source: &dyn Source) -> Option<CoverPicture> {
        match self {
            Codec::Flac => flac_tag_codec::read_cover(source),
            Codec::Ogg => ogg_tag_codec::read_cover(source),
            Codec::Mp4 => mp4_tag_codec::read_cover(source),
            Codec::Id3 => id3_tag_codec::read_cover(source),
        }
    }

    pub fn identity_comments_from(self, source: &dyn Source) -> Option<Vec<(String, String)>> {
        match self {
            Codec::Flac => flac_tag_codec::identity_comments(source),
            Codec::Ogg => ogg_tag_codec::identity_comments(source),
            Codec::Mp4 => mp4_tag_codec::identity_comments(source),
            Codec::Id3 => id3_tag_codec::identity_comments(source),
        }
    }

    /// What the file says; a snapshot with a refusal when it cannot be edited.
    pub fn read(self, source: &dyn RandomAccessSource) -> std::io::Result<TagSnapshot> {
        let reader = Reader::new(source);
        let snapshot = self.read_from(&reader);
        reader.finish(snapshot)
    }

    /// The picture [`Codec::read`]'s cover describes, as stored.
    pub fn read_cover(
        self,
        source: &dyn RandomAccessSource,
    ) -> std::io::Result<Option<CoverPicture>> {
        let reader = Reader::new(source);
        let cover = self.read_cover_from(&reader);
        reader.finish(cover)
    }
}

pub fn for_source_inner(source: &dyn Source) -> Option<Codec> {
    if source.length() <= 0 {
        return None;
    }
    let head = source.read(0, source.length().min(i64::from(HEAD_BYTES)))?;
    ALL.into_iter().find(|c| c.recognizes(&head))
}

/// Picks a file's codec from its first bytes.
pub fn for_source(source: &dyn RandomAccessSource) -> std::io::Result<Option<Codec>> {
    let reader = Reader::new(source);
    let codec = for_source_inner(&reader);
    reader.finish(codec)
}

pub fn read_inner(source: &dyn Source) -> Option<TagSnapshot> {
    for_source_inner(source).map(|c| c.read_from(source))
}

/// The file's tags, or `None` when no codec recognises it.
pub fn read(source: &dyn RandomAccessSource) -> std::io::Result<Option<TagSnapshot>> {
    let reader = Reader::new(source);
    let snapshot = read_inner(&reader);
    reader.finish(snapshot)
}

pub fn read_cover_inner(source: &dyn Source, max_bytes: i32) -> Option<CoverPicture> {
    let stored = for_source_inner(source)?.read_cover_from(source)?;
    if stored.bytes.len() as i64 > i64::from(max_bytes) {
        return None;
    }
    let Some(probed) = ImageProbe::probe(&stored.bytes).map(|i| i.mime) else {
        return Some(stored);
    };
    if probed == stored.mime {
        Some(stored)
    } else {
        Some(CoverPicture {
            bytes: stored.bytes,
            mime: probed,
        })
    }
}

/// The file's cover, its bytes named by what they probe as; `None` when there is none, no codec
/// recognises the file, or the picture is over `max_bytes`.
pub fn read_cover(
    source: &dyn RandomAccessSource,
    max_bytes: i32,
) -> std::io::Result<Option<CoverPicture>> {
    let reader = Reader::new(source);
    let cover = read_cover_inner(&reader, max_bytes);
    reader.finish(cover)
}
