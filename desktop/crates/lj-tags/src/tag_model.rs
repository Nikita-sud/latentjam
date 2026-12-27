// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagModel.kt (CoverEdit, TagEdits, TagFormat, TagRefusal, CoverInfo, CoverPicture,
// OriginalDate, TagSnapshot, OriginalDates, TagNumbers, CreditedArtists)

use crate::checksums::Crc32;
use crate::id3_model::Id3Refusal;
use crate::kt;
use crate::tag_facts;

/// What to do with a file's cover picture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CoverEdit {
    /// Leave every picture exactly as it is.
    #[default]
    Keep,
    /// Remove the cover picture; every other picture stays.
    Remove,
    /// Put these bytes, a JPEG or PNG named by `mime`, in place of the cover, or add one.
    Replace { bytes: Vec<u8>, mime: String },
}

/// The fields the tag writers understand. `None` leaves a field as it is, a value replaces it
/// and the empty string removes it. Part of the model now; the writers are not ported yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagEdits {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    pub album_artist: Option<String>,
    pub track_number: Option<String>,
    pub track_total: Option<String>,
    pub disc_number: Option<String>,
    pub disc_total: Option<String>,
    pub lyrics: Option<String>,
    pub cover: CoverEdit,
    pub original_follows_year: bool,
}

impl Default for TagEdits {
    fn default() -> Self {
        TagEdits {
            title: None,
            artist: None,
            album: None,
            genre: None,
            year: None,
            album_artist: None,
            track_number: None,
            track_total: None,
            disc_number: None,
            disc_total: None,
            lyrics: None,
            cover: CoverEdit::Keep,
            original_follows_year: true,
        }
    }
}

impl TagEdits {
    /// True when applying these edits would change nothing.
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.artist.is_none()
            && self.album.is_none()
            && self.genre.is_none()
            && self.year.is_none()
            && self.album_artist.is_none()
            && self.track_number.is_none()
            && self.track_total.is_none()
            && self.disc_number.is_none()
            && self.disc_total.is_none()
            && self.lyrics.is_none()
            && self.cover == CoverEdit::Keep
    }

    /// Every number field is absent, empty (remove), or plain digits from 1 to 999.
    pub fn numbers_are_valid(&self) -> bool {
        [
            &self.track_number,
            &self.track_total,
            &self.disc_number,
            &self.disc_total,
        ]
        .iter()
        .all(|v| match v {
            None => true,
            Some(s) => s.is_empty() || TagNumbers::strict(s).is_some(),
        })
    }

    /// The year is absent, empty (remove), or a year or date the readers take a year from.
    pub fn year_is_valid(&self) -> bool {
        match &self.year {
            None => true,
            Some(y) => y.is_empty() || TagNumbers::is_year_or_date(y),
        }
    }

    /// NUL removed from every text field, lyrics trimmed.
    pub fn normalized(&self) -> TagEdits {
        fn without_nul(s: &Option<String>) -> Option<String> {
            s.as_ref().map(|v| v.replace('\0', ""))
        }
        TagEdits {
            title: without_nul(&self.title),
            artist: without_nul(&self.artist),
            album: without_nul(&self.album),
            genre: without_nul(&self.genre),
            year: without_nul(&self.year),
            album_artist: without_nul(&self.album_artist),
            lyrics: without_nul(&self.lyrics).map(|l| kt::trim(&l).to_string()),
            ..self.clone()
        }
    }
}

/// The containers the codecs handle. Opus and Vorbis share Ogg but are told apart for display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TagFormat {
    Mp3,
    Flac,
    Opus,
    Vorbis,
    Mp4,
    /// Matroska and WebM: read, never written (always refused, `UnsupportedFormat`).
    Matroska,
    /// WAV and AIFF: read, never written, as above.
    Riff,
}

/// Why a file's tags would be left alone by an editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TagRefusal {
    UnsupportedFormat,
    Truncated,

    Id3UnsupportedVersion,
    Id3Unsynchronised,
    Id3BadExtendedHeader,
    Id3BadFooter,
    Id3UnknownHeaderFlags,
    Id3MalformedFrames,
    Id3NotTaggable,
    Id3TagTooLarge,
    Id3UnsupportedLegacyTag,
    Id3BeforeOtherContainer,

    FlacStreaminfoNotFirst,
    FlacMalformedMetadata,
    FlacBlockTooLarge,

    OggMultipleStreams,
    OggBadPageCrc,
    OggUnknownCodec,
    OggMalformedPages,

    Mp4Fragmented,
    Mp4DrmProtected,
    Mp4UnknownOffsetBox,
    Mp4OffsetInsideRewrite,
    Mp4OffsetOverflow,
    Mp4MalformedAtoms,
    Mp4TagsTooLarge,

    InvalidNumber,
    Id3UnknownAudio,
    PlanInconsistent,
    UnsupportedImage,
}

