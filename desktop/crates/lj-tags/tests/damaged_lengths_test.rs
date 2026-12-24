// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! A tag edit of a file one of whose lengths is damaged: it is refused, or it leaves the sound
//! whole. The sound is known from how each file is made here, never from what the codecs say.

#[path = "id3b_support/mod.rs"]
mod id3;
#[path = "mp4_support/mod.rs"]
mod mp4;
#[path = "xiph_support/mod.rs"]
mod xiph;

use lj_tags::tag_codec::Codec;
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::{TagEdits, TagRefusal};
use lj_tags::tag_verification;
use lj_tags::write_plan::{self, WritePlan};
use xiph::flac::{self, APPLICATION, PADDING, PICTURE, VORBIS_COMMENT};

/// One edit that fits where the tags are and one that needs the file laid out anew.
fn edits() -> [TagEdits; 2] {
    [
        TagEdits {
            title: Some("New".into()),
            ..TagEdits::default()
        },
        TagEdits {
            lyrics: Some("la la la\n".repeat(700)),
            ..TagEdits::default()
        },
    ]
}

fn title() -> TagEdits {
    edits()[0].clone()
}

/// The file after the edit, `None` when it is refused. What is written also passes the check a
/// save makes of it.
fn edited(codec: Codec, file: &[u8], edits: &TagEdits) -> Option<Vec<u8>> {
    let source = Bytes(file);
    let plan = codec.plan_from(&source, edits);
    if matches!(plan, WritePlan::Refused(_)) {
        return None;
    }
    let out = write_plan::apply_in_memory(file, &plan).ok()??;
    tag_verification::verify(codec, &source, &Bytes(&out), edits)
        .is_empty()
        .then_some(out)
}

fn holds(file: &[u8], sound: &[u8]) -> bool {
    mp4::find(file, sound).is_some()
}

/// Every edit of `file` is refused or keeps each piece of `sound`; how many were written.
fn assert_sound_kept(name: &str, codec: Codec, file: &[u8], sound: &[Vec<u8>]) -> usize {
    let mut written = 0;
    for (i, e) in edits().iter().enumerate() {
        if let Some(out) = edited(codec, file, e) {
            written += 1;
            for (k, piece) in sound.iter().enumerate() {
                assert!(holds(&out, piece), "{name}, edit {i}: sound {k} is damaged");
            }
        }
    }
    written
}

// ---- FLAC ----

const FRAMES: usize = 6;

/// Frames of a stream: a header with its checksum, then bytes that are never two of a sync code.
fn frames() -> Vec<Vec<u8>> {
    (0..FRAMES)
        .map(|n| {
            let mut frame = flac::frame_header(n as u8);
            frame.extend((0..120).map(|i| ((i * 7 + n * 31) % 250) as u8 | 1));
            frame
        })
        .collect()
}

fn flac_with(blocks: &[(u8, Vec<u8>)], sound: &[u8]) -> Vec<u8> {
    let mut file = flac::file(blocks);
    file.truncate(flac::audio_start(&file));
    file.extend_from_slice(sound);
    file
}

fn put24(file: &mut [u8], at: usize, value: usize) {
    file[at..at + 3].copy_from_slice(&(value as u32).to_be_bytes()[1..]);
}

fn comments() -> (u8, Vec<u8>) {
    (VORBIS_COMMENT, flac::comments(&[("TITLE", "Old")]))
}

#[test]
fn a_padding_length_that_runs_into_the_sound_is_not_written_over() {
    let sound = frames();
    let file = flac_with(&[comments(), (PADDING, vec![0; 100])], &sound.concat());
    let start = file.len() - sound.concat().len();
    let length_at = start - 100 - 3;
    // Into the first frame, and to the very beginning of the third.
    for swallowed in [50, sound[0].len() + sound[1].len()] {
        let mut damaged = file.clone();
        put24(&mut damaged, length_at, 100 + swallowed);
        assert_eq!(
            Some(TagRefusal::FlacMalformedMetadata),
            Codec::Flac.read_from(&Bytes(&damaged)).refusal
        );
        if let Some(out) = edited(Codec::Flac, &damaged, &title()) {
            assert!(
                out.ends_with(&sound.concat()),
                "{swallowed} bytes of sound were written over"
            );
            panic!("a file whose sound cannot be found was edited");
        }
    }
}

