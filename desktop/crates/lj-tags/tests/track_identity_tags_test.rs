// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TrackIdentityTagsTest.kt

#[path = "facts_support/mod.rs"]
mod support;

use std::io;

use lj_tags::tag_codec::HEAD_BYTES;
use lj_tags::track_identity_tags::{read_track_identity_tags, TrackIdentityTags};
use lj_tags::{ByteArraySource, RandomAccessSource};
use support::{build_id3, flac, latin1_body, mp3_payload, mp4, ogg, TestFrame};

const RELEASE: &str = "7058f71b-a82e-32b4-99fd-15a408ecb732";
const RECORDING: &str = "b1a9c0e9-d987-4042-ae91-78d6a3267d69";
const COMMENTS: [(&str, &str); 2] = [
    ("MUSICBRAINZ_RELEASETRACKID", RELEASE),
    ("MUSICBRAINZ_TRACKID", RECORDING),
];

fn expected() -> TrackIdentityTags {
    TrackIdentityTags {
        release_track: Some(RELEASE.to_string()),
        recording: Some(RECORDING.to_string()),
    }
}

fn pairs(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn read(bytes: &[u8]) -> Option<TrackIdentityTags> {
    read_track_identity_tags(&ByteArraySource::new(bytes)).expect("no I/O error")
}

#[test]
fn reads_mp3_id3v23_and_v24_including_the_ufid_namespace() {
    for major in [3u8, 4] {
        let file = [
            build_id3(
                major,
                &[
                    TestFrame::new(
                        "TXXX",
                        latin1_body(&format!("MusicBrainz Release Track Id\u{0}{RELEASE}")),
                    ),
                    TestFrame::new(
                        "UFID",
                        format!("http://musicbrainz.org\u{0}{RECORDING}").into_bytes(),
                    ),
                    TestFrame::new("UFID", b"unrelated-owner\0not-an-mbid".to_vec()),
                ],
            ),
            mp3_payload(),
        ]
        .concat();
        assert_eq!(Some(expected()), read(&file));
    }
}

#[test]
fn reads_flac_vorbis_and_opus_using_the_same_identity_rules() {
    let files = [
        flac::file(&[(flac::VORBIS_COMMENT, flac::comments(&COMMENTS))]),
        ogg::vorbis(&COMMENTS),
        ogg::opus(&COMMENTS),
    ];
    for file in files {
        assert_eq!(Some(expected()), read(&file));
    }
}

/// Fails the test on any read outside the bounded header probe and the metadata.
struct Guarded<'a> {
    inner: ByteArraySource<'a>,
    audio_start: u64,
    audio_size: u64,
}

impl RandomAccessSource for Guarded<'_> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let count = buf.len() as u64;
        assert!(
            (offset == 0 && count <= HEAD_BYTES as u64)
                || offset + count <= self.audio_start
                || offset >= self.audio_start + self.audio_size
        );
        self.inner.read_at(offset, buf)
    }
}

#[test]
fn reads_m4a_before_or_after_audio_with_only_a_bounded_header_probe() {
    for moov_first in [true, false] {
        let items = [
            mp4::freeform("MusicBrainz Release Track Id", &[RELEASE]),
            mp4::freeform("MusicBrainz Track Id", &[RECORDING]),
        ];
        let file = mp4::file(Some(&items), moov_first);
        let guarded = Guarded {
            inner: ByteArraySource::new(&file),
            audio_start: mp4::chunk_offsets(&file)[0],
            audio_size: mp4::samples().len() as u64,
        };
        assert_eq!(
            Some(expected()),
            read_track_identity_tags(&guarded).expect("no I/O error")
        );
    }
}

#[test]
fn rejects_conflicting_and_malformed_ids_but_accepts_uuid_versions_and_case() {
    let upper = format!(" {} ", RELEASE.to_uppercase());
    assert_eq!(
        expected(),
        TrackIdentityTags::from(&pairs(&[
            ("MusicBrainz Release Track Id", &upper),
            ("musicbrainz_releasetrackid", RELEASE),
            ("MUSICBRAINZ_TRACKID", RECORDING),
        ])),
    );
    let joined = format!("{RELEASE};{RECORDING}");
    for bad in [
        "",
        "not-a-uuid",
        &joined,
        "00000000-0000-0000-0000-000000000000",
    ] {
        assert_eq!(
            None,
            TrackIdentityTags::from(&pairs(&[("MUSICBRAINZ_RELEASETRACKID", bad)])).release_track
        );
    }
    let mut conflicting = pairs(&COMMENTS);
    conflicting.push(("MUSICBRAINZ_TRACKID".to_string(), RELEASE.to_string()));
    assert_eq!(
        TrackIdentityTags::default(),
        TrackIdentityTags::from(&conflicting)
    );
    let mut conflicting = pairs(&COMMENTS);
    conflicting.push((
        "MUSICBRAINZ_RELEASETRACKID".to_string(),
        RECORDING.to_string(),
    ));
    assert_eq!(
        TrackIdentityTags::default(),
        TrackIdentityTags::from(&conflicting)
    );
}

#[test]
fn recording_is_not_a_release_and_unrelated_ids_are_not_substituted() {
    let facts = TrackIdentityTags::from(&pairs(&[
        ("MUSICBRAINZ_TRACKID", RECORDING),
        ("ACOUSTID_ID", RELEASE),
        ("ISRC", "GBCEE7500015"),
    ]));
    assert_eq!(None, facts.release_track);
    assert_eq!(Some(RECORDING.to_string()), facts.recording);
}

#[test]
fn files_without_identity_tags_are_readable_empty_evidence() {
    let files = [
        mp3_payload(),
        flac::file(&[]),
        ogg::opus(&[]),
        ogg::vorbis(&[]),
        mp4::file(Some(&[]), true),
    ];
    for file in files {
        assert_eq!(Some(TrackIdentityTags::default()), read(&file));
    }
}

#[test]
fn truncated_comments_and_bad_ogg_crc_never_supply_identity_evidence() {
    let mut partial = flac::comments(&COMMENTS);
    partial.push(1);
    assert_eq!(None, read(&flac::file(&[(flac::VORBIS_COMMENT, partial)])));
    let mut ogg = ogg::opus(&COMMENTS);
    ogg[22] ^= 1;
    assert_eq!(None, read(&ogg));
}

/// A 300 MB file whose every read gives the start of a huge ID3 declaration.
struct HugeDeclaration {
    header: Vec<u8>,
}

impl RandomAccessSource for HugeDeclaration {
    fn len(&self) -> u64 {
        300_000_000
    }

    fn read_at(&self, _offset: u64, buf: &mut [u8]) -> io::Result<()> {
        assert!(
            buf.len() <= HEAD_BYTES as usize,
            "unbounded metadata allocation: {}",
            buf.len()
        );
        for (i, b) in buf.iter_mut().enumerate() {
            *b = self.header.get(i).copied().unwrap_or(0);
        }
        Ok(())
    }
}

#[test]
fn huge_cover_is_skipped_and_huge_id3_declaration_does_not_allocate_its_body() {
    let covered = flac::file(&[
        (flac::PICTURE, vec![0u8; 9 * 1024 * 1024]),
        (flac::VORBIS_COMMENT, flac::comments(&COMMENTS)),
    ]);
    assert_eq!(Some(expected()), read(&covered));
    let mut header = b"ID3".to_vec();
    header.extend_from_slice(&[3, 0, 0, 127, 127, 127, 127]);
    let source = HugeDeclaration { header };
    assert_eq!(
        None,
        read_track_identity_tags(&source).expect("no I/O error")
    );
}
