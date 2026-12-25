// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! The library's tracks as SMART reads them. The fields every stored row's identity is made of
//! (the file, its length and revision for the sound vector; genre, artist, title and years for the
//! text vectors) come from exactly what the analysis process was given
//! ([`JobTrack::to_analysis`]), so a row the analysis wrote is a row SMART recognises.

use lj_app_analysis::protocol::JobTrack;
use lj_playback::model::TrackDescriptor as PlaybackTrack;
use lj_smart::TrackDescriptor;

/// The library's track `t` as SMART takes it (the phone's `TrackDescriptor` of a scanned file).
pub fn smart_descriptor(t: &lj_core::Track) -> TrackDescriptor {
    let analysed = JobTrack::from_track(t, false).to_analysis();
    TrackDescriptor {
        title: analysed.title.clone(),
        artist: analysed.artist.clone(),
        album: t.album.clone(),
        genre: analysed.genre.clone(),
        duration_ms: analysed.duration_ms,
        audio_uri: analysed.uri(),
        year: analysed.year,
        source_revision: analysed.source_revision.clone(),
        artists: analysed.artists.clone(),
        original_year: analysed.original_year,
        size_bytes: i64::try_from(t.file_size).ok(),
        file_name: t.path.file_name().map(|n| n.to_string_lossy().into_owned()),
        // Untagged "Track 01.mp3" of two folders are two songs by it (`placeholder_dedup_key`).
        folder_path: t.path.parent().map(|p| p.to_string_lossy().into_owned()),
        language: analysed.language.clone(),
        track_number: t.track_number.and_then(|n| i32::try_from(n).ok()),
        disc_number: t.disc_number.and_then(|n| i32::try_from(n).ok()),
        album_artist: t.album_artist.clone(),
        modified_at_ms: Some(t.mtime_ms),
        ..TrackDescriptor::new(analysed.id)
    }
}

/// The track's content key (`SaltedKey.contentKey`): "v1|" + volume + "|" + the path relative to
/// that volume's root (NFC, "/" separators) + "|" + size in bytes + "|" + duration in ms (0 if
/// unknown); without a file name the track's id takes the path's place. The impression log names
/// tracks by its [`content_hash`].
pub fn content_key(t: &TrackDescriptor) -> String {
    let name = t.file_name.as_deref().filter(|n| !n.trim().is_empty());
    let path = match name {
        Some(name) => {
            let folder = t
                .folder_path
                .as_deref()
                .map(|f| f.trim_matches('/'))
                .filter(|f| !f.is_empty());
            match folder {
                Some(folder) => format!("{folder}/{name}"),
                None => name.to_owned(),
            }
        }
        None => t.id.clone(),
    };
    let relative = lj_smart::text::unicode::normalize_unicode(
        &path.replace('\\', "/"),
        lj_smart::text::unicode::UnicodeForm::Nfc,
    );
    let size = t.size_bytes.filter(|s| *s >= 0).unwrap_or(0);
    let duration = t.duration_ms.filter(|d| *d > 0).unwrap_or(0);
    format!(
        "v1|{}|{relative}|{size}|{duration}",
        t.storage_volume.as_deref().unwrap_or("")
    )
}

