// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Matroska and WebM tags and cover art, read only (the phones read neither: Android takes a
//! Matroska file's metadata from MediaStore, iOS does not open Matroska).
//!
//! The Tags element (RFC 9559, section 5.1.8, and the Matroska tagging guidelines) is mapped
//! onto Vorbis-comment names and read with the same rules as Ogg and FLAC files
//! ([`vorbis_comments::read_fields`]): several ARTIST or GENRE values are joined with "; ",
//! ARTISTS is a list, the first TITLE wins.
//!
//! Which Tag a SimpleTag belongs to matters in Matroska: TargetTypeValue 30 is the track, 50
//! the album (and the default when Targets is absent), 40 a part of it (a disc). Two writing
//! styles are met:
//! - by target, as the guidelines say: TITLE at 50 is the album's, ARTIST at 50 the album
//!   artist, TOTAL_PARTS at 50 the track count (the disc count when a level-40 tag exists),
//!   PART_NUMBER at 30 the track number and at 40 the disc number;
//! - flat, as most converters write: one global Tag (level 50) with the Vorbis-style names
//!   (TITLE, ARTIST, ALBUM, DATE, ...).
//!
//! A file is read as flat when some SimpleTag is named ALBUM (no target-style file needs one)
//! or when it has no track-level (below 50) Tag at all: a single song's global tags are its
//! own. Tags aimed at another track (TagTrackUID), a chapter, an edition or an attachment are
//! skipped. Nested SimpleTags (sort names, URLs) say something about their parent and are not
//! fields. DATE_RELEASED gives the year, DATE_RECORDED when there is none.
//!
//! The cover is an attachment whose media type is image/jpeg or image/png, the best-named
//! first (cover.*, then names with cover or front; small or thumbnail ones last). It is read
//! streamed and size-capped.

use std::io::{self, Read, Seek, SeekFrom};

use lj_mkv::{Meta, MkvError, SimpleTag, Tag};

use crate::pictures::ImageProbe;
use crate::tag_io::RandomAccessSource;
use crate::tag_model::{CoverPicture, TagFormat, TagRefusal, TagSnapshot};
use crate::vorbis_comments::{read_fields, read_first_values, VorbisEntry, VorbisFieldValues};

const EBML_MAGIC: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];

/// A [`RandomAccessSource`] as `Read + Seek`.
struct SourceReader<'a> {
    src: &'a dyn RandomAccessSource,
    pos: u64,
}

impl Read for SourceReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.src.len().saturating_sub(self.pos);
        let n = (buf.len() as u64).min(left) as usize;
        if n == 0 {
            return Ok(0);
        }
        self.src.read_at(self.pos, &mut buf[..n])?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for SourceReader<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let p = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.src.len().checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = p.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek"))?;
        Ok(self.pos)
    }
}

fn is_matroska(src: &dyn RandomAccessSource) -> bool {
    let mut head = [0u8; 4];
    src.len() >= 4 && src.read_at(0, &mut head).is_ok() && head == EBML_MAGIC
}

/// The file's Matroska metadata, `None` when it is not Matroska or WebM. Damage in the
/// metadata leaves it out; only a failing read is an error.
pub fn read_meta(src: &dyn RandomAccessSource) -> io::Result<Option<Meta>> {
    if !is_matroska(src) {
        return Ok(None);
    }
    match lj_mkv::read_meta(SourceReader { src, pos: 0 }) {
        Ok(m) => Ok(Some(m)),
        Err(MkvError::Io(e)) => Err(e),
        Err(_) => Ok(None),
    }
}

/// The tags of a Matroska file as Vorbis-comment fields, as the library takes them; `None` when it
/// is not Matroska.
pub fn read_tags(src: &dyn RandomAccessSource) -> io::Result<Option<VorbisFieldValues>> {
    Ok(read_meta(src)?.map(|m| read_first_values(&entries(&m))))
}

