// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Files whose tags the editor leaves alone: the library shows what can be read of them, and the
//! editor goes on refusing them.

#[path = "id3a_support/mod.rs"]
mod id3;
#[path = "mp4_support/mod.rs"]
mod mp4;
#[path = "xiph_support/mod.rs"]
mod xiph;

use id3::{
    build, build_with, cat, latin1_body, mp3_payload, utf16_body, v1_extended_trailer, v1_trailer,
    v1_trailer_default, BuildOptions, TestFrame,
};
use lj_tags::tag_codec;
use lj_tags::tag_model::TagEdits;
use lj_tags::write_plan::WritePlan;
use lj_tags::{
    read_cover, read_lyrics, read_tags, read_tags_to_show, ByteArraySource, TagRefusal,
    TagSnapshot, MAX_COVER_BYTES,
};
use xiph::{ogg_fixtures, png};

/// What the library takes from `file`, once the editor is seen to refuse it for `reason`, to show
/// nothing of it, and to plan no edit.
fn library_reads(file: &[u8], reason: TagRefusal) -> TagSnapshot {
    let source = ByteArraySource::new(file);
    let shown = read_tags_to_show(&source).unwrap().unwrap();
    assert_eq!((shown.refusal, shown.title), (Some(reason), None));
    let edits = TagEdits {
        title: Some("Another".to_string()),
        ..TagEdits::default()
    };
    let plan = tag_codec::plan(&source, &edits).unwrap();
    assert!(matches!(plan, WritePlan::Refused(r) if r == reason));
    let tags = read_tags(&source).unwrap().unwrap();
    assert_eq!(tags.refusal, Some(reason));
    tags
}

fn cover_of(file: &[u8]) -> Option<(Vec<u8>, String)> {
    let cover = read_cover(&ByteArraySource::new(file), MAX_COVER_BYTES).unwrap();
    cover.map(|c| (c.bytes, c.mime))
}

fn lyrics_of(file: &[u8]) -> Option<String> {
    let lyrics = read_lyrics(&ByteArraySource::new(file)).unwrap();
    lyrics.map(|l| l.text())
}

fn text(id: &str, value: &str) -> TestFrame {
    TestFrame::new(id, latin1_body(value))
}

fn unsynchronised(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, &b) in bytes.iter().enumerate() {
        out.push(b);
        if b == 0xFF
            && bytes
                .get(i + 1)
                .is_none_or(|&next| next == 0 || next >= 0xE0)
        {
            out.push(0);
        }
    }
    out
}

/// `tag` with its body in place of the one it has.
fn with_body(tag: &[u8], flags: u8, body: &[u8]) -> Vec<u8> {
    let size = id3::syncsafe(body.len() as i32);
    cat(&[&tag[..5], &[flags], &size, body])
}

/// An ID3v2.2 tag: three-letter names and sizes of three bytes.
fn old_tag(frames: &[(&str, Vec<u8>)], flags: u8, padding: usize) -> Vec<u8> {
    let mut body = Vec::new();
    for (id, content) in frames {
        body.extend_from_slice(id.as_bytes());
        body.extend_from_slice(&(content.len() as u32).to_be_bytes()[1..]);
        body.extend_from_slice(content);
    }
    body.resize(body.len() + padding, 0);
    if flags & 0x80 != 0 {
        body = unsynchronised(&body);
    }
    with_body(b"ID3\x02\0", flags, &body)
}

fn old_frames(cover: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("TT2", latin1_body("Song\0")),
        ("TP1", utf16_body("Кино")),
        ("TP2", latin1_body("Various")),
        ("TAL", utf16_body("Ночь")),
        ("TRK", latin1_body("3/12")),
        ("TPA", latin1_body("1/2")),
        ("TYE", latin1_body("1986")),
        ("TOR", latin1_body("1985")),
        ("TCO", latin1_body("(17)")),
        ("TEN", latin1_body("iTunes v4")),
        ("PIC", cat(&[&[0], b"PNG", &[3], b"front\0", cover])),
        ("ULT", cat(&[&[0], b"eng", b"\0", b"one\ntwo"])),
    ]
}

