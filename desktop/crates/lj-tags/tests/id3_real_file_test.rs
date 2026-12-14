// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: androidHostTest tags/Id3RealFileTest.kt
//
// Runs the tag writer against ACTUAL music files. The synthetic fixtures elsewhere prove the codec
// agrees with the author's reading of the spec; they cannot prove it agrees with what encoders in
// the wild actually emit. Point `ID3_REAL_FILES` at a directory of .mp3 files (not searched
// recursively); absent, this reports as skipped rather than failing, since real music cannot be
// committed to the repository.
//
// Differences in the port: only regular files are listed (Kotlin's filter would also pick a
// directory named `*.mp3` and then fail to read it); a refusal prints as Rust's `Debug` spells it
// (`Truncated`), or `null` when there is none, where Kotlin prints `TRUNCATED` / `null`.

#[path = "write_c_support/mod.rs"]
mod write_c;

use std::fs;
use std::path::PathBuf;

use lj_tags::id3_tags;
use lj_tags::id3v1;
use lj_tags::tag_model::TagEdits;

use write_c::{s, update};

fn files() -> Option<Vec<PathBuf>> {
    let dir = PathBuf::from(std::env::var("ID3_REAL_FILES").ok()?);
    if !dir.is_dir() {
        return None;
    }
    let mut out: Vec<PathBuf> = fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("mp3"))
        })
        .collect();
    out.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    (!out.is_empty()).then_some(out)
}

