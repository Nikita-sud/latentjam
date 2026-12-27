// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

use std::cell::Cell;
use std::io;
use std::path::Path;

use lj_core::{Error, Result, TagInfo, TagReader};
use lj_tags::genre_tags;
use lj_tags::kt::is_blank;
use lj_tags::tag_values::parse_year;
use lj_tags::text_repair::TextRepair;
use lj_tags::{FileSource, RandomAccessSource};

use crate::durations::duration_ms;

/// Reads tags with the app's own tag code (the same rules as on the phones) and the playing time
/// from the container's header.
#[derive(Default)]
pub struct OwnTagReader;

impl TagReader for OwnTagReader {
    fn read(&self, path: &Path) -> Result<TagInfo> {
        let source = Watched {
            file: FileSource::open(path)?,
            unread: Cell::new(None),
        };
        // The readers leave out what they cannot read: whether the file or the disk is to blame,
        // only the reads themselves tell.
        let read = read_from(&source);
        match (read, source.unread.take()) {
            (Ok(info), unread) => Ok(TagInfo {
                incomplete: unread.is_some(),
                ..info
            }),
            (Err(_), Some(e)) => Err(Error::Io(e)),
            (Err(e), None) => Err(Error::Decode(e.to_string())),
        }
    }
}

/// A file that remembers a read of it that failed.
struct Watched {
    file: FileSource,
    unread: Cell<Option<io::Error>>,
}

impl RandomAccessSource for Watched {
    fn len(&self) -> u64 {
        self.file.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.file.read_at(offset, buf).inspect_err(|e| {
            let copy = match e.raw_os_error() {
                Some(code) => io::Error::from_raw_os_error(code),
                None => e.kind().into(),
            };
            self.unread.set(Some(copy));
        })
    }
}

fn read_from(source: &dyn RandomAccessSource) -> io::Result<TagInfo> {
    let mut info = TagInfo {
        duration_ms: duration_ms(source).unwrap_or(0),
        ..Default::default()
    };
    let tags = match lj_tags::read_tags(source)? {
        Some(t) => Some(t),
        // WAV and AIFF: read only, as Matroska below.
        None => lj_tags::riff::read_snapshot(source)?,
    };
    let mut original_year = None;
    if let Some(t) = tags {
        // The facts below come from tags in good order only.
        original_year = (t.original_dates.iter())
            .filter(|_| t.refusal.is_some())
            .find_map(|d| parse_year(&d.value));
        info.title = t.title;
        set_artists(&mut info, t.artist, t.artists);
        info.album = t.album;
        info.album_artist = t.album_artist;
        info.genre = t.genre;
        info.year = t.year.as_deref().and_then(parse_year);
        info.track_number = t.track_number.and_then(|n| u32::try_from(n).ok());
        info.disc_number = t.disc_number.and_then(|n| u32::try_from(n).ok());
    } else if let Some(t) = lj_tags::matroska::read_tags(source)? {
        // Matroska and WebM: read only (no tag codec edits them), same field rules.
        info.title = t.title;
        set_artists(&mut info, t.artist, t.artists);
        info.album = t.album;
        info.album_artist = t.album_artist;
        info.genre = t.genre;
        info.year = t.year.as_deref().and_then(parse_year);
        info.track_number = t.track_number.and_then(|n| u32::try_from(n).ok());
        info.disc_number = t.disc_number.and_then(|n| u32::try_from(n).ok());
    }
    let facts = lj_tags::read_facts(source).unwrap_or_default();
    info.original_year = facts.original_year.or(original_year);
    // Some taggers name these only in an ID3 user text (TXXX), which no field above is read from.
    if info.album_artist.as_deref().is_none_or(is_blank) {
        // Several names stand in one text of the frame, as in TPE2.
        info.album_artist = facts.album_artist.map(|a| a.replace('\0', "; "));
    }
    if info.genre.as_deref().is_none_or(is_blank) {
        info.genre = genre_tags::canonical(&facts.genres);
    }
    repair_text(&mut info);
    // "(17)" is Rock, to SMART, the search and the map as to the genres' page.
    if (info.genre.as_deref()).is_some_and(|g| g.contains(|c: char| c.is_ascii_digit())) {
        info.genre = genre_tags::canonical(&genre_tags::split(info.genre.as_deref()));
    }
    Ok(info)
}

