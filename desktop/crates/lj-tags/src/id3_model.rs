// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3Model.kt (Id3Version, Id3Refusal, Id3TagInfo) and the raw types of Id3Codec.kt
// (Id3RawFrame, Id3RawTag, Id3Parse)

/// The ID3v2 minor versions this codec reads. ID3v2.2 is deliberately absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Id3Version {
    /// ID3v2.3: plain big-endian frame sizes, ISO-8859-1 or UTF-16 text only.
    V2_3,
    /// ID3v2.4: syncsafe frame sizes, UTF-8 permitted.
    V2_4,
}

impl Id3Version {
    pub fn major(self) -> u8 {
        match self {
            Id3Version::V2_3 => 3,
            Id3Version::V2_4 => 4,
        }
    }

    pub fn of(major: u8) -> Option<Id3Version> {
        match major {
            3 => Some(Id3Version::V2_3),
            4 => Some(Id3Version::V2_4),
            _ => None,
        }
    }
}

/// Why a tag was left alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Id3Refusal {
    /// The header promises more bytes than the caller supplied.
    Truncated,
    /// ID3v2.2 or a major version newer than 2.4.
    UnsupportedVersion,
    /// The whole-tag unsynchronisation flag is set.
    Unsynchronised,
    /// An extended header whose declared size does not fit the spec or the tag.
    BadExtendedHeader,
    /// A v2.4 header claims a footer, but the matching `3DI` footer is absent or inconsistent.
    BadFooter,
    /// Header flags are set that this codec does not know how to preserve.
    UnknownHeaderFlags,
    /// The frame walk lost its place.
    MalformedFrames,
    /// There is no ID3v2 tag and the data is a container that must not get one.
    NotTaggable,
    /// The resulting tag would exceed the 256 MiB the size field can express.
    TagTooLarge,
}

/// A read-only view of the tag at the head of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Id3TagInfo {
    pub version: Id3Version,
    /// Bytes this tag occupies at the head of the file, header and footer included.
    pub total_length: i32,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    /// Every frame ID present, in file order, duplicates included.
    pub frame_ids: Vec<String>,
}

/// One frame, kept exactly as it was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Id3RawFrame {
    pub id: String,
    /// Exactly two bytes.
    pub flags: [u8; 2],
    pub body: Vec<u8>,
}

impl Id3RawFrame {
    pub fn new(id: &str, body: Vec<u8>) -> Id3RawFrame {
        Id3RawFrame {
            id: id.to_string(),
            flags: [0, 0],
            body,
        }
    }

    /// Bytes this frame occupies once serialized.
    pub fn encoded_size(&self) -> i64 {
        10 + self.body.len() as i64
    }
}

/// A replacement tag, plus how much of the original file it stands in for. The caller writes
/// `tag` followed by everything in the original from `replaced_length` onward.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Id3TagUpdate {
    /// The complete new ID3v2 tag, ready to be written at offset 0.
    pub tag: Vec<u8>,
    /// Bytes at the head of the original file that `tag` replaces; 0 when there was no tag.
    pub replaced_length: i32,
}

impl Id3TagUpdate {
    /// True when the new tag occupies exactly the footprint of the old one.
    pub fn is_same_length(&self) -> bool {
        self.tag.len() as i64 == i64::from(self.replaced_length)
    }
}

/// A parsed tag, reduced to the things a rewrite needs to reproduce.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Id3RawTag {
    pub version: Id3Version,
    pub header_flags: u8,
    /// Bytes the tag occupies at the head of the file, header and footer included.
    pub total_length: i32,
    pub frames: Vec<Id3RawFrame>,
}

/// Outcome of looking at the head of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Id3Parse {
    /// No ID3v2 tag here.
    Absent,
    /// A tag is present, and this codec will not touch it.
    Refused(Id3Refusal),
    Parsed(Id3RawTag),
}
