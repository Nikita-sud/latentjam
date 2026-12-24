// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: androidHostTest write/DurableWriteRealFileTest.kt
//
// The durable writer against ACTUAL music. Point `TAG_REAL_FILES` at a directory (searched
// recursively, never modified) and `TAG_REAL_FILES_OUT` at a scratch directory, and
// run it with `-- --ignored`. Each file is copied to `<index>.<ext>` (with the original kept as
// `<index>.orig.<ext>` for an external PCM check), saved with the full edit, and verified. A file
// that is refused or unchanged leaves no copy behind. Refusals beyond `TAG_REAL_MAX_REFUSALS`
// (default 4) fail the run, and the store must be empty after every outcome.
//
// Differences in the port: Kotlin's `out.usableSpace` has no std call, so the volume's free space
// is passed as unknown (`None`); a panic in a save is reported as Kotlin reports a thrown
// exception.

#[path = "write_e_support/mod.rs"]
mod support;

#[path = "write_c_support/mod.rs"]
mod write_c;

use std::collections::BTreeMap;
use std::fs;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::Instant;

use lj_tags::tag_codec;
use lj_tags::tag_io::{ByteArraySource, Bytes};
use lj_tags::tag_model::{CoverEdit, TagEdits};
use lj_tags::tag_verification;
use lj_tags::write::{
    DurableWriter, FileRecoveryDirectory, FileTargetFile, RecoveryDirectory, WriteResult,
};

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

fn files() -> Vec<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("TAG_REAL_FILES").expect("TAG_REAL_FILES is not set"));
    let mut out = Vec::new();
    walk(&dir, &mut out);
    out.sort();
    assert!(!out.is_empty(), "no music in {}", dir.display());
    out
}

fn full_edit() -> TagEdits {
    TagEdits {
        title: Some("Проверка テスト".to_string()),
        artist: Some("Первый; Second".to_string()),
        genre: Some("Rock".to_string()),
        year: Some("2001-05-03".to_string()),
        album_artist: Some("Various Artists".to_string()),
        track_number: Some("7".to_string()),
        track_total: Some("12".to_string()),
        disc_number: Some("1".to_string()),
        lyrics: Some("Первая строка\nSecond line\n三行目".to_string()),
        cover: CoverEdit::Replace {
            bytes: write_c::jpeg_with(600, 600, 40_000),
            mime: write_c::JPEG.to_string(),
        },
        ..TagEdits::default()
    }
}

fn describe(nanos: &[u128]) -> String {
    if nanos.is_empty() {
        return "none".to_string();
    }
    let mut sorted = nanos.to_vec();
    sorted.sort();
    let at = |fraction: f64| {
        sorted[(sorted.len() - 1).min((sorted.len() as f64 * fraction) as usize)] as f64 / 1e6
    };
    format!(
        "n={} median {:.1} ms, p95 {:.1} ms, max {:.1} ms",
        sorted.len(),
        at(0.5),
        at(0.95),
        *sorted.last().unwrap() as f64 / 1e6
    )
}

