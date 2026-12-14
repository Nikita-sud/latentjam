// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: androidHostTest tags/TagCodecRealFileTest.kt
//
// Every codec against ACTUAL music. Point `TAG_REAL_FILES` at a directory (searched recursively);
// absent, this reports as skipped. With `TAG_REAL_FILES_OUT` set, the full-edit result of every
// file is written there as `<index>.<ext>` next to `<index>.orig.<ext>` for the external checks.
//
// Differences in the port: enum names print as Rust's `Debug` spells them (`Mp3`,
// `UnsupportedFormat`) where Kotlin prints `MP3`, `UNSUPPORTED_FORMAT`; a sink I/O error from
// `apply_in_memory`, which Kotlin would throw, panics; failing verification lines print the check
// with `Debug`, as Kotlin prints the enum.

#[path = "write_c_support/mod.rs"]
mod write_c;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use lj_tags::id3_codec;
use lj_tags::id3_model::{Id3Parse, Id3Version};
use lj_tags::id3_tags;
use lj_tags::id3v1;
use lj_tags::ogg_pages;
use lj_tags::tag_codec::{self, Codec};
use lj_tags::tag_facts;
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::{CoverEdit, TagEdits, TagFormat, TagRefusal};
use lj_tags::tag_verification;
use lj_tags::write_plan::{self, StreamError, WritePlan};

/// A year no file in a real library is likely to carry already, so every matching original moves.
const YEAR_EDIT: &str = "1901";

const EXTENSIONS: [&str; 8] = ["mp3", "flac", "opus", "ogg", "oga", "m4a", "mp4", "aac"];

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_string()
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, out);
        } else if path.is_file() && EXTENSIONS.contains(&extension(&path).to_lowercase().as_str()) {
            out.push(path);
        }
    }
}

fn files() -> Option<Vec<PathBuf>> {
    let dir = PathBuf::from(std::env::var("TAG_REAL_FILES").ok()?);
    if !dir.is_dir() {
        return None;
    }
    let mut out = Vec::new();
    walk(&dir, &mut out);
    out.sort();
    (!out.is_empty()).then_some(out)
}

fn s(text: &str) -> Option<String> {
    Some(text.to_string())
}

fn full_edit() -> TagEdits {
    TagEdits {
        title: s("Проверка テスト"),
        artist: s("Первый; Second"),
        genre: s("Rock"),
        year: s("2001-05-03"),
        album_artist: s("Various Artists"),
        track_number: s("7"),
        track_total: s("12"),
        disc_number: s("1"),
        lyrics: s("Первая строка\nSecond line\n三行目"),
        cover: CoverEdit::Replace {
            bytes: write_c::jpeg_with(600, 600, 40_000),
            mime: write_c::JPEG.to_string(),
        },
        ..TagEdits::default()
    }
}

/// Kotlin's `plan::class.simpleName`.
fn plan_name(plan: &WritePlan) -> &'static str {
    match plan {
        WritePlan::NoChange => "NoChange",
        WritePlan::InPlacePatch(_) => "InPlacePatch",
        WritePlan::StreamingRewrite(_) => "StreamingRewrite",
        WritePlan::Refused(_) => "Refused",
    }
}

fn add(map: &mut BTreeMap<String, Vec<String>>, key: String, value: String) {
    map.entry(key).or_default().push(value);
}

fn count(map: &mut BTreeMap<String, usize>, key: String) {
    *map.entry(key).or_default() += 1;
}

#[derive(Default)]
struct Run {
    failures: Vec<String>,
    refusals: BTreeMap<String, Vec<String>>,
    paths: BTreeMap<String, usize>,
}

impl Run {
    fn check(
        &mut self,
        codec: Codec,
        name: &str,
        scenario: &str,
        input: &[u8],
        edits: &TagEdits,
    ) -> Option<Vec<u8>> {
        let input_source = Bytes(input);
        let start = codec.read_from(&input_source);
        let plan = codec.plan_from(&input_source, edits);
        count(
            &mut self.paths,
            format!("{:?}/{scenario}/{}", start.format, plan_name(&plan)),
        );
        if let WritePlan::Refused(reason) = &plan {
            add(
                &mut self.refusals,
                format!("{reason:?}"),
                format!("{name} [{scenario}]"),
            );
            return None;
        }
        let result = match write_plan::apply_in_memory(input, &plan) {
            Ok(result) => result.expect("a plan that is not Refused yields bytes"),
            Err(StreamError::Refused(reason)) => {
                add(
                    &mut self.refusals,
                    format!("{reason:?}"),
                    format!("{name} [{scenario}, mid-stream]"),
                );
                return None;
            }
            Err(StreamError::Io(e)) => panic!("{name} [{scenario}]: {e}"),
        };
        let result_source = Bytes(&result);
        for f in tag_verification::verify(codec, &input_source, &result_source, edits) {
            self.failures.push(format!(
                "{name} [{scenario}]: {:?}\n  {}",
                f.check, f.detail
            ));
        }
        if !matches!(codec.plan_from(&result_source, edits), WritePlan::NoChange) {
            self.failures.push(format!(
                "{name} [{scenario}]: repeating the same edit is not a no-op"
            ));
        }
        if start.format == TagFormat::Opus || start.format == TagFormat::Vorbis {
            let mut offset = 0i64;
            let mut next_sequence = -1i32;
            while offset < result.len() as i64 {
                let page = ogg_pages::read_at(&result_source, offset);
                let Some(page) = page.filter(|p| p.crc_valid) else {
                    self.failures
                        .push(format!("{name} [{scenario}]: broken Ogg page at {offset}"));
                    break;
                };
                if !page.is_beginning() && next_sequence >= 0 && page.sequence != next_sequence {
                    self.failures
                        .push(format!("{name} [{scenario}]: Ogg sequence gap at {offset}"));
                    break;
                }
                next_sequence = page.sequence.wrapping_add(1);
                offset += page.size();
            }
        }
        Some(result)
    }
}

