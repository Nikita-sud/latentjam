// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Not a Kotlin port: reads the files tests/make-fixtures.sh makes with ffmpeg. Ignored: run with
// LJ_TAG_FIXTURES set and `-- --ignored`.

use std::path::PathBuf;

use lj_tags::{FileSource, MAX_COVER_BYTES};

fn fixture(name: &str) -> FileSource {
    let dir = std::env::var_os("LJ_TAG_FIXTURES").expect("LJ_TAG_FIXTURES is not set");
    FileSource::open(&PathBuf::from(dir).join(name)).expect(name)
}

const ALL: [&str; 7] = [
    "id3v23.mp3",
    "id3v24.mp3",
    "tagged.flac",
    "tagged.ogg",
    "tagged.opus",
    "aac.m4a",
    "alac.m4a",
];

fn words(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

#[test]
#[ignore = "needs LJ_TAG_FIXTURES, files made by tests/make-fixtures.sh"]
fn facts_match_what_ffmpeg_wrote() {
    for name in ALL {
        let source = fixture(name);
        let facts = lj_tags::read_facts(&source).expect(name);
        assert_eq!(facts.album.as_deref(), Some("血液型"), "{name}");
        assert!(facts.album_known, "{name}");
        if name.ends_with(".m4a") {
            // The facts reader has no MP4 path: only the album and the length come from it.
            assert_eq!(facts.duration_ms, Some(2000), "{name}");
            assert!(
                facts.genres.is_empty() && facts.artists.is_empty(),
                "{name}"
            );
            continue;
        }
        assert_eq!(facts.genres, words(&["Rock", "Post-punk"]), "{name}");
        assert_eq!(facts.artists, words(&["Kino", "Виктор Цой"]), "{name}");
        assert_eq!(facts.year, Some(1988), "{name}");
        assert_eq!(facts.original_year, Some(1987), "{name}");
        assert_eq!(facts.language.as_deref(), Some("rus"), "{name}");
        assert_eq!(facts.album_artist.as_deref(), Some("Кино"), "{name}");
        assert_eq!(facts.duration_ms, None, "{name}");
    }
}

#[test]
#[ignore = "needs LJ_TAG_FIXTURES, files made by tests/make-fixtures.sh"]
fn tags_covers_and_lyrics_match_what_ffmpeg_wrote() {
    for name in ALL {
        let source = fixture(name);
        let tags = lj_tags::read_tags(&source).unwrap().expect(name);
        assert_eq!(tags.refusal, None, "{name}");
        assert_eq!(tags.title.as_deref(), Some("Группа крови"), "{name}");
        assert_eq!(tags.artist.as_deref(), Some("Kino"), "{name}");
        assert_eq!(tags.album.as_deref(), Some("血液型"), "{name}");
        assert_eq!(tags.album_artist.as_deref(), Some("Кино"), "{name}");
        assert_eq!(tags.genre.as_deref(), Some("Rock;Post-punk"), "{name}");
        // ffmpeg narrows the date to the year for ID3v2.3's TYER.
        let year = if name == "id3v23.mp3" {
            "1988"
        } else {
            "1988-01-05"
        };
        assert_eq!(tags.year.as_deref(), Some(year), "{name}");
        assert_eq!(
            (tags.track_number, tags.track_total),
            (Some(3), Some(12)),
            "{name}"
        );
        assert_eq!(
            (tags.disc_number, tags.disc_total),
            (Some(1), Some(2)),
            "{name}"
        );
        let mp4 = name.ends_with(".m4a");
        // ffmpeg writes no MP4 freeform items, so only the other files carry ARTISTS and the original date.
        let artists = if mp4 {
            vec![]
        } else {
            words(&["Kino", "Виктор Цой"])
        };
        assert_eq!(tags.artists, artists, "{name}");
        assert_eq!(tags.original_dates.len(), usize::from(!mp4), "{name}");

        let ogg = name.starts_with("tagged.o");
        let cover = lj_tags::read_cover(&source, MAX_COVER_BYTES).unwrap();
        if ogg {
            assert!(cover.is_none() && tags.cover.is_none(), "{name}");
        } else {
            let cover = cover.expect(name);
            assert_eq!(cover.mime, "image/png", "{name}");
            let info = tags.cover.expect(name);
            assert_eq!(
                (info.mime.as_str(), info.size as usize),
                ("image/png", cover.bytes.len()),
                "{name}"
            );
        }

        // ffmpeg stores MP3 lyrics as a TXXX frame, not USLT, so the reader finds none there.
        let lyrics = lj_tags::read_lyrics(&source).unwrap();
        if name.ends_with(".mp3") {
            assert!(lyrics.is_none(), "{name}");
        } else {
            let lyrics = lyrics.expect(name);
            assert!(lyrics.synced(), "{name}");
            assert_eq!(lyrics.text(), "Тёплое место\nНо улицы ждут", "{name}");
        }
    }
}