/// The tags as the editor shows them: the fields of [`read_tags`] with every album artist, refused
/// as [`TagRefusal::UnsupportedFormat`] since no tag codec writes Matroska; `None` when it is not
/// Matroska.
pub fn read_snapshot(src: &dyn RandomAccessSource) -> io::Result<Option<TagSnapshot>> {
    let Some(m) = read_meta(src)? else {
        return Ok(None);
    };
    let f = read_fields(&entries(&m));
    let version = if m.doc_type == "webm" {
        "WebM"
    } else {
        "Matroska"
    };
    Ok(Some(TagSnapshot {
        title: f.title,
        artist: f.artist,
        album: f.album,
        album_artist: f.album_artist,
        genre: f.genre,
        year: f.year,
        track_number: f.track_number,
        track_total: f.track_total,
        disc_number: f.disc_number,
        disc_total: f.disc_total,
        lyrics: f.lyrics,
        artists: f.artists,
        original_dates: f.original_dates,
        ..TagSnapshot::refused(TagFormat::Matroska, version, TagRefusal::UnsupportedFormat)
    }))
}

/// The tags as `KEY=value` pairs, the form the facts and lyrics readers take; `None` when it
/// is not Matroska.
pub fn comments(src: &dyn RandomAccessSource) -> io::Result<Option<Vec<(String, String)>>> {
    Ok(read_meta(src)?.map(|m| {
        entries(&m)
            .iter()
            .filter(|e| e.is_well_formed())
            .map(|e| (e.key(), e.value()))
            .collect()
    }))
}

/// The playing time from the Segment's Duration (estimated from the last block when the file
/// states none) less the track's CodecDelay.
pub fn duration_ms(src: &dyn RandomAccessSource) -> Option<u64> {
    let m = read_meta(src).ok()??;
    m.playing_duration_ns().map(|ns| ns / 1_000_000)
}

/// The cover attachment, at most `max_bytes` long, named by what its bytes probe as.
pub fn read_cover(
    src: &dyn RandomAccessSource,
    max_bytes: i32,
) -> io::Result<Option<CoverPicture>> {
    let Some(m) = read_meta(src)? else {
        return Ok(None);
    };
    let Some(a) = m.cover() else {
        return Ok(None);
    };
    let max = u64::try_from(max_bytes).unwrap_or(0);
    let bytes = match lj_mkv::read_attachment(SourceReader { src, pos: 0 }, a, max) {
        Ok(Some(b)) => b,
        Ok(None) | Err(MkvError::NotMatroska | MkvError::Damaged(_) | MkvError::Unsupported(_)) => {
            return Ok(None)
        }
        Err(MkvError::Io(e)) => return Err(e),
    };
    let mime = ImageProbe::probe(&bytes).map_or_else(|| a.mime.clone(), |i| i.mime);
    Ok(Some(CoverPicture { bytes, mime }))
}

/// A SimpleTag's text value, when it has a non-blank one.
fn text(s: &SimpleTag) -> Option<&str> {
    s.value.as_deref().filter(|v| !v.trim().is_empty())
}

/// True when the Tag concerns the played track (or the whole file).
fn applies(t: &Tag, track_uid: Option<u64>) -> bool {
    if t.other_target {
        return false;
    }
    t.track_uids.is_empty() || track_uid.is_some_and(|u| t.track_uids.contains(&u))
}

