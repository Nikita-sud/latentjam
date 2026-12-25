// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagCodec.kt (EditChecks and Digests live in write_plan.rs)

use crate::flac_tag_codec;
use crate::id3_reading;
use crate::id3_tag_codec;
use crate::mp4_tag_codec;
use crate::ogg_tag_codec;
use crate::pictures::ImageProbe;
use crate::tag_io::{RandomAccessSource, Reader, Source};
use crate::tag_model::{CoverPicture, TagEdits, TagRefusal, TagSnapshot};
use crate::write_plan::WritePlan;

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

    /// The tags as the library takes them: the first of several values where an album would come
    /// apart by them, and of a file the editor leaves alone what can be read, still refused.
    pub fn read_first_values(self, source: &dyn Source) -> TagSnapshot {
        match self {
            Codec::Flac => flac_tag_codec::read_first_values(source),
            Codec::Ogg => ogg_tag_codec::read_first_values(source),
            Codec::Mp4 => mp4_tag_codec::read_first_values(source),
            Codec::Id3 => id3_tag_codec::read_first_values(source),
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

    /// How to apply `edits`. Never writes; the caller executes the plan.
    pub fn plan_from(self, source: &dyn Source, edits: &TagEdits) -> WritePlan {
        match self {
            Codec::Flac => flac_tag_codec::plan(source, edits),
            Codec::Ogg => ogg_tag_codec::plan(source, edits),
            Codec::Mp4 => mp4_tag_codec::plan(source, edits),
            Codec::Id3 => id3_tag_codec::plan(source, edits),
        }
    }

    /// CRC-32 over exactly the bytes no edit may change; `None` when unreadable.
    pub fn audio_digest(self, source: &dyn Source) -> Option<i64> {
        match self {
            Codec::Flac => flac_tag_codec::audio_digest(source),
            Codec::Ogg => ogg_tag_codec::audio_digest(source),
            Codec::Mp4 => mp4_tag_codec::audio_digest(source),
            Codec::Id3 => id3_tag_codec::audio_digest(source),
        }
    }

    /// An identity for everything the editor does not own, in file order.
    pub fn inventory(self, source: &dyn Source) -> Vec<String> {
        match self {
            Codec::Flac => flac_tag_codec::inventory(source),
            Codec::Ogg => ogg_tag_codec::inventory(source),
            Codec::Mp4 => mp4_tag_codec::inventory(source),
            Codec::Id3 => id3_tag_codec::inventory(source),
        }
    }

    /// [`Codec::plan_from`] over a file; the first read error is the error.
    pub fn plan(
        self,
        source: &dyn RandomAccessSource,
        edits: &TagEdits,
    ) -> std::io::Result<WritePlan> {
        let reader = Reader::new(source);
        let plan = self.plan_from(&reader, edits);
        reader.finish(plan)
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
    let codec = for_source_inner(source)?;
    offered(codec.read_cover_from(source)?, max_bytes)
}

/// The cover of a file the editor leaves alone, as [`read_cover_inner`] gives that of the others.
pub fn read_refused_cover(source: &dyn Source, max_bytes: i32) -> Option<CoverPicture> {
    match for_source_inner(source)? {
        Codec::Flac => None,
        Codec::Ogg => offered(ogg_tag_codec::read_refused_cover(source)?, max_bytes),
        Codec::Mp4 => offered(mp4_tag_codec::read_refused_cover(source)?, max_bytes),
        Codec::Id3 => id3_reading::read_cover(source, max_bytes),
    }
}

/// `stored`, unless it is too large, named by what its bytes probe as.
pub(crate) fn offered(stored: CoverPicture, max_bytes: i32) -> Option<CoverPicture> {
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

/// The plan of the codec that recognises the file; `UnsupportedFormat` when none does.
pub fn plan(source: &dyn RandomAccessSource, edits: &TagEdits) -> std::io::Result<WritePlan> {
    let reader = Reader::new(source);
    let plan = match for_source_inner(&reader) {
        Some(codec) => codec.plan_from(&reader, edits),
        None => WritePlan::Refused(TagRefusal::UnsupportedFormat),
    };
    reader.finish(plan)
}

/// [`Codec::plan`], where a codec that fails (a read error, a plan breaking its own invariants,
/// an index past an array) is a refusal: a codec bug must cost the user an edit, never reach the
/// writer. Kotlin catches every exception here; Rust has no exceptions in the codecs, so this
/// maps a read error and, as a belt in builds that unwind, a panic.
pub fn plan_safely(codec: Codec, source: &dyn RandomAccessSource, edits: &TagEdits) -> WritePlan {
    let attempt =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| codec.plan(source, edits)));
    match attempt {
        Ok(Ok(plan)) => plan,
        _ => WritePlan::Refused(TagRefusal::PlanInconsistent),
    }
}
