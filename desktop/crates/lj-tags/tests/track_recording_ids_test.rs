// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: TrackRecordingIdsTest.kt

#[path = "facts_support/mod.rs"]
mod support;

use std::collections::BTreeSet;

use lj_tags::track_identity_tags::{
    read_track_recording_ids, track_recording_ids_of, TrackIdentityTags,
};
use lj_tags::{ByteArraySource, TrackRecordingIds};
use support::{build_id3, flac, latin1_body, mp3_payload, mp4, ogg, TestFrame};

const RECORDING: &str = "f1de9675-0170-46e5-a05c-d4e27640aec7";

fn expected() -> TrackRecordingIds {
    TrackRecordingIds {
        recording: Some(RECORDING.to_string()),
        isrcs: set(&["QMTH31100021"]),
    }
}

fn set(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn pairs(values: &[(&str, &str)]) -> Vec<(String, String)> {
    values
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn read(bytes: &[u8]) -> Option<TrackRecordingIds> {
    read_track_recording_ids(&ByteArraySource::new(bytes)).expect("no I/O error")
}

#[test]
fn reads_the_recording_id_and_isrc_from_every_container() {
    let comments = [("MUSICBRAINZ_TRACKID", RECORDING), ("ISRC", "QMTH31100021")];
    let items = [
        mp4::freeform("MusicBrainz Track Id", &[RECORDING]),
        mp4::freeform("ISRC", &["QMTH31100021"]),
    ];
    let files = [
        flac::file(&[(flac::VORBIS_COMMENT, flac::comments(&comments))]),
        ogg::vorbis(&comments),
        ogg::opus(&comments),
        mp4::file(Some(&items), true),
    ];
    for file in files {
        assert_eq!(Some(expected()), read(&file));
    }
}

#[test]
fn reads_the_isrc_from_the_id3_text_frame() {
    for major in [3u8, 4] {
        let file = [
            build_id3(
                major,
                &[
                    TestFrame::new(
                        "UFID",
                        format!("http://musicbrainz.org\u{0}{RECORDING}").into_bytes(),
                    ),
                    TestFrame::new("TSRC", latin1_body("QMTH31100021")),
                ],
            ),
            mp3_payload(),
        ]
        .concat();
        assert_eq!(Some(expected()), read(&file));
    }
}

#[test]
fn normalises_isrcs_keeps_every_separate_one_and_drops_garbage() {
    let ids = track_recording_ids_of(&pairs(&[
        ("isrc", " qm-th3-11-00021 "),
        ("ISRC", "USRC17607839; GBAYE0601498"),
        ("ISRC", "not an isrc"),
        ("ISRC", "QMTH311000"),
    ]));
    assert_eq!(
        set(&["QMTH31100021", "USRC17607839", "GBAYE0601498"]),
        ids.isrcs
    );
    assert_eq!(None, ids.recording);
}

#[test]
fn a_file_listing_too_many_isrcs_is_trusted_for_none() {
    let many: Vec<(String, String)> = (0..17)
        .map(|i| ("ISRC".to_string(), format!("QMTH311{i:05}")))
        .collect();
    assert!(track_recording_ids_of(&many).isrcs.is_empty());
    assert_eq!(16, track_recording_ids_of(&many[..16]).isrcs.len());
}

#[test]
fn a_malformed_release_id_does_not_erase_the_recording_id_here() {
    let upper = RECORDING.to_uppercase();
    let ids = track_recording_ids_of(&pairs(&[
        ("MUSICBRAINZ_RELEASETRACKID", "garbage"),
        ("MUSICBRAINZ_TRACKID", &upper),
    ]));
    assert_eq!(Some(RECORDING.to_string()), ids.recording);
    // Relocation stays as strict as before: the same comments give it nothing.
    assert_eq!(
        TrackIdentityTags::default(),
        TrackIdentityTags::from(&pairs(&[
            ("MUSICBRAINZ_RELEASETRACKID", "garbage"),
            ("MUSICBRAINZ_TRACKID", RECORDING),
        ])),
    );
}

#[test]
fn conflicting_recording_ids_in_one_file_are_unknown() {
    let ids = track_recording_ids_of(&pairs(&[
        ("MUSICBRAINZ_TRACKID", RECORDING),
        (
            "MUSICBRAINZ_TRACKID",
            "b1a9c0e9-d987-4042-ae91-78d6a3267d69",
        ),
    ]));
    assert_eq!(None, ids.recording);
}

#[test]
fn an_untagged_file_is_empty_and_truncated_metadata_is_unknown() {
    assert!(read(&flac::file(&[])).expect("ids").is_empty());
    let mut partial = flac::comments(&[("ISRC", "QMTH31100021")]);
    partial.push(1);
    assert_eq!(None, read(&flac::file(&[(flac::VORBIS_COMMENT, partial)])));
}