#[test]
fn a_padding_length_that_stops_short_of_the_sound_is_refused() {
    let file = flac_with(&[comments(), (PADDING, vec![0; 100])], &frames().concat());
    let start = file.len() - frames().concat().len();
    let mut damaged = file.clone();
    put24(&mut damaged, start - 100 - 3, 40);
    assert_eq!(None, edited(Codec::Flac, &damaged, &title()));
}

#[test]
fn a_flac_whose_sound_is_not_found_still_shows_its_tags() {
    let mut file = flac_with(&[comments(), (PADDING, vec![0; 100])], &frames().concat());
    let start = file.len() - frames().concat().len();
    put24(&mut file, start - 100 - 3, 150);
    let snapshot = Codec::Flac.read_from(&Bytes(&file));
    assert_eq!(Some("Old".to_string()), snapshot.title);
    assert!(!snapshot.editable());
    let facts = lj_tags::read_facts(&lj_tags::ByteArraySource::new(&file)).unwrap();
    assert!(facts.album_known);
}

#[test]
fn no_flac_block_length_lets_an_edit_reach_the_sound() {
    let sound = frames();
    let layouts = [
        vec![comments(), (PADDING, vec![0; 90])],
        vec![(PADDING, vec![0; 90]), comments()],
        vec![
            comments(),
            (PICTURE, flac::picture(3, &[7; 60])),
            (APPLICATION, vec![5; 20]),
        ],
    ];
    for (k, blocks) in layouts.iter().enumerate() {
        let file = flac_with(blocks, &sound.concat());
        let healthy = assert_sound_kept("healthy", Codec::Flac, &file, &sound);
        assert_eq!(2, healthy, "a healthy file is edited");
        let mut at = 4 + 4 + 34;
        for (_, body) in blocks {
            for length in 0..=file.len() - at {
                let mut damaged = file.clone();
                put24(&mut damaged, at + 1, length);
                let name = format!("layout {k}, block at {at}, length {length}");
                assert_sound_kept(&name, Codec::Flac, &damaged, &sound);
            }
            at += 4 + body.len();
        }
    }
}

#[test]
fn healthy_flac_files_of_every_kind_are_edited() {
    let blocks = [comments(), (PADDING, vec![0; 100])];
    let sound = frames().concat();
    // Variable block size: a sample number of seven bytes, a block size and a rate written out.
    let mut variable = vec![
        0xFF, 0xF9, 0x7D, 0x18, 0xFE, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86,
    ];
    variable.extend([0x0F, 0xFF, 0xAC, 0x44]);
    variable.push(flac::crc8(&variable));
    variable.extend([1; 300]);
    let kinds = [
        ("plain", sound.clone()),
        ("variable block size", variable),
        ("no sound at all", Vec::new()),
        (
            "ID3v1 at the end",
            [&sound[..], &id3::v1_trailer()].concat(),
        ),
        ("APE tag at the end", [&sound[..], &ape_tag()].concat()),
    ];
    for (name, sound) in kinds {
        let file = flac_with(&blocks, &sound);
        for e in &edits() {
            let out = edited(Codec::Flac, &file, e);
            let out = out.unwrap_or_else(|| panic!("{name}: refused"));
            assert!(out.ends_with(&sound), "{name}: the sound is damaged");
        }
    }
    // Decoders skip bytes that are no frame, but nothing tells them from a damaged length.
    let junk = [&[9u8; 30][..], &sound].concat();
    assert_eq!(
        None,
        edited(Codec::Flac, &flac_with(&blocks, &junk), &title())
    );
}