fn assert_old_tags(tags: &TagSnapshot) {
    let is = |field: &Option<String>, value: &str| assert_eq!(field.as_deref(), Some(value));
    is(&tags.title, "Song");
    is(&tags.artist, "Кино");
    is(&tags.album_artist, "Various");
    is(&tags.album, "Ночь");
    is(&tags.year, "1986");
    is(&tags.genre, "(17)");
    assert_eq!((tags.track_number, tags.track_total), (Some(3), Some(12)));
    assert_eq!((tags.disc_number, tags.disc_total), (Some(1), Some(2)));
    assert_eq!(tags.original_dates[0].value, "1985");
}

#[test]
fn the_tag_of_an_old_itunes_is_read() {
    let cover = png(3, 3);
    for (flags, padding) in [(0, 0), (0, 200), (0x80, 0), (0x80, 7)] {
        let tag = old_tag(&old_frames(&cover), flags, padding);
        let file = cat(&[&tag, &mp3_payload(500)]);
        assert_old_tags(&library_reads(&file, TagRefusal::Id3UnsupportedVersion));
        let expected = (cover.clone(), "image/png".to_string());
        assert_eq!(cover_of(&file), Some(expected), "{flags} {padding}");
        assert_eq!(lyrics_of(&file).as_deref(), Some("one\ntwo"));
    }
    // The compression nobody defined.
    let packed = old_tag(&old_frames(&cover), 0x40, 0);
    let file = cat(&[&packed, &mp3_payload(500)]);
    let tags = library_reads(&file, TagRefusal::Id3UnsupportedVersion);
    assert_eq!((tags.title, cover_of(&file)), (None, None));
}

#[test]
fn a_damaged_old_tag_gives_the_frames_before_the_damage() {
    let good = old_tag(&[("TT2", latin1_body("Song"))], 0, 0);
    let good = &good[10..];
    for damage in [
        // A size past the end of the tag, junk, a header cut short.
        &b"TP1\xff\xff\xff\0Artist"[..],
        b"\x01\x02\x03\x04\x05\x06\x07\x08",
        b"TP1\0",
    ] {
        let file = cat(&[
            &with_body(b"ID3\x02\0", 0, &cat(&[good, damage])),
            &mp3_payload(500),
        ]);
        let tags = library_reads(&file, TagRefusal::Id3UnsupportedVersion);
        assert_eq!(tags.title.as_deref(), Some("Song"), "{damage:?}");
        assert_eq!(tags.artist, None, "{damage:?}");
    }
    // Every length a cut can leave.
    let whole = cat(&[&old_tag(&old_frames(&png(3, 3)), 0, 20), &mp3_payload(50)]);
    for end in 0..whole.len() {
        let source = ByteArraySource::new(&whole[..end]);
        let _ = read_tags(&source).unwrap();
        let _ = read_cover(&source, MAX_COVER_BYTES).unwrap();
        let _ = read_lyrics(&source).unwrap();
    }
}

#[test]
fn a_tag_unsynchronised_as_a_whole_is_read() {
    let cover = cat(&[&png(3, 3), &[0xFF, 0xE0, 0xFF, 0, 1]]);
    let picture = cat(&[&[0], b"image/png\0", &[3, 0], &cover]);
    let frames = [
        TestFrame::new("TIT2", utf16_body("Кино")),
        text("TPE1", "Artist"),
        TestFrame::new("APIC", picture),
        text("TALB", "Album"),
    ];
    let expected = Some((cover, "image/png".to_string()));

    let plain = build(3, &frames);
    let body = unsynchronised(&plain[10..]);
    assert!(body.len() > plain.len() - 10);
    let third = cat(&[&with_body(&plain, 0x80, &body), &mp3_payload(500)]);

    // Some writers of ID3v2.4 say it of the tag alone, or say it of what is not.
    let said = BuildOptions {
        header_flags: 0x80,
        ..BuildOptions::default()
    };
    let untrue = cat(&[&build_with(4, &frames, said), &mp3_payload(500)]);
    let whole = [0, 1, 2, 3].map(|i| TestFrame {
        id: frames[i].id.clone(),
        body: unsynchronised(&frames[i].body),
        flags: [0, 0],
    });
    let said = BuildOptions {
        header_flags: 0x80,
        ..BuildOptions::default()
    };
    let whole = cat(&[&build_with(4, &whole, said), &mp3_payload(500)]);

    // In ID3v2.4 each frame is, and says so.
    let frames = frames.map(|f| TestFrame {
        id: f.id,
        body: unsynchronised(&f.body),
        flags: [0, 0x02],
    });
    let options = |with_footer| BuildOptions {
        header_flags: 0x80,
        with_footer,
        ..BuildOptions::default()
    };
    let fourth = cat(&[&build_with(4, &frames, options(false)), &mp3_payload(500)]);
    let footed = cat(&[&build_with(4, &frames, options(true)), &mp3_payload(500)]);

    for file in [third, untrue, whole, fourth, footed] {
        let tags = library_reads(&file, TagRefusal::Id3Unsynchronised);
        assert_eq!(tags.title.as_deref(), Some("Кино"));
        assert_eq!(tags.artist.as_deref(), Some("Artist"));
        assert_eq!(tags.album.as_deref(), Some("Album"));
        assert_eq!(cover_of(&file), expected);
    }
}