/// The Vorbis-comment entries the file's tags stand for, in priority order.
pub fn entries(m: &Meta) -> Vec<VorbisEntry> {
    let uid = m.audio.as_ref().map(|a| a.uid);
    let tags: Vec<&Tag> = m.tags.iter().filter(|t| applies(t, uid)).collect();
    let named = |n: &str| {
        tags.iter()
            .flat_map(|t| &t.simple)
            .any(|s| s.name.eq_ignore_ascii_case(n))
    };
    let flat = named("ALBUM") || tags.iter().all(|t| t.target_type_value >= 50);
    let has_part_level = tags.iter().any(|t| t.target_type_value == 40);
    let mut out = Vec::new();
    // Values: (level filter, Matroska name, Vorbis name), taken in this order.
    let mut push = |pred: &dyn Fn(u64) -> bool, from: &str, to: &str| {
        for t in tags.iter().filter(|t| pred(t.target_type_value)) {
            for s in &t.simple {
                if s.name.eq_ignore_ascii_case(from) && text(s).is_some() {
                    out.push(VorbisEntry::of(to, text(s).unwrap_or_default()));
                }
            }
        }
    };
    if flat {
        let any = |_: u64| true;
        for (from, to) in [
            ("PART_NUMBER", "TRACKNUMBER"),
            ("TOTAL_PARTS", "TRACKTOTAL"),
            ("DATE_RELEASED", "DATE"),
            ("DATE_RECORDED", "DATE"),
            ("DISC", "DISCNUMBER"),
        ] {
            push(&any, from, to);
        }
        // Everything else under its own name (TITLE, ARTIST, ARTISTS, ALBUM, ALBUM_ARTIST,
        // ALBUMARTIST, GENRE, DATE, TRACKNUMBER, DISCNUMBER, LYRICS, REPLAYGAIN_*, ...).
        for t in &tags {
            for s in &t.simple {
                let up = s.name.to_ascii_uppercase();
                let mapped = [
                    "PART_NUMBER",
                    "TOTAL_PARTS",
                    "DATE_RELEASED",
                    "DATE_RECORDED",
                    "DISC",
                ];
                if !mapped.contains(&up.as_str()) && text(s).is_some() && !up.is_empty() {
                    out.push(VorbisEntry::of(&up, text(s).unwrap_or_default()));
                }
            }
        }
        segment_title(m, &mut out);
        return out;
    }
    let track = |l: u64| l < 40;
    let part = |l: u64| l == 40;
    let album = |l: u64| l >= 50;
    let has = |pred: &dyn Fn(u64) -> bool, name: &str| {
        tags.iter()
            .filter(|t| pred(t.target_type_value))
            .flat_map(|t| &t.simple)
            .any(|s| s.name.eq_ignore_ascii_case(name) && text(s).is_some())
    };
    let track_genre = has(&track, "GENRE");
    let track_released = has(&track, "DATE_RELEASED");
    let track_recorded = has(&track, "DATE_RECORDED");
    for name in ["TITLE", "ARTIST", "ARTISTS", "GENRE", "LYRICS"] {
        push(&track, name, name);
    }
    push(&track, "PART_NUMBER", "TRACKNUMBER");
    push(&track, "DATE_RELEASED", "DATE");
    push(&track, "DATE_RECORDED", "DATE");
    push(&part, "PART_NUMBER", "DISCNUMBER");
    push(&part, "TOTAL_PARTS", "TRACKTOTAL");
    push(&album, "TITLE", "ALBUM");
    push(&album, "ARTIST", "ALBUMARTIST");
    push(
        &album,
        "TOTAL_PARTS",
        if has_part_level {
            "DISCTOTAL"
        } else {
            "TRACKTOTAL"
        },
    );
    if !track_genre {
        push(&album, "GENRE", "GENRE");
    }
    if !track_released {
        push(&album, "DATE_RELEASED", "DATE");
    }
    if !track_released && !track_recorded {
        push(&album, "DATE_RECORDED", "DATE");
    }
    for t in &tags {
        for s in &t.simple {
            let up = s.name.to_ascii_uppercase();
            if up.starts_with("REPLAYGAIN_") && text(s).is_some() {
                out.push(VorbisEntry::of(&up, text(s).unwrap_or_default()));
            }
        }
    }
    segment_title(m, &mut out);
    out
}

/// The Segment's own title, after the tags: it names the track only when no tag does.
fn segment_title(m: &Meta, out: &mut Vec<VorbisEntry>) {
    if let Some(title) = m.info.title.as_deref().filter(|t| !t.trim().is_empty()) {
        out.push(VorbisEntry::of("TITLE", title));
    }
}

#[cfg(test)]
mod tests {
    use lj_mkv::mux::{mux, MuxAttachment, MuxPacket, MuxTag, MuxTrack, Options};

    use super::*;
    use crate::tag_io::ByteArraySource;

    fn file(o: Options) -> Vec<u8> {
        let mut t = MuxTrack::audio("A_OPUS", Vec::new(), 48000.0, 2);
        t.codec_delay_ns = 6_500_000;
        let p: Vec<MuxPacket> = (0..5)
            .map(|i| MuxPacket {
                ts_ns: i * 20_000_000,
                data: vec![0xFC, 1, 2],
                discard_padding_ns: 0,
            })
            .collect();
        mux(&t, &p, &o)
    }