/// An APEv2 tag of one item, with its header and footer.
fn ape_tag() -> Vec<u8> {
    let item = [&5u32.to_le_bytes()[..], &[0; 4], b"Title\0Words"].concat();
    let block = |flags: u32| {
        [
            &b"APETAGEX"[..],
            &2000u32.to_le_bytes(),
            &(item.len() as u32 + 32).to_le_bytes(),
            &1u32.to_le_bytes(),
            &flags.to_le_bytes(),
            &[0; 8],
        ]
        .concat()
    };
    [block(0xA000_0000), item.clone(), block(0x8000_0000)].concat()
}

// ---- ID3 ----

#[test]
fn no_id3_length_lets_an_edit_reach_the_sound() {
    let sound = id3::mp3_payload_of(400);
    let ends: [Vec<u8>; 3] = [Vec::new(), id3::v1_trailer(), ape_tag()];
    for (major, padding, footer) in [(3, 0, false), (3, 70, false), (4, 70, false), (4, 0, true)] {
        let tag = id3::build_full(
            major,
            &[
                id3::TestFrame::new("TIT2", id3::latin1_body("Old")),
                id3::art_frame(60),
            ],
            padding,
            0,
            id3::FrameSizes::PerSpec,
            None,
            footer,
            None,
        );
        for end in &ends {
            let file = [&tag[..], &sound, end].concat();
            let kept = [sound.clone()];
            if !footer {
                let healthy = assert_sound_kept("healthy", Codec::Id3, &file, &kept);
                assert_eq!(2, healthy, "a healthy file is edited");
            }
            // The tag's own size, then each frame's.
            for at in [6, 10 + 4, 10 + 10 + 4 + 4] {
                for size in 0..=file.len() as i32 {
                    let mut damaged = file.clone();
                    let coded = if major == 4 || at == 6 {
                        id3::syncsafe(size)
                    } else {
                        id3::plain(size)
                    };
                    damaged[at..at + 4].copy_from_slice(&coded);
                    let name = format!("ID3v2.{major}, size at {at} = {size}");
                    assert_sound_kept(&name, Codec::Id3, &damaged, &kept);
                }
            }
            // Unsynchronisation, an extended header, a footer: flags that are not true.
            for flags in 0..=255 {
                let mut damaged = file.clone();
                damaged[5] = flags;
                assert_sound_kept("ID3 flags", Codec::Id3, &damaged, &kept);
            }
        }
        // A second tag behind the first is not sound to move, nor to lose.
        let twice = [&tag[..], &tag, &sound].concat();
        let kept = [[&tag[..], &sound].concat()];
        assert_sound_kept("two ID3 tags", Codec::Id3, &twice, &kept);
    }
}

// ---- MP4 ----

/// Where the box `kind` begins in a file made here.
fn box_at(file: &[u8], kind: &[u8; 4]) -> usize {
    mp4::find(file, kind).unwrap() - 4
}

/// The sound is whole, and the first entry of the chunk table still points at it.
fn assert_mp4_kept(name: &str, file: &[u8]) -> usize {
    let mut written = 0;
    for (i, e) in edits().iter().enumerate() {
        let Some(out) = edited(Codec::Mp4, file, e) else {
            continue;
        };
        written += 1;
        let sound = mp4::find(&out, &mp4::samples());
        let sound = sound.unwrap_or_else(|| panic!("{name}, edit {i}: the sound is damaged"));
        let table = box_at(&out, b"stco") + 16;
        let first = u32::from_be_bytes(out[table..table + 4].try_into().unwrap());
        assert_eq!(sound, first as usize, "{name}, edit {i}: the sound is lost");
    }
    written
}

