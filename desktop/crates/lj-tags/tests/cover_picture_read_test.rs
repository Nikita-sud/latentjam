// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: CoverPictureReadTest.kt

#[path = "id3b_support/mod.rs"]
mod support;

use lj_tags::checksums::Crc32;
use lj_tags::tag_codec;
use lj_tags::{ByteArraySource, CoverPicture, TagSnapshot, MAX_COVER_BYTES};
use support::{
    build, cat, flac, jpeg, jpeg_with, latin1_body, mp3_payload, mp4, ogg, pairs, png, png_with,
    TestFrame,
};

fn front() -> Vec<u8> {
    jpeg(300, 300)
}

fn other() -> Vec<u8> {
    png(40, 40)
}

fn apic(kind: u8, data: &[u8], mime: &str) -> TestFrame {
    TestFrame::new("APIC", cat(&[&[0], mime.as_bytes(), &[0, kind, 0], data]))
}

fn read_cover(file: &[u8], max_bytes: i32) -> Option<CoverPicture> {
    tag_codec::read_cover(&ByteArraySource::new(file), max_bytes).expect("io")
}

fn read(file: &[u8]) -> Option<TagSnapshot> {
    tag_codec::read(&ByteArraySource::new(file)).expect("io")
}

fn assert_cover(file: &[u8], expected: &[u8], mime: &str) {
    let picture = read_cover(file, MAX_COVER_BYTES).expect("a cover");
    assert_eq!(expected, &picture.bytes[..]);
    assert_eq!(mime, picture.mime);
    // The same picture the snapshot describes, so a CRC check against it agrees.
    assert_eq!(
        Some(Crc32::of(expected)),
        read(file).and_then(|s| s.cover).map(|c| c.crc32)
    );
}

#[test]
fn id3_takes_the_front_cover_apic_over_an_other_picture() {
    let file = cat(&[
        &build(
            3,
            &[
                apic(4, &other(), "image/png"),
                apic(3, &front(), "image/jpeg"),
            ],
            0,
        ),
        &mp3_payload(),
    ]);
    assert_cover(&file, &front(), "image/jpeg");
}

#[test]
fn id3_names_the_image_by_its_bytes_when_the_frame_misnames_it() {
    let file = cat(&[
        &build(4, &[apic(3, &other(), "image/jpg")], 0),
        &mp3_payload(),
    ]);
    assert_cover(&file, &other(), "image/png");
}

#[test]
fn flac_takes_the_front_cover_picture_block() {
    let file = flac::file(&[
        (flac::VORBIS_COMMENT, flac::comments(&[("TITLE", "t")])),
        (flac::PICTURE, flac::picture(4, &other())),
        (flac::PICTURE, flac::picture_mime(3, &front(), "image/jpeg")),
    ]);
    assert_cover(&file, &front(), "image/jpeg");
}

#[test]
fn opus_and_vorbis_take_the_metadata_block_picture() {
    let entries = vec![
        ("TITLE".to_string(), "t".to_string()),
        ogg::picture(3, &other()),
    ];
    for file in [ogg::opus(&entries), ogg::vorbis(&entries)] {
        assert_cover(&file, &other(), "image/png");
    }
}

#[test]
fn mp4_takes_the_first_covr_image() {
    let file = mp4::file(Some(&[
        mp4::text("\u{a9}nam", "t"),
        mp4::covers(&[(13, &front()), (14, &other())]),
    ]));
    assert_cover(&file, &front(), "image/jpeg");
}

#[test]
fn mp4_takes_the_first_readable_covr_box_over_a_stub_one() {
    // Payload under the eight-byte data header is a header with no value: the cover is the first
    // box read() shows, whether the stub is its own covr item or precedes the picture inside one.
    let stub = mp4::leaf("data", &[0; 4]);
    let files = [
        mp4::file(Some(&[
            mp4::text("\u{a9}nam", "t"),
            mp4::boxed("covr", std::slice::from_ref(&stub)),
            mp4::covers(&[(13, &front())]),
        ])),
        mp4::file(Some(&[
            mp4::text("\u{a9}nam", "t"),
            mp4::boxed("covr", &[stub.clone(), mp4::data(13, &front())]),
        ])),
    ];
    for file in files {
        assert_cover(&file, &front(), "image/jpeg");
    }
}

#[test]
fn mp4_with_only_a_stub_covr_box_has_no_cover() {
    let file = mp4::file(Some(&[
        mp4::text("\u{a9}nam", "t"),
        mp4::boxed("covr", &[mp4::leaf("data", &[0; 4])]),
    ]));
    assert!(read_cover(&file, MAX_COVER_BYTES).is_none());
    // read() agrees: neither path counts a box shorter than its own header as a picture.
    assert!(read(&file).expect("snapshot").cover.is_none());
}

#[test]
fn a_file_without_a_picture_has_no_cover() {
    let files = [
        cat(&[
            &build(3, &[TestFrame::new("TIT2", latin1_body("t"))], 0),
            &mp3_payload(),
        ]),
        flac::file(&[(flac::VORBIS_COMMENT, flac::comments(&[("TITLE", "t")]))]),
        ogg::opus(&pairs(&[("TITLE", "t")])),
        mp4::file(Some(&[mp4::text("\u{a9}nam", "t")])),
    ];
    for file in files {
        assert!(read_cover(&file, MAX_COVER_BYTES).is_none());
    }
}

#[test]
fn mp4_first_covr_over_the_limit_is_the_same_picture_read_describes() {
    // The first covr is over the caller's ceiling: read_cover hands out no bytes there, while
    // read() still names that picture. Both readers agree on which picture is the cover.
    let cover = jpeg_with(300, 300, 256);
    let extra = png_with(40, 40, 16);
    let file = mp4::file(Some(&[
        mp4::text("\u{a9}nam", "t"),
        mp4::covers(&[(13, &cover), (14, &extra)]),
    ]));
    let snapshot = read(&file).expect("snapshot");
    let described = snapshot.cover.clone().expect("cover");
    assert_eq!(cover.len() as i32, described.size);
    assert_eq!(Crc32::of(&cover), described.crc32);
    // The smaller second covr is an extra picture, not a fallback for a cover over the ceiling.
    assert_eq!(1, snapshot.other_pictures);

    assert!(read_cover(&file, cover.len() as i32 - 1).is_none());
    // A limit that would fit only the extra picture buys no substitution either.
    assert!(read_cover(&file, extra.len() as i32).is_none());

    let picture = read_cover(&file, cover.len() as i32).expect("cover");
    assert_eq!(cover, picture.bytes);
    assert_eq!(described.mime, picture.mime);
    // The default ceiling is MAX_COVER_BYTES, above this picture: the plain call agrees as well.
    assert_eq!(
        cover,
        read_cover(&file, MAX_COVER_BYTES).expect("cover").bytes
    );
}

#[test]
fn a_picture_over_the_limit_is_not_read() {
    let file = flac::file(&[(flac::PICTURE, flac::picture_mime(3, &front(), "image/jpeg"))]);
    assert!(read_cover(&file, front().len() as i32 - 1).is_none());
    assert!(read_cover(&file, front().len() as i32).is_some());
}

#[test]
fn an_unknown_container_has_no_cover() {
    let wav = cat(&[b"RIFF", &[0; 4], b"WAVEfmt ", &[0; 100]]);
    assert!(read_cover(&wav, MAX_COVER_BYTES).is_none());
}