impl TagRefusal {
    pub fn of(reason: Id3Refusal) -> TagRefusal {
        match reason {
            Id3Refusal::Truncated => TagRefusal::Truncated,
            Id3Refusal::UnsupportedVersion => TagRefusal::Id3UnsupportedVersion,
            Id3Refusal::Unsynchronised => TagRefusal::Id3Unsynchronised,
            Id3Refusal::BadExtendedHeader => TagRefusal::Id3BadExtendedHeader,
            Id3Refusal::BadFooter => TagRefusal::Id3BadFooter,
            Id3Refusal::UnknownHeaderFlags => TagRefusal::Id3UnknownHeaderFlags,
            Id3Refusal::MalformedFrames => TagRefusal::Id3MalformedFrames,
            Id3Refusal::NotTaggable => TagRefusal::Id3NotTaggable,
            Id3Refusal::TagTooLarge => TagRefusal::Id3TagTooLarge,
        }
    }
}

/// The cover as far as verification needs to know it: type, size and a checksum of its bytes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CoverInfo {
    pub mime: String,
    pub size: i32,
    pub crc32: i64,
}

impl CoverInfo {
    pub fn of(bytes: &[u8], mime: &str) -> CoverInfo {
        CoverInfo {
            mime: mime.to_string(),
            size: i32::try_from(bytes.len()).unwrap_or(i32::MAX),
            crc32: Crc32::of(bytes),
        }
    }
}

/// A file's cover picture itself. The image is never decoded here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverPicture {
    pub bytes: Vec<u8>,
    pub mime: String,
}

/// One original-release date field as stored.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct OriginalDate {
    pub value: String,
    pub year_only: bool,
}

/// Everything the editor shows and the verifier compares, read from the file itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagSnapshot {
    pub format: TagFormat,
    /// "ID3v2.3", "ID3v2.4", "none", "ID3", "FLAC", "Opus", "Vorbis", "MP4", "Matroska",
    /// "WebM", "WAV" or "AIFF".
    pub version: String,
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
    pub cover: Option<CoverInfo>,
    pub other_pictures: i32,
    pub next_cover: Option<CoverInfo>,
    pub pictures: Vec<i64>,
    pub artists: Vec<String>,
    pub original_dates: Vec<OriginalDate>,
    pub refusal: Option<TagRefusal>,
}

impl TagSnapshot {
    /// A snapshot with nothing read: what Kotlin's `TagSnapshot(format, version)` builds.
    pub fn new(format: TagFormat, version: &str) -> TagSnapshot {
        TagSnapshot {
            format,
            version: version.to_string(),
            title: None,
            artist: None,
            album: None,
            album_artist: None,
            genre: None,
            year: None,
            track_number: None,
            track_total: None,
            disc_number: None,
            disc_total: None,
            lyrics: None,
            cover: None,
            other_pictures: 0,
            next_cover: None,
            pictures: Vec::new(),
            artists: Vec::new(),
            original_dates: Vec::new(),
            refusal: None,
        }
    }

    pub fn refused(format: TagFormat, version: &str, refusal: TagRefusal) -> TagSnapshot {
        TagSnapshot {
            refusal: Some(refusal),
            ..TagSnapshot::new(format, version)
        }
    }

    pub fn editable(&self) -> bool {
        self.refusal.is_none()
    }

    /// What a correct write of `edits` reads back as. Number edits must be valid.
    pub fn expected_after(&self, edits: &TagEdits) -> TagSnapshot {
        self.expect(&edits.normalized())
    }