#[test]
fn every_file_survives_every_scenario() {
    let Some(files) = files() else {
        println!("SKIP: set TAG_REAL_FILES to a directory of music files");
        return;
    };
    let out = std::env::var("TAG_REAL_FILES_OUT").ok().map(PathBuf::from);
    if let Some(out) = &out {
        fs::create_dir_all(out).unwrap();
    }
    let full = full_edit();
    let mut run = Run::default();
    // Reported, not failed: an Opus header with binary data to preserve can never gain padding.
    let mut second_not_in_place: Vec<String> = Vec::new();
    // Reported, not failed: saving every field exactly as it reads should write nothing.
    let mut restate_not_no_op: Vec<String> = Vec::new();
    // Where the first MPEG/ADTS frame sits after an ID3v2 tag: at its end, after zeros, or nowhere near.
    let mut after_tag: BTreeMap<String, usize> = BTreeMap::new();
    // Reported, not failed: the ID3v1 fields a real edit carries into the ID3v2 tag before dropping the trailer.
    let mut legacy: BTreeMap<String, usize> = BTreeMap::new();
    let mut migrated_files: Vec<String> = Vec::new();
    // Reported, not failed: files whose original-release date said the same year as the year, and
    // the year-only edit that moved it (OriginalDates).
    let mut original_with_dates = 0;
    let mut original_same_year = 0;
    let mut original_moved = 0;

    for (index, file) in files.iter().enumerate() {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let original = fs::read(file).unwrap();
        let source = Bytes(&original);
        let Some(codec) = tag_codec::for_source_inner(&source) else {
            add(
                &mut run.refusals,
                format!("{:?}", TagRefusal::UnsupportedFormat),
                name,
            );
            continue;
        };
        let before = codec.read_from(&source);
        if let Some(reason) = before.refusal {
            add(&mut run.refusals, format!("{reason:?}"), name);
            continue;
        }

        if codec == Codec::Id3 {
            count(&mut after_tag, audio_after_tag(&original));
            let migrated = migrated_frames(&original);
            for id in &migrated {
                count(&mut legacy, id.clone());
            }
            if !migrated.is_empty() {
                migrated_files.push(format!("{name}: {}", migrated.join(", ")));
            }
        }
        if !matches!(
            codec.plan_from(&source, &TagEdits::default()),
            WritePlan::NoChange
        ) {
            run.failures
                .push(format!("{name}: empty edit is not a no-op"));
        }
        if let Some(title) = &before.title {
            let edits = TagEdits {
                title: Some(title.clone()),
                ..TagEdits::default()
            };
            if !matches!(codec.plan_from(&source, &edits), WritePlan::NoChange) {
                run.failures
                    .push(format!("{name}: restating the title is not a no-op"));
            }
        }
        let restated = TagEdits {
            title: before.title.clone(),
            artist: before.artist.clone(),
            album: before.album.clone(),
            genre: before.genre.clone(),
            year: before.year.clone(),
            album_artist: before.album_artist.clone(),
            lyrics: before.lyrics.clone(),
            track_number: before.track_number.map(|v| v.to_string()),
            track_total: before.track_total.map(|v| v.to_string()),
            disc_number: before.disc_number.map(|v| v.to_string()),
            disc_total: before.disc_total.map(|v| v.to_string()),
            ..TagEdits::default()
        };
        if !matches!(codec.plan_from(&source, &restated), WritePlan::NoChange) {
            restate_not_no_op.push(format!("{name} ({:?})", before.format));
        }
        let edited = run.check(codec, &name, "full", &original, &full);
        run.check(
            codec,
            &name,
            "remove-cover",
            &original,
            &TagEdits {
                cover: CoverEdit::Remove,
                ..TagEdits::default()
            },
        );
        run.check(
            codec,
            &name,
            "clear-fields",
            &original,
            &TagEdits {
                album: s(""),
                genre: s(""),
                year: s(""),
                ..TagEdits::default()
            },
        );
        run.check(
            codec,
            &name,
            "totals-only",
            &original,
            &TagEdits {
                track_total: s("12"),
                disc_total: s("2"),
                ..TagEdits::default()
            },
        );
        if !before.original_dates.is_empty() {
            original_with_dates += 1;
        }
        let year = before.year.as_deref().and_then(tag_facts::parse_year);
        if year.is_some()
            && before
                .original_dates
                .iter()
                .any(|d| tag_facts::parse_year(&d.value) == year)
        {
            original_same_year += 1;
        }
        let year_edit = TagEdits {
            year: s(YEAR_EDIT),
            ..TagEdits::default()
        };
        if let Some(written) = run.check(codec, &name, "year", &original, &year_edit) {
            if codec.read_from(&Bytes(&written)).original_dates != before.original_dates {
                original_moved += 1;
            }
        }
        if let Some(edited) = edited {
            let second_edit = TagEdits {
                title: s("Second"),
                ..TagEdits::default()
            };
            let second = run.check(codec, &name, "second", &edited, &second_edit);
            if second.is_some()
                && !matches!(
                    codec.plan_from(&Bytes(&edited), &second_edit),
                    WritePlan::InPlacePatch(_)
                )
            {
                second_not_in_place.push(name.clone());
            }
            if let Some(out) = &out {
                let ext = extension(file);
                fs::write(out.join(format!("{index}.orig.{ext}")), &original).unwrap();
                fs::write(out.join(format!("{index}.{ext}")), &edited).unwrap();
            }
        }
    }

    println!("CORPUS: {} files", files.len());
    println!("  second edit not in place: {}", second_not_in_place.len());
    for n in second_not_in_place.iter().take(20) {
        println!("    {n}");
    }
    println!(
        "  restating every field is not a no-op: {}",
        restate_not_no_op.len()
    );
    for n in restate_not_no_op.iter().take(20) {
        println!("    {n}");
    }
    for (place, n) in &after_tag {
        println!("  ID3 audio after tag: {place}: {n}");
    }
    println!(
        "  original date present: {original_with_dates}, same year as the year: {original_same_year}, moved by year={YEAR_EDIT}: {original_moved}"
    );
    println!("  ID3v1 fields migrated: {} files", migrated_files.len());
    for (id, n) in &legacy {
        println!("    {id}: {n}");
    }
    for n in migrated_files.iter().take(20) {
        println!("    {n}");
    }
    for (path, n) in &run.paths {
        println!("  {path}: {n}");
    }
    for (reason, names) in &run.refusals {
        println!("  REFUSED {reason}: {}", names.len());
        for n in names.iter().take(20) {
            println!("    {n}");
        }
    }
    if !run.failures.is_empty() {
        panic!(
            "{} failures:\n{}",
            run.failures.len(),
            run.failures.join("\n")
        );
    }
}

