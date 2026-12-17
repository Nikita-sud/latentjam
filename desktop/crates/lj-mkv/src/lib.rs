// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Matroska and WebM audio, written from the public specifications with no third-party code:
//! RFC 8794 (EBML), RFC 9559 (Matroska) and the IETF CELLAR codec mapping.
//!
//! [`MkvDemuxer`] reads the structure of a file (EBML header, Segment, SeekHead, Info, Tracks,
//! Cues) without reading its clusters into memory, picks one audio track and then hands out
//! that track's blocks one at a time, each split into its frames (all three lacings). It seeks
//! with the Cues, or without them by walking the cluster headers. [`read_meta`] reads what the
//! library needs (the segment's length, the audio track, the Tags and the attachments' places)
//! and [`read_attachment`] streams one attachment's bytes, size-capped.
//!
//! The parser never trusts a size: every element is capped by its parent and by the file, every
//! count by the bytes that could hold it; unknown-size Segments and Clusters (live recordings)
//! end at the next element of their own level or higher. Damage inside a cluster is skipped by
//! looking for the next Cluster. Codec data is not interpreted here: the decoders do that.

#![forbid(unsafe_code)]

mod demux;
pub mod ebml;
mod io;
mod meta;
#[cfg(any(test, feature = "mux"))]
pub mod mux;
#[cfg(test)]
mod tests;

use std::fmt;

pub use demux::{BlockInfo, MkvDemuxer, SegmentInfo, TrackInfo};
pub use meta::{read_attachment, read_meta, Attachment, Meta, SimpleTag, Tag};

/// What can go wrong reading a Matroska file.
#[derive(Debug)]
pub enum MkvError {
    /// The content is not EBML with DocType "matroska" or "webm".
    NotMatroska,
    /// A Matroska file this crate does not read (no audio track, compressed or encrypted
    /// frames, an EBML variant with longer IDs), with the reason.
    Unsupported(String),
    /// Damaged beyond what can be skipped.
    Damaged(String),
    Io(std::io::Error),
}

impl fmt::Display for MkvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MkvError::NotMatroska => f.write_str("not a Matroska or WebM file"),
            MkvError::Unsupported(m) => write!(f, "Matroska: {m}"),
            MkvError::Damaged(m) => write!(f, "Matroska: {m}"),
            MkvError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for MkvError {}

impl From<std::io::Error> for MkvError {
    fn from(e: std::io::Error) -> Self {
        MkvError::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, MkvError>;

pub(crate) fn damaged(why: &str) -> MkvError {
    MkvError::Damaged(why.to_string())
}

/// True when `head` (the first bytes of a file, 64 or more for a reliable answer) is an EBML
/// header whose DocType is "matroska" or "webm".
pub fn sniff_bytes(head: &[u8]) -> bool {
    ebml::doc_type_of(head).is_some_and(|d| d == "matroska" || d == "webm")
}