#[test]
fn a_trailer_no_edit_could_carry_over_hides_no_tags() {
    let tag = build(3, &[text("TIT2", "Song"), text("TPE1", "Artist")]);
    let old = v1_trailer_default();
    let sound = mp3_payload(500);
    let reason = TagRefusal::Id3UnsupportedLegacyTag;
    let extended = cat(&[&v1_extended_trailer(), &old]);
    let stacked = old.repeat(5);
    for trailer in [&extended, &stacked] {
        let tags = library_reads(&cat(&[&tag, &sound, trailer]), reason);
        assert_eq!(tags.title.as_deref(), Some("Song"));
        assert_eq!(tags.artist.as_deref(), Some("Artist"));
        // What only the trailer says.
        assert_eq!(tags.album.as_deref(), Some("Old v1 album"));
        // The trailer alone.
        let tags = library_reads(&cat(&[&sound, trailer]), reason);
        assert_eq!(tags.title.as_deref(), Some("Old v1 title"));
        assert_eq!(tags.year.as_deref(), Some("1999"));
    }
}

#[test]
fn frames_before_a_damaged_one_are_read() {
    let song = [text("TIT2", "Song"), text("TPE1", "Artist")];
    let body = build(3, &song)[10..].to_vec();
    let sound = mp3_payload(500);
    let head = b"ID3\x03\0";
    let reason = TagRefusal::Id3MalformedFrames;
    for damage in [
        &b"TALB\x7f\xff\xff\xff\0\0\0Album"[..],
        b"\0\0\0\0junk in the padding\0\0",
        b"\x01\x02junk where a frame would be",
    ] {
        let file = cat(&[&with_body(head, 0, &cat(&[&body, damage])), &sound]);
        let tags = library_reads(&file, reason);
        assert_eq!(tags.title.as_deref(), Some("Song"), "{damage:?}");
        assert_eq!(tags.artist.as_deref(), Some("Artist"), "{damage:?}");
        assert_eq!(tags.album, None, "{damage:?}");
    }
    // A size that takes a part of the next frame in gives no title made of both.
    let mut swallowed = body.clone();
    swallowed[7] += 12;
    let file = cat(&[&with_body(head, 0, &swallowed), &sound]);
    assert_eq!(library_reads(&file, reason).title, None);
    // A tag that claims more than the file has.
    let mut long = cat(&[&with_body(head, 0, &body), &[0; 10]]);
    long[6] = 0x7F;
    let tags = library_reads(&long, TagRefusal::Truncated);
    assert_eq!(tags.artist.as_deref(), Some("Artist"));
}

#[test]
fn a_tag_in_front_of_another_container_is_read_with_what_that_adds() {
    let ogg = ogg_fixtures::opus(
        &[("TITLE", "Inner"), ("ALBUM", "Album"), ("LYRICS", "a word")],
        0,
    );
    let mp4 = mp4::file(
        Some(&[
            mp4::text(b"\xa9nam", "Inner"),
            mp4::text(b"\xa9alb", "Album"),
        ]),
        &mp4::Opts::default(),
    );
    let tag = build(3, &[text("TIT2", "Song")]);
    for inner in [&ogg, &mp4] {
        let file = cat(&[&tag, inner]);
        let tags = library_reads(&file, TagRefusal::Id3BeforeOtherContainer);
        assert_eq!(tags.title.as_deref(), Some("Song"));
        assert_eq!(tags.album.as_deref(), Some("Album"));
    }
    assert_eq!(lyrics_of(&cat(&[&tag, &ogg])).as_deref(), Some("a word"));
}

