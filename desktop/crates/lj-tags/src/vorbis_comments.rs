// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: VorbisComments.kt (VorbisEntry, VorbisComments.decode, VorbisFieldValues,
// VorbisFields.read, toSnapshot; encode and VorbisFields.apply are write path)

use crate::kt;
use crate::tag_facts;
use crate::tag_model::{CoverInfo, OriginalDate, TagFormat, TagSnapshot};
use crate::track_numbers;

/// One `KEY=value` comment, kept as its original bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VorbisEntry {
    pub raw: Vec<u8>,
    separator: Option<usize>,
}

impl VorbisEntry {
    pub fn new(raw: Vec<u8>) -> VorbisEntry {
        let separator = raw.iter().position(|&b| b == b'=');
        VorbisEntry { raw, separator }
    }

    pub fn is_well_formed(&self) -> bool {
        self.separator.is_some_and(|s| s > 0)
    }

    /// Field name, upper-cased: Vorbis field names are case-insensitive.
    pub fn key(&self) -> String {
        let end = self.separator.unwrap_or(0);
        kt::uppercase(&kt::decode_utf8(self.raw.get(..end).unwrap_or(&[])))
    }

    pub fn value(&self) -> String {
        let start = self.separator.map_or(self.raw.len(), |s| s + 1);
        kt::decode_utf8(self.raw.get(start..).unwrap_or(&[]))
    }
}

/// A Vorbis comment block: vendor string, then entries. No framing bit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VorbisComments {
    pub vendor: Vec<u8>,
    pub entries: Vec<VorbisEntry>,
}

impl VorbisComments {
    /// The block starting at `offset` and the offset just past it; `None` when it does not add up.
    pub fn decode(bytes: &[u8], offset: usize) -> Option<(VorbisComments, usize)> {
        let mut p = offset;
        let le32 = |p: &mut usize| -> Option<i64> {
            let x = bytes.get(*p..*p + 4)?;
            *p += 4;
            Some(i64::from(u32::from_le_bytes([x[0], x[1], x[2], x[3]])))
        };
        let take = |p: &mut usize, length: i64| -> Option<Vec<u8>> {
            if length > bytes.len() as i64 - *p as i64 {
                return None;
            }
            let end = *p + length as usize;
            let out = bytes.get(*p..end)?.to_vec();
            *p = end;
            Some(out)
        };
        let vendor_length = le32(&mut p)?;
        let vendor = take(&mut p, vendor_length)?;
        let count = le32(&mut p)?;
        if count > (bytes.len() as i64 - p as i64) / 4 {
            return None;
        }
        let mut entries = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let length = le32(&mut p)?;
            let entry = VorbisEntry::new(take(&mut p, length)?);
            if !entry.is_well_formed() {
                return None;
            }
            entries.push(entry);
        }
        Some((VorbisComments { vendor, entries }, p))
    }
}

/// What a comment block says, in the editor's terms.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VorbisFieldValues {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    pub track_number: Option<i32>,
    pub track_total: Option<i32>,
    pub disc_number: Option<i32>,
    pub disc_total: Option<i32>,
    pub lyrics: Option<String>,
    pub artists: Vec<String>,
    pub original_dates: Vec<OriginalDate>,
}

const TITLE: &str = "TITLE";
const ARTIST: &str = "ARTIST";
const ARTISTS: &str = "ARTISTS";
const ALBUM: &str = "ALBUM";
const ALBUM_ARTIST: &str = "ALBUMARTIST";
const GENRE: &str = "GENRE";
const DATE: &str = "DATE";
const TRACK_NUMBER: &str = "TRACKNUMBER";
const TRACK_TOTAL: &str = "TRACKTOTAL";
const DISC_NUMBER: &str = "DISCNUMBER";
const DISC_TOTAL: &str = "DISCTOTAL";
const LYRICS: &str = "LYRICS";
const ORIGINAL_YEAR: &str = "ORIGINALYEAR";
const ORIGINAL_KEYS: [&str; 2] = ["ORIGINALDATE", ORIGINAL_YEAR];

/// Other names the same field is found under.
fn aliases(key: &str) -> &'static [&'static str] {
    match key {
        ALBUM_ARTIST => &["ALBUM ARTIST", "ALBUM_ARTIST"],
        DATE => &["YEAR"],
        TRACK_TOTAL => &["TOTALTRACKS"],
        DISC_TOTAL => &["TOTALDISCS"],
        LYRICS => &["UNSYNCEDLYRICS", "UNSYNCED LYRICS"],
        _ => &[],
    }
}