#[test]
#[ignore = "needs TAG_REAL_FILES, a folder of music, and TAG_REAL_FILES_OUT, a scratch folder"]
fn every_file_is_saved_durably() {
    let files = files();
    let out = std::env::var_os("TAG_REAL_FILES_OUT").expect("TAG_REAL_FILES_OUT is not set");
    let out = PathBuf::from(out);
    fs::create_dir_all(&out).unwrap();
    let max_refusals: usize = std::env::var("TAG_REAL_MAX_REFUSALS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4);
    let store = FileRecoveryDirectory::new(out.join("store"));
    let mut writes = 0;
    let writer = DurableWriter::new(
        &store,
        move || {
            writes += 1;
            format!("w{writes}")
        },
        None,
    );
    let edit = full_edit();

    let mut failures: Vec<String> = Vec::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut refusals: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut in_place_nanos = Vec::new();
    let mut rewrite_nanos = Vec::new();

    for (index, file) in files.iter().enumerate() {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        let ext = extension(file);
        let original = fs::read(file).unwrap();
        let copy = out.join(format!("{index}.{ext}"));
        fs::write(&copy, &original).unwrap();
        let mut keep = false;
        let attempt = panic::catch_unwind(AssertUnwindSafe(|| {
            let start = Instant::now();
            let result = {
                let target = FileTargetFile::open(&copy).unwrap();
                writer.write(copy.to_str().unwrap(), &target, &edit, None, None)
            };
            let nanos = start.elapsed().as_nanos();
            match result {
                WriteResult::Saved {
                    new_length,
                    rewritten,
                } => {
                    let label = if rewritten {
                        "Saved (rewrite)"
                    } else {
                        "Saved (in place)"
                    };
                    *counts.entry(label.to_string()).or_default() += 1;
                    if rewritten {
                        rewrite_nanos.push(nanos);
                    } else {
                        in_place_nanos.push(nanos);
                    }
                    match tag_codec::for_source(&ByteArraySource::new(&original)) {
                        Ok(Some(codec)) => {
                            let after = fs::read(&copy).unwrap();
                            for f in tag_verification::verify(
                                codec,
                                &Bytes(&original),
                                &Bytes(&after),
                                &edit,
                            ) {
                                failures.push(format!("{name}: {:?}\n  {}", f.check, f.detail));
                            }
                            if after.len() as i64 != new_length {
                                failures.push(format!(
                                    "{name}: newLength {new_length} but the file is {}",
                                    after.len()
                                ));
                            }
                            keep = true;
                        }
                        _ => {
                            failures.push(format!("{name}: saved, yet no codec reads the original"))
                        }
                    }
                }
                WriteResult::Refused(reason) => {
                    *counts.entry("Refused".to_string()).or_default() += 1;
                    refusals
                        .entry(format!("{reason:?}"))
                        .or_default()
                        .push(name.clone());
                    if fs::read(&copy).unwrap() != original {
                        failures.push(format!("{name}: refused, yet the file changed"));
                    }
                }
                WriteResult::NoChange => {
                    *counts.entry("NoChange".to_string()).or_default() += 1;
                    if fs::read(&copy).unwrap() != original {
                        failures.push(format!("{name}: no change, yet the file changed"));
                    }
                }
                other => failures.push(format!("{name}: {other:?}")),
            }
        }));
        if attempt.is_err() {
            failures.push(format!("{name}: panicked"));
        }
        // Whatever the outcome, nothing may be left in the store; clear leftovers so one failure
        // is reported once.
        let left = store.names().unwrap();
        if !left.is_empty() {
            failures.push(format!(
                "{name}: the store is not empty afterwards: {left:?}"
            ));
            for n in &left {
                let _ = store.delete(n);
            }
        }
        if keep {
            fs::write(out.join(format!("{index}.orig.{ext}")), &original).unwrap();
        } else {
            let _ = fs::remove_file(&copy);
        }
    }
    if store.names().unwrap().is_empty() {
        let _ = fs::remove_dir(out.join("store"));
    }

    let refused: usize = refusals.values().map(Vec::len).sum();
    if refused > max_refusals {
        let by_reason: BTreeMap<&String, usize> =
            refusals.iter().map(|(k, v)| (k, v.len())).collect();
        failures.push(format!(
            "{refused} refusals exceed the bound of {max_refusals}: {by_reason:?}"
        ));
    }

    println!("DURABLE CORPUS: {} files", files.len());
    for (outcome, count) in &counts {
        println!("  {outcome}: {count}");
    }
    for (reason, names) in &refusals {
        println!("  REFUSED {reason}: {}", names.len());
        for n in names.iter().take(20) {
            println!("    {n}");
        }
    }
    println!("  save time in place: {}", describe(&in_place_nanos));
    println!("  save time rewrite:  {}", describe(&rewrite_nanos));
    println!("  failures: {}", failures.len());
    if !failures.is_empty() {
        panic!("{} failures:\n{}", failures.len(), failures.join("\n"));
    }
}

/// macOS cannot flush the drive's own cache on every volume (some network ones): there a plain
/// fsync is what a save gets, not a failure. `/dev` is such a volume on every Mac.
#[cfg(target_os = "macos")]
#[test]
fn a_volume_without_a_full_flush_is_still_synced() {
    let dev = std::path::Path::new("/dev");
    assert!(std::fs::File::open(dev).unwrap().sync_all().is_err());
    lj_tags::write::sync_directory(dev).unwrap();
}