/// The frames `id3v1::migrate` adds to the file's own ID3v2 frames (none when it has no usable trailer).
fn migrated_frames(file: &[u8]) -> Vec<String> {
    let Some(tag_length) = id3_tags::tag_length(file) else {
        return Vec::new();
    };
    let tag = match id3_codec::parse(file) {
        Id3Parse::Parsed(tag) => Some(tag),
        _ => None,
    };
    let frames = tag.as_ref().map(|t| t.frames.clone()).unwrap_or_default();
    let from = (tag_length.max(0) as usize)
        .max(file.len().saturating_sub(id3v1::MAX_TRAILER_SIZE))
        .min(file.len());
    let tail = &file[from..];
    let version = tag.as_ref().map_or(Id3Version::V2_3, |t| t.version);
    let Some(migrated) = id3v1::migrate(tail, version, &frames) else {
        return Vec::new();
    };
    migrated
        .into_iter()
        .skip(frames.len())
        .map(|f| f.id)
        .collect()
}

fn audio_after_tag(file: &[u8]) -> String {
    let Some(tag) = id3_tags::tag_length(file) else {
        return "unreadable tag".to_string();
    };
    if tag == 0 {
        return "untagged".to_string();
    }
    let tag = tag as usize;
    let Some(first) = (tag..file.len().min(tag + 4096)).find(|&i| file[i] != 0) else {
        return "only zeros within 4 KiB".to_string();
    };
    let sync = id3_tags::can_prepend_tag(&file[first..file.len().min(first + 7)]);
    if !sync {
        "no MPEG/ADTS frame"
    } else if first == tag {
        "directly"
    } else {
        "after zeros"
    }
    .to_string()
}
