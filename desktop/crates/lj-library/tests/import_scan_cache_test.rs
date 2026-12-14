// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/ImportScanCacheTest.kt — the stored import scan comes back
// whole or not at all. Byte compatibility with the Kotlin encoder: tests/oracle_test.rs.

use lj_library::import_scan_cache::{decode, encode, ImportScanEntry, ImportedFileTags};

fn tagged() -> ImportScanEntry {
    ImportScanEntry {
        relative_path: "Альбом/01 Пісня «one»\n.mp3".to_string(),
        size_bytes: 7_654_321,
        modified_at_ms: 1_763_000_000_123,
        added_at_ms: Some(1_700_000_000_000),
        tags: ImportedFileTags {
            title: Some("Пісня\tone".to_string()),
            artist: Some("Artist feat. Other".to_string()),
            album: Some(String::new()),
            genre: Some("Rock; Pop".to_string()),
            duration_ms: Some(215_000),
            year: Some(1999),
            track_number: Some(1),
            disc_number: Some(2),
            album_artist: Some("Various Artists".to_string()),
            cover_file: Some("artwork-cbf29ce484222325-1024.img".to_string()),
        },
    }
}

fn bare() -> ImportScanEntry {
    ImportScanEntry {
        relative_path: "untitled.wav".to_string(),
        size_bytes: 44,
        modified_at_ms: 0,
        added_at_ms: None,
        tags: ImportedFileTags::default(),
    }
}

pub fn entries() -> Vec<ImportScanEntry> {
    vec![
        tagged(),
        bare(),
        ImportScanEntry {
            relative_path: "b.mp3".to_string(),
            size_bytes: i64::MAX,
            ..tagged()
        },
    ]
}

#[test]
fn every_field_comes_back_as_it_was_stored() {
    let decoded = decode("42", &encode("42", &entries())).expect("decoded");
    assert_eq!(entries(), decoded);
    assert_eq!(Some(""), decoded[0].tags.album.as_deref());
    assert_eq!(None, decoded[1].tags.album);
}

#[test]
fn an_empty_scan_is_a_whole_file_too() {
    assert_eq!(Some(Vec::new()), decode("42", &encode("42", &[])));
}

#[test]
fn a_file_cut_anywhere_is_ignored_whole() {
    let bytes = encode("42", &entries());
    for length in 0..bytes.len() {
        assert_eq!(
            None,
            decode("42", &bytes[..length]),
            "cut to {length} of {} bytes",
            bytes.len()
        );
    }
}

#[test]
fn a_file_of_another_build_is_ignored() {
    let bytes = encode("42", &entries());
    assert_eq!(None, decode("43", &bytes));
    assert_eq!(None, decode("", &bytes));
}

#[test]
fn a_damaged_byte_anywhere_is_ignored_whole() {
    let bytes = encode("42", &entries());
    for index in 0..bytes.len() {
        let mut damaged = bytes.clone();
        damaged[index] ^= 0x40;
        assert_eq!(
            None,
            decode("42", &damaged),
            "byte {index} of {}",
            bytes.len()
        );
    }
}

#[test]
fn bytes_that_are_not_a_cache_are_ignored() {
    assert_eq!(None, decode("42", &[]));
    assert_eq!(None, decode("42", &[0; 3]));
    assert_eq!(None, decode("42", &[0; 4]));
    assert_eq!(None, decode("42", &[0; 64]));
    assert_eq!(None, decode("42", b"hidden_tracks"));
    let bytes = encode("42", &entries());
    let doubled: Vec<u8> = bytes.iter().chain(&bytes).copied().collect();
    assert_eq!(None, decode("42", &doubled));
}