    fn expect(&self, edits: &TagEdits) -> TagSnapshot {
        let new_track_total = number(self.track_total, edits.track_total.as_deref());
        let new_disc_total = number(self.disc_total, edits.disc_total.as_deref());
        let new_track_number = number(self.track_number, edits.track_number.as_deref());
        let new_disc_number = number(self.disc_number, edits.disc_number.as_deref());
        let (new_cover, new_other_pictures) = match &edits.cover {
            CoverEdit::Keep => (self.cover.clone(), self.other_pictures),
            CoverEdit::Remove => match &self.cover {
                None => (None, self.other_pictures),
                Some(_) => (
                    self.next_cover.clone(),
                    self.other_pictures - i32::from(self.next_cover.is_some()),
                ),
            },
            CoverEdit::Replace { bytes, mime } => {
                (Some(CoverInfo::of(bytes, mime)), self.other_pictures)
            }
        };
        let new_pictures = match &edits.cover {
            CoverEdit::Keep => self.pictures.clone(),
            CoverEdit::Remove => match &self.cover {
                None => self.pictures.clone(),
                Some(c) => minus_one(&self.pictures, c.crc32),
            },
            CoverEdit::Replace { .. } => {
                let mut list = match &self.cover {
                    None => self.pictures.clone(),
                    Some(c) => minus_one(&self.pictures, c.crc32),
                };
                if let Some(c) = &new_cover {
                    list.push(c.crc32);
                }
                list.sort_unstable();
                list
            }
        };
        let expected_year = self.expected_year(edits.year.as_deref());
        TagSnapshot {
            title: text(&self.title, edits.title.as_deref()),
            artist: text(&self.artist, edits.artist.as_deref()),
            album: text(&self.album, edits.album.as_deref()),
            album_artist: text(&self.album_artist, edits.album_artist.as_deref()),
            genre: text(&self.genre, edits.genre.as_deref()),
            year: expected_year.clone(),
            track_number: new_track_number,
            track_total: new_track_total,
            disc_number: new_disc_number,
            disc_total: new_disc_total,
            lyrics: text(&self.lyrics, edits.lyrics.as_deref()),
            cover: new_cover,
            other_pictures: new_other_pictures,
            next_cover: if edits.cover == CoverEdit::Remove {
                None
            } else {
                self.next_cover.clone()
            },
            pictures: new_pictures,
            artists: match &edits.artist {
                Some(a) if !self.artists.is_empty() => CreditedArtists::from_display(a),
                _ => self.artists.clone(),
            },
            original_dates: if !edits.original_follows_year {
                self.original_dates.clone()
            } else {
                self.original_dates
                    .iter()
                    .map(|date| {
                        match OriginalDates::moved(
                            date,
                            self.year.as_deref(),
                            expected_year.as_deref(),
                        ) {
                            Some(v) => OriginalDate {
                                value: v,
                                year_only: date.year_only,
                            },
                            None => date.clone(),
                        }
                    })
                    .collect()
            },
            ..self.clone()
        }
    }

    fn expected_year(&self, edit: Option<&str>) -> Option<String> {
        match edit {
            None => self.year.clone(),
            Some("") => None,
            Some(e)
                if self.format == TagFormat::Mp3
                    && (self.version == "ID3v2.3" || self.version == "none")
                    && kt::len16(e) > 4
                    && kt::take16(e, 4).chars().all(|c| c.is_ascii_digit()) =>
            {
                Some(kt::take16(e, 4))
            }
            Some(e) => Some(e.to_string()),
        }
    }
}

fn minus_one(list: &[i64], value: i64) -> Vec<i64> {
    match list.iter().position(|&v| v == value) {
        None => list.to_vec(),
        Some(index) => list
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != index)
            .map(|(_, &v)| v)
            .collect(),
    }
}

fn text(current: &Option<String>, edit: Option<&str>) -> Option<String> {
    match edit {
        None => current.clone(),
        Some("") => None,
        Some(e) => Some(e.to_string()),
    }
}

fn number(current: Option<i32>, edit: Option<&str>) -> Option<i32> {
    match edit {
        None => current,
        Some("") => None,
        Some(e) => TagNumbers::strict(e),
    }
}

/// A Year edit and the file's original-release date: an original that said the same year as the
/// replaced year follows the edit.
pub struct OriginalDates;