/// The credited individuals when the tag lists them, and the credit as written beside them; else
/// the one display credit. A name of spaces is none.
fn set_artists(info: &mut TagInfo, artist: Option<String>, mut listed: Vec<String>) {
    let written = artist.filter(|a| !is_blank(a));
    listed.retain(|a| !is_blank(a));
    if listed.is_empty() {
        info.artists = written.into_iter().collect();
    } else {
        info.credit = Some(written.unwrap_or_else(|| listed.join(", ")));
        info.artists = listed;
    }
}

/// An older tagger's UTF-8 read as a Windows code page is in the file itself: "BeyoncÃ©" is
/// "Beyoncé" in the library. The tag editor reads the file on its own and shows what it holds.
fn repair_text(info: &mut TagInfo) {
    let texts = [
        &mut info.title,
        &mut info.credit,
        &mut info.album,
        &mut info.album_artist,
        &mut info.genre,
    ];
    for text in texts.into_iter().flatten().chain(&mut info.artists) {
        if !text.is_ascii() {
            *text = TextRepair::repair(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_cannot_be_opened_or_read_is_not_called_damaged() {
        let missing = Path::new("/no such folder/a.mp3");
        assert!(matches!(OwnTagReader.read(missing), Err(Error::Io(_))));
        // A folder opens as a file here, and every read of it fails.
        #[cfg(unix)]
        {
            let dir = std::env::temp_dir().join(format!("lj-audio-tags-{}", std::process::id()));
            std::fs::create_dir_all(dir.join("x")).unwrap();
            let read = OwnTagReader.read(&dir);
            assert!(matches!(read, Err(Error::Io(_))), "{read:?}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_file_cut_short_or_of_nonsense_is_read_to_its_end() {
        let dir = std::env::temp_dir().join(format!("lj-audio-cut-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a");
        for head in [
            &b""[..],
            b"x",
            b"fLaC\0\0\0\x22",
            b"OggS\0\x02",
            b"RIFF\xff\xff\0\0WAVEfmt ",
            b"\0\0\0\x20ftypM4A ",
            b"\x1a\x45\xdf\xa3\x9f",
            b"ID3\x03\0\0\0\0\x7f\x7fTIT2",
            b"\xff\xfb\x90\x64",
        ] {
            std::fs::write(&file, head).unwrap();
            let read = OwnTagReader.read(&file);
            assert!(
                !matches!(read, Err(Error::Io(_))) && !read.is_ok_and(|t| t.incomplete),
                "{head:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_genre_written_as_a_number_has_its_name() {
        for (written, genre) in [
            ("(17)", Some("Rock")),
            ("17", Some("Rock")),
            ("(17)(4)Custom", Some("Rock; Disco; Custom")),
            ("Pop/Rock", Some("Pop/Rock")),
            ("80s", Some("80s")),
        ] {
            let mut file = b"ID3\x03\0\0\0\0\0".to_vec();
            file.push(written.len() as u8 + 11);
            file.extend_from_slice(b"TCON\0\0\0");
            file.extend_from_slice(&[written.len() as u8 + 1, 0, 0, 0]);
            file.extend_from_slice(written.as_bytes());
            file.extend_from_slice(b"\xff\xfb\x90\x64");
            file.resize(600, 0);
            let info = read_from(&lj_tags::ByteArraySource::new(&file)).unwrap();
            assert_eq!(info.genre.as_deref(), genre, "{written}");
        }
    }

    /// An MP3 file with an ID3v2.3 tag of these frames.
    fn mp3(frames: &[(&[u8; 4], &str)]) -> Vec<u8> {
        let mut body = Vec::new();
        for (id, text) in frames {
            body.extend_from_slice(*id);
            body.extend_from_slice(&[0, 0, 0, text.len() as u8 + 1, 0, 0, 0]);
            body.extend_from_slice(text.as_bytes());
        }
        let mut file = b"ID3\x03\0\0\0\0".to_vec();
        file.extend([(body.len() >> 7) as u8, (body.len() & 0x7F) as u8]);
        file.extend(body);
        file.extend_from_slice(b"\xff\xfb\x90\x64");
        file.resize(file.len() + 600, 0);
        file
    }

    fn info_of(file: &[u8]) -> TagInfo {
        read_from(&lj_tags::ByteArraySource::new(file)).unwrap()
    }

    #[test]
    fn an_album_artist_and_a_genre_in_user_texts_are_read() {
        for name in ["ALBUM ARTIST", "ALBUMARTIST", "Album Artist"] {
            let artist = format!("{name}\0Band");
            let file = mp3(&[
                (b"TIT2", "Song"),
                (b"TXXX", artist.as_str()),
                (b"TXXX", "GENRE\0Dub"),
            ]);
            let info = info_of(&file);
            assert_eq!(info.album_artist.as_deref(), Some("Band"), "{name}");
            assert_eq!(info.genre.as_deref(), Some("Dub"));
        }
        // Blank frames say nothing, and full ones are not written over.
        let user = [(b"TXXX", "ALBUMARTIST\0Band"), (b"TXXX", "GENRE\0Dub")];
        let info = info_of(&mp3(&[(b"TPE2", " "), (b"TCON", " "), user[0], user[1]]));
        assert_eq!(info.album_artist.as_deref(), Some("Band"));
        assert_eq!(info.genre.as_deref(), Some("Dub"));
        let info = info_of(&mp3(&[
            (b"TPE2", "Own"),
            (b"TCON", "Rock"),
            user[0],
            user[1],
        ]));
        assert_eq!(info.album_artist.as_deref(), Some("Own"));
        assert_eq!(info.genre.as_deref(), Some("Rock"));
        let info = info_of(&mp3(&[(b"TIT2", "Song")]));
        assert_eq!((info.album_artist, info.genre), (None, None));
    }

    #[test]
    fn an_artist_of_spaces_is_none() {
        let info = info_of(&mp3(&[(b"TIT2", "Song"), (b"TPE1", "   ")]));
        assert!(info.artists.is_empty() && info.credit.is_none());
        let info = info_of(&mp3(&[(b"TPE1", " "), (b"TXXX", "ARTISTS\0A; ;B")]));
        assert_eq!(info.artists, ["A", "B"]);
        assert_eq!(info.credit.as_deref(), Some("A, B"));
    }

    /// The tag inside a WAV file, and what its own list of texts adds.
    #[test]
    fn a_wav_file_has_the_names_in_it() {
        let mut tag = mp3(&[(b"TIT2", "Song"), (b"TPE2", "Band"), (b"TORY", "1971")]);
        tag.truncate(tag.len() - 604);
        let mut file = b"RIFF\0\0\0\0WAVE".to_vec();
        let texts = b"INFOIART\x06\0\0\0ArtistICRD\x04\0\0\x001999IGNR\x04\0\0\0(17)";
        for (id, body) in [
            (b"data", &[0u8; 41][..]),
            (b"LIST", &texts[..]),
            (b"id3 ", &tag[..]),
        ] {
            file.extend_from_slice(id);
            file.extend_from_slice(&(body.len() as u32).to_le_bytes());
            file.extend_from_slice(body);
            file.resize(file.len().next_multiple_of(2), 0);
        }
        let info = info_of(&file);
        assert_eq!(info.title.as_deref(), Some("Song"));
        assert_eq!(info.artists, ["Artist"]);
        assert_eq!(info.album_artist.as_deref(), Some("Band"));
        assert_eq!(info.genre.as_deref(), Some("Rock"));
        assert_eq!((info.year, info.original_year), (Some(1999), Some(1971)));
        assert!(!info.incomplete);
    }

    /// The ID3v2.2 tag of an old iTunes, which no edit takes, still names the song.
    #[test]
    fn a_song_whose_tag_cannot_be_edited_has_its_names() {
        let mut body = Vec::new();
        for (id, text) in [
            (b"TT2", "Song"),
            (b"TP1", "Artist"),
            (b"TAL", "Album"),
            (b"TYE", "1999"),
            (b"TOR", "1971"),
            (b"TRK", "4/9"),
        ] {
            body.extend_from_slice(id);
            body.extend_from_slice(&[0, 0, text.len() as u8 + 1, 0]);
            body.extend_from_slice(text.as_bytes());
        }
        let mut file = b"ID3\x02\0\0\0\0\0".to_vec();
        file.push(body.len() as u8);
        file.extend(body);
        file.extend_from_slice(b"\xff\xfb\x90\x64");
        file.resize(600, 0);
        let info = read_from(&lj_tags::ByteArraySource::new(&file)).unwrap();
        assert_eq!(info.title.as_deref(), Some("Song"));
        assert_eq!(info.artists, ["Artist"]);
        assert_eq!(info.album.as_deref(), Some("Album"));
        assert_eq!((info.year, info.original_year), (Some(1999), Some(1971)));
        assert_eq!(info.track_number, Some(4));
    }
}