fn name_of(path: &std::path::Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

/// Kotlin's string template of a nullable `Id3Refusal`.
fn refusal_text(bytes: &[u8]) -> String {
    id3_tags::refusal_of(bytes).map_or_else(|| "null".to_string(), |r| format!("{r:?}"))
}

fn title(text: &str) -> TagEdits {
    TagEdits {
        title: s(text),
        ..TagEdits::default()
    }
}

#[test]
fn real_files_round_trip_without_losing_anything() {
    let Some(files) = files() else {
        println!("SKIP: set ID3_REAL_FILES to a directory of .mp3 files");
        return;
    };

    let mut failures: Vec<String> = Vec::new();
    for file in &files {
        let name = name_of(file);
        let original = fs::read(file).unwrap();
        let Some(before) = id3_tags::read(&original) else {
            // A refusal is a valid outcome, but we want to know which files hit it and why.
            println!("{name}: no readable tag ({})", refusal_text(&original));
            continue;
        };

        // 1. No-op edit must not disturb the frames that are already there.
        if let Some(untouched) = update(&original, &TagEdits::default()) {
            let after = id3_tags::read(&untouched);
            let before_ids: std::collections::BTreeSet<_> = before.frame_ids.iter().collect();
            let after_ids = after.as_ref().map(|a| {
                a.frame_ids
                    .iter()
                    .collect::<std::collections::BTreeSet<_>>()
            });
            if after_ids.as_ref() != Some(&before_ids) {
                failures.push(format!(
                    "{name}: no-op edit changed frames {:?} -> {:?}",
                    before.frame_ids,
                    after.map(|a| a.frame_ids)
                ));
            }
        }

        // 2. A real edit must land, and must not cost any other frame — album art above all.
        let Some(edited) = update(&original, &title("Проверка テスト")) else {
            failures.push(format!(
                "{name}: refused a plain title edit ({})",
                refusal_text(&original)
            ));
            continue;
        };
        let Some(after) = id3_tags::read(&edited) else {
            failures.push(format!("{name}: tag unreadable after edit"));
            continue;
        };
        if after.title.as_deref() != Some("Проверка テスト") {
            failures.push(format!("{name}: title did not survive: {:?}", after.title));
        }
        let lost: std::collections::BTreeSet<&String> = before
            .frame_ids
            .iter()
            .filter(|id| !after.frame_ids.contains(id))
            .collect();
        if !lost.is_empty() {
            failures.push(format!("{name}: LOST FRAMES {lost:?}"));
        }

        if before.artist.is_some() && after.artist != before.artist {
            failures.push(format!("{name}: artist changed by a title-only edit"));
        }

        // 3. The audio itself must be untouched. This is the one that matters most: a writer that
        //    corrupts the stream is worse than one that refuses. The ID3v1 trailer is deliberately
        //    not part of "the audio" — see id3v1 for why an edit drops it.
        let trailer = id3v1::trailer_length(&original);
        let audio_before = &original[before.total_length as usize..original.len() - trailer];
        let audio_after = &edited[after.total_length as usize..];
        if audio_before != audio_after {
            failures.push(format!("{name}: AUDIO STREAM ALTERED"));
        }
    }

    assert!(
        failures.is_empty(),
        "real-file failures:\n{}",
        failures.join("\n")
    );
    println!(
        "id3: {} real files round-tripped with frames and audio intact",
        files.len()
    );
}

#[test]
fn a_real_file_is_never_silently_truncated() {
    let Some(files) = files() else {
        return;
    };
    for file in &files {
        let original = fs::read(file).unwrap();
        let Some(edited) = update(&original, &title("x")) else {
            continue;
        };
        let Some(before) = id3_tags::read(&original) else {
            continue;
        };
        let Some(after) = id3_tags::read(&edited) else {
            continue;
        };
        assert_eq!(
            original.len() as i64
                - i64::from(before.total_length)
                - id3v1::trailer_length(&original) as i64,
            edited.len() as i64 - i64::from(after.total_length),
            "{}: audio length changed",
            name_of(file)
        );
    }
}

/// The ID3v1 trailer is the one thing an edit deliberately deletes, so it gets its own real-file
/// check: an edit must remove it, and a no-op must not — the no-op is what makes it safe to run
/// this writer over a library speculatively.
#[test]
fn the_id3v1_trailer_is_dropped_by_an_edit_and_left_alone_by_a_no_op() {
    let Some(files) = files() else {
        println!("SKIP: set ID3_REAL_FILES to a directory of .mp3 files");
        return;
    };

    let mut failures: Vec<String> = Vec::new();
    let mut with_trailer = 0;
    let mut mojibake = 0;
    for file in &files {
        let name = name_of(file);
        let original = fs::read(file).unwrap();
        let trailer = id3v1::trailer_length(&original);
        if trailer == 0 {
            continue;
        }
        with_trailer += 1;
        // How often the trailer is already a lie, which is the whole argument for removing it.
        let start = original.len() - trailer;
        let v1_title: String = original[start + 3..start + 33]
            .iter()
            .map(|&b| char::from(b))
            .collect();
        let v1_title = v1_title.trim_end_matches(['\u{0}', ' ']);
        if v1_title.contains('?') {
            mojibake += 1;
        }

        let Some(edited) = update(&original, &title("Проверка テスト")) else {
            // Refusing is a valid outcome; it is reported by the round-trip test above.
            continue;
        };
        if id3v1::trailer_length(&edited) != 0 {
            failures.push(format!("{name}: trailer survived an edit"));
        }
        if edited.len() as i64
            != original.len() as i64 - trailer as i64 + tag_growth(&original, &edited)
        {
            // Guards against dropping more (or less) than the trailer.
            failures.push(format!("{name}: unexpected size change"));
        }

        if let Some(untouched) = update(&original, &TagEdits::default()) {
            if untouched != original {
                failures.push(format!("{name}: a no-op edit was not byte-identical"));
            }
        }
    }

    assert!(
        failures.is_empty(),
        "id3v1 failures:\n{}",
        failures.join("\n")
    );
    println!(
        "id3v1: {with_trailer} of {} real files carried a trailer, {mojibake} already mojibake",
        files.len()
    );
}

/// How much the ID3v2 tag itself grew, so the size check isolates the trailer.
fn tag_growth(original: &[u8], edited: &[u8]) -> i64 {
    let before = id3_tags::read(original).map_or(0, |t| i64::from(t.total_length));
    let after = id3_tags::read(edited).map_or(0, |t| i64::from(t.total_length));
    after - before
}