#[test]
fn no_mp4_box_length_lets_an_edit_reach_the_sound() {
    let items = [mp4::text(b"\xA9nam", "Old")];
    for (moov_first, free_after_moov) in [(true, 0), (true, 64), (false, 0), (false, 64)] {
        let options = mp4::Opts {
            moov_first,
            free_after_moov,
            free_after_ilst: 40,
            ..mp4::Opts::default()
        };
        let file = mp4::file(Some(&items), &options);
        assert_eq!(2, assert_mp4_kept("healthy", &file));
        let mut boxes: Vec<(String, usize)> = [
            b"ftyp", b"moov", b"trak", b"stbl", b"stco", b"udta", b"meta", b"ilst", b"free",
            b"mdat",
        ]
        .iter()
        .map(|kind| (String::from_utf8_lossy(*kind).into(), box_at(&file, kind)))
        .collect();
        if free_after_moov > 0 {
            let moov = box_at(&file, b"moov");
            let size = u32::from_be_bytes(file[moov..moov + 4].try_into().unwrap());
            boxes.push(("free after moov".into(), moov + size as usize));
        }
        for (name, at) in boxes {
            // 0 is "to the end of the file" and 1 "the length is in 64 bits".
            for size in 0..=file.len() - at {
                let mut damaged = file.clone();
                mp4::put_be32(&mut damaged, at, size as i64);
                let name = format!("moov first {moov_first}, {name} = {size}");
                assert_mp4_kept(&name, &damaged);
            }
        }
    }
}

#[test]
fn a_free_box_over_the_sound_of_an_mp4_is_not_written_over() {
    let options = mp4::Opts {
        free_after_moov: 64,
        ..mp4::Opts::default()
    };
    let file = mp4::file(Some(&[mp4::text(b"\xA9nam", "Old")]), &options);
    let free = box_at(&file, b"free");
    for size in [0, (file.len() - free) as i64] {
        let mut damaged = file.clone();
        mp4::put_be32(&mut damaged, free, size);
        // What fits inside moov is written there; what needs the room behind it is refused.
        assert_eq!(1, assert_mp4_kept("free over mdat", &damaged));
    }
}

#[test]
fn an_mp4_with_a_long_or_open_mdat_keeps_its_sound() {
    let sound = mp4::samples();
    let items = [mp4::text(b"\xA9nam", "Old")];
    let options = mp4::Opts::default();
    let long = |size: i64| [&mp4::be32(1)[..], b"mdat", &mp4::be64(size)].concat();
    let true_size = sound.len() as i64 + 16;
    let heads = [
        ("open", [&mp4::be32(0)[..], b"mdat"].concat(), true),
        ("64 bits", long(true_size), true),
        ("64 bits, too long", long(true_size + 1), false),
        ("64 bits, too short", long(true_size - 1000), false),
        ("64 bits, negative", long(-1), false),
    ];
    for (name, head, healthy) in heads {
        let front = |at: i64| {
            [
                mp4::ftyp(),
                mp4::moov(&[at, at + 1000], Some(&items), &options),
            ]
            .concat()
        };
        let at = (front(0).len() + head.len()) as i64;
        let file = [front(at), head, sound.clone()].concat();
        let written = assert_mp4_kept(name, &file);
        assert_eq!(if healthy { 2 } else { 0 }, written, "{name}");
    }
}

// ---- Ogg ----

#[test]
fn no_ogg_page_field_lets_an_edit_reach_the_sound() {
    let sound: Vec<Vec<u8>> = (0..5)
        .map(|i| (0..200).map(|j| (j + i) as u8).collect())
        .collect();
    let files = [
        xiph::ogg_fixtures::opus(&[("TITLE", "Old")], 100),
        xiph::ogg_fixtures::vorbis(&[("TITLE", "Old")], 100),
    ];
    for (k, file) in files.iter().enumerate() {
        assert_eq!(2, assert_sound_kept("healthy", Codec::Ogg, file, &sound));
        let mut page = 0;
        while page < file.len() {
            let segments = usize::from(file[page + 26]);
            let body: usize = file[page + 27..page + 27 + segments]
                .iter()
                .map(|&n| usize::from(n))
                .sum();
            // Granule, serial, sequence, checksum, segment count and the segments' lengths.
            for at in page + 4..page + 27 + segments {
                let flips = (0..8).map(|bit| file[at] ^ (1 << bit));
                for value in flips.chain([0, 1, 254, 255]) {
                    let mut damaged = file.clone();
                    damaged[at] = value;
                    let name = format!("stream {k}, byte {at} = {value}");
                    assert_sound_kept(&name, Codec::Ogg, &damaged, &sound);
                }
            }
            page += 27 + segments + body;
        }
    }
}
