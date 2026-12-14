// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TagFactsTest.kt

#[path = "facts_support/mod.rs"]
mod support;

use lj_tags::genre_tags::{self, ByteSource};
use lj_tags::tag_facts::{self, EmbeddedTagFacts};
use lj_tags::ByteArraySource;
use support::{art_frame, build_id3, latin1_body, mp3_payload, utf16_body, utf8_body, TestFrame};

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn comments(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn from(pairs: &[(&str, &str)]) -> EmbeddedTagFacts {
    tag_facts::from_comments(&comments(pairs))
}

/// Kotlin's `TagFacts.embedded(ByteArraySource(bytes))`.
fn positional(bytes: &[u8]) -> Option<EmbeddedTagFacts> {
    lj_tags::read_facts(&ByteArraySource::new(bytes))
}

/// The one-pass stream the Kotlin test reads through, with its position visible.
struct ArraySource {
    bytes: Vec<u8>,
    position: i64,
}

impl ArraySource {
    fn new(bytes: Vec<u8>) -> ArraySource {
        ArraySource { bytes, position: 0 }
    }
}

impl ByteSource for ArraySource {
    fn read(&mut self, count: i64) -> Option<Vec<u8>> {
        if count > self.bytes.len() as i64 - self.position {
            return None;
        }
        let out = self.bytes[self.position as usize..(self.position + count) as usize].to_vec();
        self.position += count;
        Some(out)
    }

    fn read_up_to(&mut self, count: i64) -> Vec<u8> {
        let n = count.min(self.bytes.len() as i64 - self.position);
        self.read(n).expect("read_up_to")
    }

    fn skip(&mut self, count: i64) -> bool {
        if count > self.bytes.len() as i64 - self.position {
            return false;
        }
        self.position += count;
        true
    }
}

fn little_endian(value: usize) -> [u8; 4] {
    (value as u32).to_le_bytes()
}

#[test]
fn language_and_original_year_are_read_from_real_id3_frames_without_reading_audio() {
    for major in [3u8, 4] {
        let language_bodies = [
            latin1_body("rus/eng"),
            utf16_body("rus\u{0}eng"),
            utf8_body("русский"),
        ];
        for (index, language_body) in language_bodies.into_iter().enumerate() {
            let tag = build_id3(
                major,
                &[
                    art_frame(4_096),
                    TestFrame::new("TLAN", language_body),
                    TestFrame::new(
                        if major == 3 { "TYER" } else { "TDRC" },
                        latin1_body("2012"),
                    ),
                    TestFrame::new(
                        if major == 3 { "TORY" } else { "TDOR" },
                        latin1_body("1987"),
                    ),
                ],
            );
            let mut source = ArraySource::new([tag.clone(), mp3_payload()].concat());
            let facts = tag_facts::embedded_stream(&mut source).expect("facts");
            assert_eq!(
                Some(["rus/eng", "rus", "русский"][index].to_string()),
                facts.language
            );
            assert_eq!(Some(1987), facts.original_year);
            assert_eq!(Some(2012), facts.year);
            // The tag, and the four bytes after it that tell an ID3 tag in front of FLAC or Ogg.
            assert_eq!(
                tag.len() as i64 + 4,
                source.position,
                "Only the ID3 prefix is needed"
            );
        }
    }
}

#[test]
fn language_and_original_year_survive_vorbis_comments_with_unrelated_metadata() {
    let entries = [
        "TITLE=Example",
        "DATE=2012",
        "ORIGINALDATE=1987-06-12",
        "LANGUAGE= ron ",
        "GENRE=Pop",
        "ARTISTS=First;Second",
    ];
    let mut body = little_endian(1).to_vec();
    body.push(b'v');
    body.extend_from_slice(&little_endian(entries.len()));
    for entry in entries {
        body.extend_from_slice(&little_endian(entry.len()));
        body.extend_from_slice(entry.as_bytes());
    }
    let size = body.len();
    let header = [0x84, (size >> 16) as u8, (size >> 8) as u8, size as u8];
    let mut file = b"fLaC".to_vec();
    file.extend_from_slice(&[0, 0, 0, 34]);
    file.extend(vec![0u8; 34]);
    file.extend_from_slice(&header);
    file.extend(body);
    let facts = tag_facts::embedded_stream(&mut ArraySource::new(file)).expect("facts");
    assert_eq!(Some("ron".to_string()), facts.language);
    assert_eq!(Some(1987), facts.original_year);
    assert_eq!(Some(2012), facts.year);
    assert_eq!(strings(&["Pop"]), facts.genres);
    assert_eq!(strings(&["First", "Second"]), facts.artists);
}

#[test]
fn vorbis_artists_fields_become_the_credit_list() {
    let facts = from(&[
        ("ARTIST", "Gorillaz feat. Bootie Brown"),
        ("ARTISTS", "Gorillaz"),
        ("ARTISTS", "Bootie Brown"),
        ("GENRE", "Electronic"),
        ("ORIGINALDATE", "2005-05-24"),
    ]);
    assert_eq!(strings(&["Gorillaz", "Bootie Brown"]), facts.artists);
    assert_eq!(strings(&["Electronic"]), facts.genres);
    assert_eq!(Some(2005), facts.original_year);
}

#[test]
fn language_comes_from_the_tag_verbatim_and_only_once() {
    assert_eq!(
        Some("rus".to_string()),
        from(&[("LANGUAGE", " rus ")]).language
    );
    assert_eq!(
        Some("English".to_string()),
        from(&[("TLAN", "English"), ("LANGUAGE", "rus")]).language
    );
    assert_eq!(None, from(&[("LANGUAGE", "")]).language);
    // A field that is really a comment does not become a language.
    assert_eq!(None, from(&[("LANGUAGE", &"x".repeat(40))]).language);
    assert_eq!(None, from(&[("GENRE", "Pop")]).language);
}

#[test]
fn the_album_is_the_files_own_and_blank_is_none() {
    assert_eq!(
        Some("Abbey Road".to_string()),
        from(&[("ALBUM", " Abbey Road ")]).album
    );
    assert_eq!(
        Some("Let It Be".to_string()),
        from(&[("TALB", "Let It Be"), ("ALBUM", "Help!")]).album
    );
    assert_eq!(None, from(&[("ALBUM", "  ")]).album);
    assert_eq!(None, from(&[("ALBUMARTIST", "The Beatles")]).album);
}

#[test]
fn a_tag_read_in_part_does_not_say_it_names_no_album() {
    assert!(!from(&[("GENRE", "Pop"), (genre_tags::INCOMPLETE, "")]).album_known);
    assert!(from(&[("ALBUM", "Help!"), (genre_tags::INCOMPLETE, "")]).album_known);
    assert!(from(&[("GENRE", "Pop")]).album_known);
}

#[test]
fn a_lone_display_artist_is_never_guessed_apart() {
    // A single ARTIST field carries no split information and produces no credit list.
    let facts = from(&[("ARTIST", "Crosby, Stills & Nash")]);
    assert_eq!(Vec::<String>::new(), facts.artists);
}

#[test]
fn multiple_artist_fields_are_a_legitimate_multi_credit() {
    let facts = from(&[("ARTIST", "William Davies"), ("ARTIST", "Edward Nutbrown")]);
    assert_eq!(
        strings(&["William Davies", "Edward Nutbrown"]),
        facts.artists
    );
}

#[test]
fn joined_txxx_artists_split_on_list_separators_only() {
    assert_eq!(
        strings(&["Gorillaz", "Bootie Brown"]),
        tag_facts::split_artists("Gorillaz;Bootie Brown")
    );
    assert_eq!(
        strings(&["Gorillaz", "Bootie Brown"]),
        tag_facts::split_artists("Gorillaz\u{0}Bootie Brown")
    );
    // A space never separates: one person, two words.
    assert_eq!(
        strings(&["Bootie Brown"]),
        tag_facts::split_artists("Bootie Brown")
    );
}

#[test]
fn original_year_comes_from_the_first_sane_source() {
    assert_eq!(Some(1987), from(&[("TDOR", "1987")]).original_year);
    assert_eq!(
        Some(1987),
        from(&[("ORIGINALYEAR", "1987-06")]).original_year
    );
    assert_eq!(None, from(&[("TDOR", "0000")]).original_year);
    assert_eq!(None, from(&[("TDOR", "next year")]).original_year);
    // Classical tagging puts the composition year here; that intent survives.
    assert_eq!(Some(1707), from(&[("ORIGINALDATE", "1707")]).original_year);
}

#[test]
fn the_files_own_year_comes_from_its_date_field_in_any_spelling() {
    assert_eq!(Some(1997), from(&[("DATE", "1997")]).year);
    assert_eq!(Some(2001), from(&[("TDRC", "2001-06-20")]).year);
    assert_eq!(Some(1979), from(&[("YEAR", "1979")]).year);
    assert_eq!(Some(1984), from(&[("TYER", "1984")]).year);
    // The first sane value wins; a placeholder does not block a later real one.
    assert_eq!(Some(1999), from(&[("DATE", "1999"), ("YEAR", "2005")]).year);
    assert_eq!(Some(2005), from(&[("DATE", "0000"), ("YEAR", "2005")]).year);
    assert_eq!(None, from(&[("DATE", "someday")]).year);
    // The original year is a different fact and never stands in for the edition year.
    assert_eq!(None, from(&[("ORIGINALDATE", "1987")]).year);
    assert_eq!(
        EmbeddedTagFacts {
            year: Some(2012),
            ..EmbeddedTagFacts::default()
        },
        from(&[("DATE", "2012")]),
    );
}

#[test]
fn an_id3v23_year_frame_is_read_as_the_files_year() {
    let tag = build_id3(3, &[TestFrame::new("TYER", latin1_body("1983"))]);
    let facts = tag_facts::embedded_stream(&mut ArraySource::new([tag, mp3_payload()].concat()))
        .expect("facts");
    assert_eq!(Some(1983), facts.year);
    assert_eq!(None, facts.original_year);
}

#[test]
fn a_year_alone_makes_the_facts_non_empty() {
    let facts = EmbeddedTagFacts {
        year: Some(1990),
        ..EmbeddedTagFacts::default()
    };
    assert!(!facts.is_empty());
}

#[test]
fn duplicate_credits_collapse_case_insensitively() {
    let facts = from(&[
        ("ARTISTS", "Gorillaz"),
        ("ARTISTS", "gorillaz"),
        ("ARTISTS", "Bootie Brown"),
    ]);
    assert_eq!(strings(&["Gorillaz", "Bootie Brown"]), facts.artists);
}

#[test]
fn the_album_artist_comes_from_any_spelling_of_the_field() {
    assert_eq!(
        Some("Various Artists".to_string()),
        from(&[("ALBUMARTIST", " Various Artists ")]).album_artist
    );
    assert_eq!(
        Some("VA".to_string()),
        from(&[("ALBUM ARTIST", "VA")]).album_artist
    );
    assert_eq!(
        Some("VA".to_string()),
        from(&[("ALBUM_ARTIST", "VA"), ("ALBUMARTIST", "Other")]).album_artist
    );
    assert_eq!(None, from(&[("ALBUMARTIST", "  ")]).album_artist);
}

#[test]
fn the_album_artist_is_read_from_an_id3_tpe2_frame() {
    let tagged = lj_tags::id3_tags::update_tag(
        &[&[0xFF, 0xFB, 0x90, 0x64][..], &[0u8; 1024]].concat(),
        &lj_tags::tag_model::TagEdits {
            album_artist: Some("Various Artists".to_string()),
            ..lj_tags::tag_model::TagEdits::default()
        },
        lj_tags::id3_model::Id3Version::V2_3,
    )
    .expect("tagged");
    assert_eq!(
        Some("Various Artists".to_string()),
        tag_facts::embedded_stream(&mut ArraySource::new(tagged)).and_then(|f| f.album_artist)
    );
}

fn mpeg_audio() -> Vec<u8> {
    let mut out = vec![0xFF, 0xFB, 0x90, 0x64];
    out.extend(vec![0u8; 1024]);
    out
}

fn id3v1(album: &str) -> Vec<u8> {
    let mut trailer = vec![0u8; 128];
    trailer[..3].copy_from_slice(b"TAG");
    trailer[3..3 + 7].copy_from_slice(b"A title");
    trailer[63..63 + album.len()].copy_from_slice(album.as_bytes());
    trailer[127] = 0xFF;
    trailer
}

/// An ID3v2.2 tag: three-letter frame names and three-byte frame sizes.
fn id3v22(frames: &[(&str, Vec<u8>)], padding: usize, flags: u8) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, content) in frames {
        let size = content.len();
        body.extend_from_slice(name.as_bytes());
        body.extend_from_slice(&[(size >> 16) as u8, (size >> 8) as u8, size as u8]);
        body.extend_from_slice(content);
    }
    body.extend(vec![0u8; padding]);
    let mut out = b"ID3".to_vec();
    out.extend_from_slice(&[2, 0, flags]);
    out.extend_from_slice(&support::syncsafe(body.len()));
    out.extend(body);
    out
}