#[test]
fn an_mp4_file_no_edit_can_move_is_read() {
    let items = [
        mp4::text(b"\xa9nam", "Song"),
        mp4::text(b"\xa9ART", "Artist"),
        mp4::text(b"\xa9lyr", "a word"),
        mp4::covers(&[(14, png(3, 3))]),
    ];
    let plain = mp4::file(Some(&items), &mp4::Opts::default());
    let fragmented = cat(&[&plain, &mp4::leaf(b"moof", &[0; 16])]);
    let protected = mp4::file(
        Some(&items),
        &mp4::Opts {
            sample_entry: *b"drms",
            ..mp4::Opts::default()
        },
    );
    // The four zero bytes QuickTime ends a list of user data with.
    let user_data = cat(&[&mp4::meta(&items, 0, true), &[0; 4]]);
    let ended = cat(&[
        &mp4::ftyp(),
        &mp4::container(
            b"moov",
            &[
                mp4::leaf(b"mvhd", &[0; 100]),
                mp4::leaf(b"udta", &user_data),
            ],
        ),
    ]);
    for (file, reason) in [
        (fragmented, TagRefusal::Mp4Fragmented),
        (protected, TagRefusal::Mp4DrmProtected),
        (ended, TagRefusal::Mp4MalformedAtoms),
    ] {
        let tags = library_reads(&file, reason);
        assert_eq!(tags.title.as_deref(), Some("Song"), "{reason:?}");
        assert_eq!(tags.artist.as_deref(), Some("Artist"), "{reason:?}");
        let cover = cover_of(&file).map(|(bytes, _)| bytes);
        assert_eq!(cover, Some(png(3, 3)), "{reason:?}");
        assert_eq!(lyrics_of(&file).as_deref(), Some("a word"), "{reason:?}");
    }
}

#[test]
fn an_ogg_file_with_a_damaged_page_is_read() {
    let (key, picture) = ogg_fixtures::picture(3, &png(3, 3));
    let pairs = [
        ("TITLE", "Song"),
        ("ALBUMARTIST", "First"),
        ("ALBUMARTIST", "Second"),
        (&key[..], &picture[..]),
    ];
    for mut file in [
        ogg_fixtures::opus(&pairs, 0),
        ogg_fixtures::vorbis(&pairs, 0),
    ] {
        // The checksum of the second page, the one the comments begin on.
        let second = 1 + file[1..].windows(4).position(|w| w == b"OggS").unwrap();
        file[second + 22] ^= 1;
        let tags = library_reads(&file, TagRefusal::OggBadPageCrc);
        assert_eq!(tags.title.as_deref(), Some("Song"));
        // As in the files in good order: the library takes the first alone.
        assert_eq!(tags.album_artist.as_deref(), Some("First"));
        assert_eq!(cover_of(&file).map(|(bytes, _)| bytes), Some(png(3, 3)));
    }
}

#[test]
fn a_flac_file_with_two_lists_of_comments_is_read() {
    let block = |kind: u8, body: &[u8]| {
        let size = (body.len() as u32).to_be_bytes();
        cat(&[&[kind], &size[1..], body])
    };
    let list = |title: &str| xiph::encode_comments(b"x", &xiph::entries(&[("TITLE", title)]));
    let file = cat(&[
        b"fLaC",
        &block(0, &[0; 34]),
        &block(4, &list("Song")),
        &block(0x84, &list("Another")),
        &[0; 64],
    ]);
    let tags = library_reads(&file, TagRefusal::FlacMalformedMetadata);
    assert_eq!(tags.title.as_deref(), Some("Song"));
}

#[test]
fn a_file_without_tags_stays_without() {
    let file = mp3_payload(500);
    let source = ByteArraySource::new(&file);
    let tags = read_tags(&source).unwrap().unwrap();
    assert_eq!((tags.refusal, tags.title), (None, None));
    // Its trailer is taken as before.
    let file = cat(&[&file, &v1_trailer("Song", "", "", "", "", 255)]);
    let tags = read_tags(&ByteArraySource::new(&file)).unwrap().unwrap();
    assert_eq!(tags.title.as_deref(), Some("Song"));
    assert_eq!(tags.refusal, None);
}