/// Every name whose value the editor owns; anything else is preserved untouched.
pub const MANAGED: [&str; 19] = [
    TITLE,
    ARTIST,
    ARTISTS,
    ALBUM,
    ALBUM_ARTIST,
    GENRE,
    DATE,
    TRACK_NUMBER,
    TRACK_TOTAL,
    DISC_NUMBER,
    DISC_TOTAL,
    LYRICS,
    "ALBUM ARTIST",
    "ALBUM_ARTIST",
    "YEAR",
    "TOTALTRACKS",
    "TOTALDISCS",
    "UNSYNCEDLYRICS",
    "UNSYNCED LYRICS",
];

fn names(key: &str) -> Vec<&str> {
    let mut out = vec![key];
    out.extend_from_slice(aliases(key));
    out
}

fn original_date_of(key: &str, entry: &VorbisEntry) -> OriginalDate {
    OriginalDate {
        value: entry.value(),
        year_only: key == ORIGINAL_YEAR,
    }
}

/// The editor's fields read from Vorbis comment entries, shared by FLAC, Opus and Vorbis.
pub fn read_fields(entries: &[VorbisEntry]) -> VorbisFieldValues {
    let keyed: Vec<(String, &VorbisEntry)> = entries.iter().map(|e| (e.key(), e)).collect();
    let all = |key: &str| -> Vec<String> {
        names(key)
            .into_iter()
            .flat_map(|name| {
                keyed
                    .iter()
                    .filter(move |(k, _)| k == name)
                    .map(|(_, e)| e.value())
            })
            .filter(|v| !v.is_empty())
            .collect()
    };
    let first = |key: &str| all(key).into_iter().next();
    let joined = |key: &str| {
        let j = all(key).join("; ");
        (!j.is_empty()).then_some(j)
    };
    let track_raw = first(TRACK_NUMBER);
    let disc_raw = first(DISC_NUMBER);
    VorbisFieldValues {
        title: first(TITLE),
        artist: joined(ARTIST),
        album: first(ALBUM),
        album_artist: first(ALBUM_ARTIST),
        genre: joined(GENRE),
        year: first(DATE),
        track_number: track_numbers::parse(track_raw.as_deref()),
        track_total: track_numbers::parse(first(TRACK_TOTAL).as_deref())
            .or_else(|| embedded_total(track_raw.as_deref())),
        disc_number: track_numbers::parse(disc_raw.as_deref()),
        disc_total: track_numbers::parse(first(DISC_TOTAL).as_deref())
            .or_else(|| embedded_total(disc_raw.as_deref())),
        lyrics: first(LYRICS)
            .map(|l| kt::trim(&l).to_string())
            .filter(|l| !l.is_empty()),
        artists: all(ARTISTS)
            .iter()
            .flat_map(|a| tag_facts::split_artists(a))
            .collect(),
        original_dates: keyed
            .iter()
            .filter(|(k, _)| ORIGINAL_KEYS.contains(&k.as_str()))
            .map(|(k, e)| original_date_of(k, e))
            .collect(),
    }
}

fn embedded_total(pair: Option<&str>) -> Option<i32> {
    let after = kt::substring_after(pair?, '/', "");
    if after.is_empty() {
        return None;
    }
    track_numbers::parse(Some(&after))
}

impl VorbisFieldValues {
    pub fn to_snapshot(
        self,
        format: TagFormat,
        version: &str,
        cover: Option<CoverInfo>,
        other_pictures: i32,
        next_cover: Option<CoverInfo>,
        pictures: Vec<i64>,
    ) -> TagSnapshot {
        TagSnapshot {
            title: self.title,
            artist: self.artist,
            album: self.album,
            album_artist: self.album_artist,
            genre: self.genre,
            year: self.year,
            track_number: self.track_number,
            track_total: self.track_total,
            disc_number: self.disc_number,
            disc_total: self.disc_total,
            lyrics: self.lyrics,
            cover,
            other_pictures,
            next_cover,
            pictures,
            artists: self.artists,
            original_dates: self.original_dates,
            ..TagSnapshot::new(format, version)
        }
    }
}