#[test]
fn an_mp3_without_any_tag_is_read_and_names_no_album() {
    // The commonest file with neither album nor cover (issue #39).
    let facts = positional(&mpeg_audio()).expect("facts");
    assert_eq!(None, facts.album);
    assert!(facts.album_known);
    assert!(facts.is_empty());
}

#[test]
fn an_mp3_with_only_an_id3v1_trailer_names_that_trailers_album() {
    assert_eq!(
        Some("Blue".to_string()),
        positional(&[mpeg_audio(), id3v1("Blue")].concat()).and_then(|f| f.album)
    );
    let blank = positional(&[mpeg_audio(), id3v1("")].concat()).expect("facts");
    assert_eq!(None, blank.album);
    assert!(blank.album_known);
}

#[test]
fn an_id3v22_tag_answers_whether_it_names_an_album() {
    let title = ("TT2", [&[0u8][..], b"A title"].concat());
    let album = ("TAL", [&[0u8][..], b"Abbey Road", &[0u8]].concat());
    let picture = ("PIC", vec![0x55u8; 3_000]);
    assert_eq!(
        Some("Abbey Road".to_string()),
        positional(
            &[
                id3v22(&[title.clone(), picture.clone(), album], 16, 0),
                mpeg_audio()
            ]
            .concat()
        )
        .and_then(|f| f.album),
    );
    let utf16 = ("TAL", vec![1, 0xFF, 0xFE, b'H', 0, b'i', 0]);
    assert_eq!(
        Some("Hi".to_string()),
        positional(&[id3v22(&[utf16], 0, 0), mpeg_audio()].concat()).and_then(|f| f.album),
    );
    let none =
        positional(&[id3v22(&[title, picture], 16, 0), mpeg_audio()].concat()).expect("facts");
    assert_eq!(None, none.album);
    assert!(none.album_known);
}

#[test]
fn a_file_no_reader_can_judge_is_read_but_cannot_tell_its_album() {
    let mut wave = b"RIFF".to_vec();
    wave.extend(vec![0u8; 4]);
    wave.extend_from_slice(b"WAVEfmt ");
    wave.extend(vec![0u8; 64]);
    // An ID3v2.2 tag whose frames cannot be followed: unsynchronised, or cut short.
    let album = ("TAL", [&[0u8][..], b"Abbey Road"].concat());
    let unsynchronised = [id3v22(std::slice::from_ref(&album), 16, 0x80), mpeg_audio()].concat();
    let mut cut = id3v22(&[album], 16, 0);
    cut.resize(18, 0);
    // An ID3v2.3 tag the strict reader refuses (the unsynchronisation flag).
    let mut refused = b"ID3".to_vec();
    refused.extend_from_slice(&[3, 0, 0x80, 0, 0, 0, 20]);
    refused.extend(vec![0u8; 20]);
    refused.extend(mpeg_audio());
    for bytes in [wave, unsynchronised, cut, refused, Vec::new()] {
        let facts = positional(&bytes).expect("facts");
        assert!(!facts.album_known);
        assert!(facts.is_empty());
    }
}