    fn fields(o: Options) -> VorbisFieldValues {
        let f = file(o);
        read_tags(&ByteArraySource::new(&f)).unwrap().unwrap()
    }

    #[test]
    fn target_style_tags_map_by_level() {
        let mut song = MuxTag::new(
            Some(30),
            &[
                ("TITLE", "Song"),
                ("ARTIST", "A"),
                ("ARTIST", "B"),
                ("ARTISTS", "A"),
                ("ARTISTS", "B"),
                ("PART_NUMBER", "3"),
                ("DATE_RELEASED", "2019-04-02"),
                ("GENRE", "Rock"),
                ("GENRE", "Pop"),
            ],
        );
        song.track_uid = Some(0xA0D1_0001);
        let mut other = MuxTag::new(Some(30), &[("TITLE", "Another track")]);
        other.track_uid = Some(99);
        let mut album = MuxTag::new(
            Some(50),
            &[
                ("TITLE", "Album"),
                ("ARTIST", "Band"),
                ("TOTAL_PARTS", "12"),
                ("GENRE", "Jazz"),
                ("DATE_RELEASED", "2018"),
            ],
        );
        album.simple[1]
            .2
            .push(("SORT_WITH".into(), "Band, The".into()));
        let disc = MuxTag::new(Some(40), &[("PART_NUMBER", "2")]);
        let v = fields(Options {
            tags: vec![other, album, song, disc],
            title: Some("Segment title".into()),
            ..Options::default()
        });
        assert_eq!(v.title.as_deref(), Some("Song"));
        assert_eq!(v.artist.as_deref(), Some("A; B"));
        assert_eq!(v.artists, ["A", "B"]);
        assert_eq!(v.album.as_deref(), Some("Album"));
        assert_eq!(v.album_artist.as_deref(), Some("Band"));
        assert_eq!(v.genre.as_deref(), Some("Rock; Pop"));
        assert_eq!(v.year.as_deref(), Some("2019-04-02"));
        assert_eq!(v.track_number, Some(3));
        assert_eq!(v.disc_number, Some(2));
        // With a disc level, the album's TOTAL_PARTS counts discs.
        assert_eq!(v.disc_total, Some(12));
        assert_eq!(v.track_total, None);
    }

    #[test]
    fn flat_tags_keep_their_names() {
        let global = MuxTag::new(
            None,
            &[
                ("TITLE", "Song"),
                ("ARTIST", "A"),
                ("ALBUM", "Album"),
                ("ALBUM_ARTIST", "Band"),
                ("DATE", "2001"),
                ("TRACKNUMBER", "4/10"),
                ("DISC", "1"),
                ("REPLAYGAIN_TRACK_GAIN", "-6.5 dB"),
            ],
        );
        let v = fields(Options {
            tags: vec![global],
            ..Options::default()
        });
        assert_eq!(v.title.as_deref(), Some("Song"));
        assert_eq!(v.album.as_deref(), Some("Album"));
        assert_eq!(v.album_artist.as_deref(), Some("Band"));
        assert_eq!(v.year.as_deref(), Some("2001"));
        assert_eq!((v.track_number, v.track_total), (Some(4), Some(10)));
        assert_eq!(v.disc_number, Some(1));
        let f = file(Options {
            tags: vec![MuxTag::new(None, &[("REPLAYGAIN_TRACK_GAIN", "-6.5 dB")])],
            ..Options::default()
        });
        let m = read_meta(&ByteArraySource::new(&f)).unwrap().unwrap();
        assert!(entries(&m)
            .iter()
            .any(|e| e.key() == "REPLAYGAIN_TRACK_GAIN" && e.value() == "-6.5 dB"));
    }

    #[test]
    fn several_album_artists_are_shown_and_the_library_takes_the_first() {
        let names = [("ALBUM", "L"), ("ALBUM_ARTIST", "A"), ("ALBUM_ARTIST", "B")];
        let f = file(Options {
            tags: vec![MuxTag::new(None, &names)],
            ..Options::default()
        });
        let src = ByteArraySource::new(&f);
        let taken = read_tags(&src).unwrap().unwrap();
        assert_eq!(taken.album_artist.as_deref(), Some("A"));
        let shown = read_snapshot(&src).unwrap().unwrap();
        assert_eq!(shown.album_artist.as_deref(), Some("A; B"));
    }