/// `SaltedKey.contentHash`: the first 8 bytes of the SHA-256 of `key`'s UTF-8 bytes, as 16
/// lowercase hex digits.
pub fn content_hash(key: &str) -> String {
    let mut h = lj_smart::golden::sha256::Sha256::new();
    h.update(key.as_bytes());
    h.finish()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// A queue row SMART does not find in the library (a queue restored before the scan) as SMART
/// takes it: no revision, so its stored rows are not trusted and it plans from its tags.
pub fn descriptor_of_row(t: &PlaybackTrack) -> TrackDescriptor {
    TrackDescriptor {
        title: t.title.clone(),
        artist: t.artist.clone(),
        album: t.album.clone(),
        genre: t.genre.clone(),
        duration_ms: t.duration_ms,
        audio_uri: t.audio_uri.clone(),
        year: t.year,
        track_number: t.track_number,
        disc_number: t.disc_number,
        album_artist: t.album_artist.clone(),
        ..TrackDescriptor::new(t.id.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SaltedKeyTest.kt's keys, and SHA-256's own "abc" vector for the hash.
    #[test]
    fn content_keys_and_hashes_are_the_phones() {
        let t = TrackDescriptor {
            storage_volume: Some("external_primary".into()),
            folder_path: Some("Music".into()),
            file_name: Some("a.mp3".into()),
            size_bytes: Some(1234),
            duration_ms: Some(180_000),
            ..TrackDescriptor::new("42".to_string())
        };
        assert_eq!(
            content_key(&t),
            "v1|external_primary|Music/a.mp3|1234|180000"
        );
        assert_eq!(
            content_key(&TrackDescriptor::new("ipod-library://item/7".to_string())),
            "v1||ipod-library://item/7|0|0"
        );
        let decomposed = TrackDescriptor {
            folder_path: Some("/Muzica/".into()),
            file_name: Some("Cafe\u{301}.flac".into()),
            size_bytes: Some(9),
            duration_ms: Some(-5),
            ..TrackDescriptor::new("1".to_string())
        };
        assert_eq!(content_key(&decomposed), "v1||Muzica/Caf\u{e9}.flac|9|0");
        assert_eq!(content_hash("abc"), "ba7816bf8f01cfea");
    }
    use lj_analysis::identity::audio_vector_identity;
    use std::path::PathBuf;

    fn track() -> lj_core::Track {
        lj_core::Track {
            id: lj_core::TrackId("k1".into()),
            path: PathBuf::from("/music/A/b.flac"),
            title: "Song".into(),
            artists: vec!["One".into(), "Two".into()],
            credit: None,
            album: Some("Album".into()),
            album_artist: Some("One".into()),
            track_number: Some(3),
            disc_number: Some(1),
            year: Some(1999),
            original_year: None,
            genre: Some("Pop".into()),
            duration_ms: 201_000,
            file_size: 4_000_000,
            mtime_ms: 1_700_000_000_000,
            added_ms: 1_700_000_000_000,
        }
    }

    #[test]
    fn the_identities_are_those_the_analysis_stores_under() {
        let t = track();
        let d = smart_descriptor(&t);
        let a = JobTrack::from_track(&t, false).to_analysis();
        assert_eq!(
            audio_vector_identity(
                d.audio_uri.as_deref(),
                d.duration_ms,
                d.source_revision.as_deref()
            ),
            a.audio_vector_identity()
        );
        // Every input of the text string (`textString`) is the analysis' own.
        assert_eq!(
            (&d.genre, &d.artist, &d.title, d.year, d.original_year),
            (&a.genre, &a.artist, &a.title, a.year, a.original_year)
        );
        assert_eq!((&d.language, &d.artists), (&a.language, &a.artists));
        assert_eq!(d.artist.as_deref(), Some("One, Two"));
        assert_eq!(d.id, "k1");
        assert_eq!(d.album.as_deref(), Some("Album"));
    }

    #[test]
    fn untagged_files_of_one_name_in_two_folders_are_two_songs() {
        let key = |path: &str| {
            let t = smart_descriptor(&lj_core::Track {
                path: PathBuf::from(path),
                title: "Track 01".into(),
                artists: Vec::new(),
                album: None,
                album_artist: None,
                ..track()
            });
            let text = lj_smart::text::EngineText::new(None, true);
            let guess = lj_smart::text::AlbumGuess::new(&[]);
            text.placeholder_dedup_key(&t, Some(&[]), &guess)
        };
        let a = key("/music/A/Track 01.mp3");
        assert!(a.is_some());
        assert_ne!(a, key("/music/B/Track 01.mp3"));
    }

    #[test]
    fn a_row_outside_the_library_has_no_revision() {
        let row = PlaybackTrack::from(&track());
        let d = descriptor_of_row(&row);
        assert_eq!(d.source_revision, None);
        assert_eq!(d.title.as_deref(), Some("Song"));
    }
}
