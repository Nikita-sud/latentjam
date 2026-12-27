// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: core/library/.../library/tags (incl. write/), TrackNumbers.kt, ArtistCredits.kt

//! Embedded tag reading and writing for ID3v1/ID3v2, FLAC, Ogg (Vorbis, Opus) and MP4, ported
//! from the app's Kotlin `library.tags` package: the readers, the write planners, the edited-copy
//! writer, the verification, and the journaled durable writer with its recovery.

// Index loops are kept where they follow the formulas of the specification or of the reference code.
#![allow(clippy::needless_range_loop)]
// Denied, not forbidden: only write/std_files.rs's `extended` and `names` modules may call the
// system, for the extended attributes, access lists and number of names std has no call for.
// Each call there says why it is sound.
#![deny(unsafe_code)]
// The code keeps the Kotlin shape (when-branches, if-chains) so it can be compared line by line.
#![allow(
    clippy::collapsible_match,
    clippy::if_same_then_else,
    clippy::chunks_exact_to_as_chunks
)]

pub mod artist_credits;
pub mod checksums;
pub mod edited_copy;
pub mod embedded_lyrics;
pub mod flac_tag_codec;
pub mod genre_tags;
pub mod id3_codec;
pub mod id3_facts_prefix;
pub mod id3_model;
mod id3_reading;
pub mod id3_tag_codec;
pub mod id3_tags;
pub mod id3_text;
pub mod id3v1;
pub mod id3v22_album_probe;
pub mod kt;
pub mod matroska;
pub mod mp4_album_probe;
pub mod mp4_boxes;
pub mod mp4_tag_codec;
mod ogg_comment_reader;
pub mod ogg_pages;
pub mod ogg_tag_codec;
pub mod pictures;
pub mod riff;
pub mod sidecar_lyrics;
pub mod tag_codec;
pub mod tag_facts;
pub mod tag_io;
pub mod tag_model;
pub mod tag_values;
pub mod tag_verification;
pub mod text_repair;
pub mod track_identity_tags;
pub mod track_numbers;
pub mod vorbis_comments;
pub mod write;
pub mod write_plan;

pub use embedded_lyrics::{LyricLine, Lyrics};
pub use tag_codec::{Codec, MAX_COVER_BYTES};
pub use tag_facts::EmbeddedTagFacts;
pub use tag_io::{ByteArraySource, FileSource, RandomAccessSource};
pub use tag_model::{CoverInfo, CoverPicture, OriginalDate, TagFormat, TagRefusal, TagSnapshot};
pub use track_identity_tags::TrackRecordingIds;

/// The tag facts of a file in one pass over its metadata: Kotlin's
/// `TagFacts.embedded(RandomAccessSource)`. `None` only when the source fails to read (an I/O
/// error); a file that was read always gets an answer, with `album_known` false when its album
/// cannot be judged.
pub fn read_facts(source: &dyn RandomAccessSource) -> Option<EmbeddedTagFacts> {
    if let Ok(Some(comments)) = matroska::comments(source) {
        return Some(tag_facts::from_comments(&comments));
    }
    let reader = tag_io::Reader::new(source);
    let facts = riff::read_facts(&reader).unwrap_or_else(|| tag_facts::embedded(&reader));
    reader.finish(facts).ok()
}

/// The file's tags as the library takes them, or `None` when no codec recognises it: as the editor
/// shows them, but the first value only where an MP4 file stores a genre or an artist as a list, or
/// a FLAC or Ogg file several album artists. A file the editor leaves alone is refused here too, but
/// with the fields that can be read, which are only to be shown.
pub fn read_tags(source: &dyn RandomAccessSource) -> std::io::Result<Option<TagSnapshot>> {
    let Some(codec) = tag_codec::for_source(source)? else {
        return Ok(None);
    };
    let reader = tag_io::Reader::new(source);
    let tags = codec.read_first_values(&reader);
    reader.finish(Some(tags))
}

/// The file's tags as the editor shows them, else those of a Matroska, WebM, WAV or AIFF file,
/// which are read only ([`matroska::read_snapshot`], [`riff::read_snapshot`]: refused, so nothing
/// offers to save them).
pub fn read_tags_to_show(source: &dyn RandomAccessSource) -> std::io::Result<Option<TagSnapshot>> {
    if let Some(t) = tag_codec::read(source)? {
        return Ok(Some(t));
    }
    match matroska::read_snapshot(source)? {
        Some(t) => Ok(Some(t)),
        None => riff::read_snapshot(source),
    }
}

/// The file's cover, at most `max_bytes` long (Kotlin's default is [`MAX_COVER_BYTES`]). For
/// Matroska and WebM, which no tag codec takes, the cover attachment ([`matroska`]), for WAV and
/// AIFF the one of the tag inside ([`riff`]). A file the editor leaves alone gives its cover all
/// the same where that can be read.
pub fn read_cover(
    source: &dyn RandomAccessSource,
    max_bytes: i32,
) -> std::io::Result<Option<CoverPicture>> {
    if let Some(c) = tag_codec::read_cover(source, max_bytes)? {
        return Ok(Some(c));
    }
    let reader = tag_io::Reader::new(source);
    let refused = tag_codec::read_refused_cover(&reader, max_bytes);
    if let Some(c) = reader.finish(refused)? {
        return Ok(Some(c));
    }
    if let Some(c) = matroska::read_cover(source, max_bytes)? {
        return Ok(Some(c));
    }
    let inside = riff::read_cover(&reader, max_bytes);
    reader.finish(inside)
}

/// The file's embedded lyrics.
pub fn read_lyrics(source: &dyn RandomAccessSource) -> std::io::Result<Option<Lyrics>> {
    if let Some(comments) = matroska::comments(source)? {
        return Ok(embedded_lyrics::from_comments(Some(&comments)));
    }
    if let Some(lyrics) = embedded_lyrics::read(source)? {
        return Ok(Some(lyrics));
    }
    let reader = tag_io::Reader::new(source);
    let lyrics = id3_reading::read_lyrics(&reader).or_else(|| riff::read_lyrics(&reader));
    reader.finish(lyrics)
}