    #[test]
    fn a_song_with_only_global_tags_is_its_own_title() {
        let v = fields(Options {
            tags: vec![MuxTag::new(None, &[("TITLE", "Song"), ("ARTIST", "A")])],
            ..Options::default()
        });
        assert_eq!(v.title.as_deref(), Some("Song"));
        assert_eq!(v.album, None);
        let v = fields(Options {
            title: Some("From Info".into()),
            ..Options::default()
        });
        assert_eq!(v.title.as_deref(), Some("From Info"));
    }

    #[test]
    fn cover_duration_and_other_files() {
        let jpeg = [&[0xFF, 0xD8, 0xFF, 0xE0][..], &[3; 600]].concat();
        let f = file(Options {
            duration_ns: Some(100_000_000),
            attachments: vec![
                MuxAttachment {
                    name: "thumbnail.jpg".into(),
                    mime: "image/jpeg".into(),
                    data: vec![0xFF, 0xD8, 0xFF, 0xE0, 1],
                },
                MuxAttachment {
                    name: "front.jpg".into(),
                    mime: "image/jpeg".into(),
                    data: jpeg.clone(),
                },
            ],
            ..Options::default()
        });
        let src = ByteArraySource::new(&f);
        let c = crate::read_cover(&src, crate::MAX_COVER_BYTES)
            .unwrap()
            .unwrap();
        assert_eq!(c.bytes, jpeg);
        assert_eq!(crate::read_cover(&src, 100).unwrap(), None);
        assert_eq!(duration_ms(&src), Some(93));
        // The tag codecs still do not take it: the editor offers no editing.
        assert!(crate::read_tags(&src).unwrap().is_none());
        let not = b"OggS not matroska";
        assert!(read_tags(&ByteArraySource::new(not)).unwrap().is_none());
        for cut in 0..f.len() {
            let s = ByteArraySource::new(&f[..cut]);
            let _ = read_tags(&s);
            let _ = read_cover(&s, 1 << 20);
        }
    }

    /// What the editor, Information and the lyrics read of a Matroska file: the fields, refused
    /// so nothing saves them, the facts (artists as a list, the original year) and the lyrics.
    #[test]
    fn the_editor_facts_and_lyrics_read_matroska() {
        let f = file(Options {
            tags: vec![MuxTag::new(
                Some(50),
                &[
                    ("TITLE", "Song"),
                    ("ARTIST", "A & B"),
                    ("ARTISTS", "A"),
                    ("ARTISTS", "B"),
                    ("ALBUM", "Album"),
                    ("DATE", "2019"),
                    ("ORIGINALDATE", "1975"),
                    ("LYRICS", "[00:01.00]First\n[00:02.00]Second"),
                ],
            )],
            ..Options::default()
        });
        let src = ByteArraySource::new(&f);
        let t = crate::read_tags_to_show(&src).unwrap().unwrap();
        assert_eq!(t.format, TagFormat::Matroska);
        assert_eq!(t.version, "Matroska");
        assert_eq!(t.refusal, Some(TagRefusal::UnsupportedFormat));
        assert!(!t.editable());
        assert_eq!(t.title.as_deref(), Some("Song"));
        assert_eq!(t.artists, ["A", "B"]);
        assert_eq!(t.album.as_deref(), Some("Album"));
        assert_eq!(t.year.as_deref(), Some("2019"));
        // The codecs' own reader still says it is not theirs.
        assert!(crate::read_tags(&src).unwrap().is_none());
        let facts = crate::read_facts(&src).unwrap();
        assert_eq!(facts.artists, ["A", "B"]);
        assert_eq!(facts.original_year, Some(1975));
        assert_eq!(facts.album.as_deref(), Some("Album"));
        let lyrics = crate::read_lyrics(&src).unwrap().unwrap();
        assert!(lyrics.synced());
        assert_eq!(lyrics.lines.len(), 2);
        // WebM says so.
        let w = file(Options {
            doc_type: "webm".into(),
            ..Options::default()
        });
        let t = crate::read_tags_to_show(&ByteArraySource::new(&w))
            .unwrap()
            .unwrap();
        assert_eq!(t.version, "WebM");
    }
}