impl OriginalDates {
    /// `yyyy`, `yyyy-MM` or `yyyy-MM-dd`, the last optionally with an ID3v2.4 time
    /// (`THH[:mm[:ss]]`). ASCII digits only, as the JVM's `\d`.
    fn is_date(s: &str) -> bool {
        let b = s.as_bytes();
        let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
        let at = |i: usize, c: u8| b.get(i) == Some(&c);
        let in_range =
            |i: usize, low: u8, high: u8| b.get(i).is_some_and(|&c| (low..=high).contains(&c));
        if !(digit(0) && digit(1) && digit(2) && digit(3)) {
            return false;
        }
        if b.len() == 4 {
            return true;
        }
        // -MM: 0[1-9] or 1[0-2]
        let month = at(4, b'-')
            && ((at(5, b'0') && in_range(6, b'1', b'9'))
                || (at(5, b'1') && in_range(6, b'0', b'2')));
        if !month {
            return false;
        }
        if b.len() == 7 {
            return true;
        }
        // -DD: 0[1-9], [12]\d or 3[01]
        let day = at(7, b'-')
            && ((at(8, b'0') && in_range(9, b'1', b'9'))
                || (in_range(8, b'1', b'2') && digit(9))
                || (at(8, b'3') && in_range(9, b'0', b'1')));
        if !day {
            return false;
        }
        if b.len() == 10 {
            return true;
        }
        // THH: [01]\d or 2[0-3]
        let hour = at(10, b'T')
            && ((in_range(11, b'0', b'1') && digit(12))
                || (at(11, b'2') && in_range(12, b'0', b'3')));
        if !hour {
            return false;
        }
        if b.len() == 13 {
            return true;
        }
        let minute = at(13, b':') && in_range(14, b'0', b'5') && digit(15);
        if !minute {
            return false;
        }
        if b.len() == 16 {
            return true;
        }
        let second = at(16, b':') && in_range(17, b'0', b'5') && digit(18);
        second && b.len() == 19
    }

    /// What `original` becomes when the year `current` is replaced by `written`; `None` leaves it.
    pub fn moved(
        original: &OriginalDate,
        current: Option<&str>,
        written: Option<&str>,
    ) -> Option<String> {
        let written = written.filter(|w| !w.is_empty())?;
        let current = current?;
        let year = tag_facts::parse_year(current)?;
        let wanted = tag_facts::parse_year(written)?;
        if wanted == year || tag_facts::parse_year(&original.value) != Some(year) {
            return None;
        }
        Some(if !original.year_only && OriginalDates::is_date(written) {
            written.to_string()
        } else {
            wanted.to_string()
        })
    }
}

pub struct TagNumbers;

impl TagNumbers {
    /// Plain digits from 1 to 999; anything else is not a number a tag should hold.
    pub fn strict(value: &str) -> Option<i32> {
        let len = kt::len16(value);
        if !(1..=3).contains(&len) || !value.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        value.parse::<i32>().ok().filter(|&n| n > 0)
    }

    /// "YYYY", "YYYY-MM" or "YYYY-MM-DD" in ASCII digits, with a year from 1000 to 2999.
    pub fn is_year_or_date(value: &str) -> bool {
        let units: Vec<u16> = value.encode_utf16().collect();
        let len = units.len();
        if len != 4 && len != 7 && len != 10 {
            return false;
        }
        let number = |from: usize, to: usize| -> Option<i32> {
            let part = units.get(from..to)?;
            if !part
                .iter()
                .all(|&u| (u16::from(b'0')..=u16::from(b'9')).contains(&u))
            {
                return None;
            }
            String::from_utf16(part).ok()?.parse().ok()
        };
        let Some(year) = number(0, 4) else {
            return false;
        };
        if !(1000..=2999).contains(&year) {
            return false;
        }
        if len == 4 {
            return true;
        }
        if units.get(4) != Some(&u16::from(b'-')) {
            return false;
        }
        let Some(month) = number(5, 7) else {
            return false;
        };
        if !(1..=12).contains(&month) {
            return false;
        }
        if len == 7 {
            return true;
        }
        if units.get(7) != Some(&u16::from(b'-')) {
            return false;
        }
        let Some(day) = number(8, 10) else {
            return false;
        };
        (1..=31).contains(&day)
    }
}

pub struct CreditedArtists;

impl CreditedArtists {
    /// The credited-artists list a display credit implies: its ";"-separated names when there are
    /// several, otherwise none.
    pub fn from_display(value: &str) -> Vec<String> {
        let names: Vec<String> = value
            .split(';')
            .map(|n| kt::trim(n).to_string())
            .filter(|n| !n.is_empty())
            .collect();
        if names.len() > 1 {
            names
        } else {
            Vec::new()
        }
    }
}
