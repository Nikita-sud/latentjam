// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: androidHostTest TagFuzzCorpusTest.kt and TagFuzzTargets.kt (`fuzzCodec`), plus damage
// tests that are not in Kotlin: thousands of damaged copies of every write fixture, each of which
// must neither panic nor yield an output the verifier accepts while its audio bytes changed. The
// audio is compared with an extractor written apart from the codecs (write_f_support).

#[path = "write_f_support/mod.rs"]
mod safety;
#[path = "write_e_support/mod.rs"]
mod support;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;

use lj_tags::tag_codec::{self, Codec};
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::TagEdits;
use lj_tags::tag_verification;
use lj_tags::write_plan::{self, StreamError, WritePlan};
use safety::{audio_bytes, damage, Rng};
use support::write_fixtures;

/// What one input did: refused, unchanged, or written and verified (with whether its audio held).
#[derive(Default, Debug)]
struct Tally {
    refused: usize,
    no_change: usize,
    written: usize,
    stream_refused: usize,
    verify_rejected: usize,
}

fn fuzz_edits() -> TagEdits {
    TagEdits {
        title: Some("Fuzz title".to_string()),
        artist: Some("Fuzz artist".to_string()),
        ..TagEdits::default()
    }
}

/// Kotlin's `fuzzCodec`, with the codec called directly so that a parser bug is not hidden by
/// `plan_safely`. Returns an error message for anything Kotlin's `check` would throw for.
fn fuzz_codec(
    codec: Codec,
    data: &[u8],
    edits: &TagEdits,
    tally: &mut Tally,
) -> Result<(), String> {
    assert!(data.len() <= 1024 * 1024);
    let original = data.to_vec();
    let source = Bytes(data);
    codec.read_from(&source);
    codec.read_cover_from(&source);
    codec.inventory(&source);
    let plan = codec.plan_from(&source, edits);
    if data != original.as_slice() {
        return Err("planning mutated the source".to_string());
    }
    if let WritePlan::Refused(_) = plan {
        tally.refused += 1;
        return match write_plan::apply_in_memory(data, &plan) {
            Ok(None) => Ok(()),
            _ => Err("a refusal applied to something".to_string()),
        };
    }
    let output_length = match &plan {
        WritePlan::StreamingRewrite(segments) => WritePlan::rewrite_length(segments),
        WritePlan::InPlacePatch(patch) => patch.new_length(),
        _ => data.len() as i64,
    };
    if !(0..=data.len() as i64 + 2 * 1024 * 1024).contains(&output_length) {
        return Err(format!("unbounded write plan: {output_length}"));
    }
    let output = match write_plan::apply_in_memory(data, &plan) {
        Ok(Some(out)) => out,
        Ok(None) => return Err("unexpected refusal".to_string()),
        // Streaming validation can refuse a malformed audio tail before anything is committed.
        Err(StreamError::Refused(_)) => {
            tally.stream_refused += 1;
            return Ok(());
        }
        Err(StreamError::Io(e)) => return Err(format!("in-memory stream failed: {e}")),
    };
    if !matches!(plan, WritePlan::NoChange) {
        let failures = tag_verification::verify(codec, &source, &Bytes(&output), edits);
        if !failures.is_empty() {
            // Kotlin's check: a plan the codec made must verify.
            return Err(format!("{failures:?}"));
        }
        tally.written += 1;
        // Not in Kotlin: a verified output keeps the audio bytes, by an extractor of our own.
        let before = audio_bytes(data);
        let after = audio_bytes(&output);
        if before.is_none() || before != after {
            return Err(format!(
                "verified output with different audio ({:?} -> {:?} bytes)",
                before.map(|b| b.len()),
                after.map(|b| b.len())
            ));
        }
    } else {
        tally.no_change += 1;
    }
    if data != original.as_slice() {
        return Err("serialization mutated the source".to_string());
    }
    Ok(())
}

fn corpus_root() -> PathBuf {
    // desktop/crates/lj-tags -> the repository root holding tools/fuzz/corpus.
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../tools/fuzz/corpus")
}

#[test]
fn replay_saved_inputs_and_valid_containers() {
    let root = corpus_root();
    let codecs = [
        ("id3", Codec::Id3),
        ("flac", Codec::Flac),
        ("mp4", Codec::Mp4),
        ("ogg", Codec::Ogg),
    ];
    let mut tally = Tally::default();
    for (name, codec) in codecs {
        let dir = root.join(name);
        let files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| p.is_file())
                    .collect()
            })
            .unwrap_or_default();
        assert!(!files.is_empty(), "Missing corpus: {name}");
        for file in files {
            let data = std::fs::read(&file).unwrap();
            if let Err(e) = fuzz_codec(codec, &data, &fuzz_edits(), &mut tally) {
                panic!("{}: {e}", file.display());
            }
        }
    }
    for case in write_fixtures::in_place()
        .into_iter()
        .chain(write_fixtures::rewrites())
    {
        let codec = tag_codec::for_source_inner(&Bytes(&case.original)).unwrap();
        if let Err(e) = fuzz_codec(codec, &case.original, &fuzz_edits(), &mut tally) {
            panic!("{}: {e}", case.name);
        }
    }
}

/// Damaged copies of `case`, each run through every codec (not only the one its head names: a
/// damaged head can make another codec claim the file).
fn damage_case(name: &str, original: &[u8], edits: &TagEdits, rounds: usize, seed: u64) -> Tally {
    let mut rng = Rng::new(seed);
    let mut tally = Tally::default();
    let mut problems = Vec::new();
    for round in 0..rounds {
        let input = damage(original, &mut rng);
        let Some(codec) = tag_codec::for_source_inner(&Bytes(&input)) else {
            tally.refused += 1;
            continue;
        };
        for e in [edits.clone(), fuzz_edits()] {
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                let mut local = Tally::default();
                let result = fuzz_codec(codec, &input, &e, &mut local);
                (result, local)
            }));
            match outcome {
                Err(_) => problems.push(format!("{name} round {round}: PANIC ({codec:?})")),
                Ok((Err(message), _))
                    if message.starts_with("verified output with different audio") =>
                {
                    problems.push(format!("{name} round {round}: {message}"))
                }
                // Kotlin's own check "a plan must verify" failing on damaged input is a plan the
                // writer would refuse after verification; counted, not a safety failure.
                Ok((Err(message), _)) if message.starts_with('[') => tally.verify_rejected += 1,
                Ok((Err(message), _)) => problems.push(format!("{name} round {round}: {message}")),
                Ok((Ok(()), local)) => {
                    tally.refused += local.refused;
                    tally.no_change += local.no_change;
                    tally.written += local.written;
                    tally.stream_refused += local.stream_refused;
                }
            }
        }
    }
    assert!(
        problems.is_empty(),
        "{} problems:\n{}",
        problems.len(),
        problems.join("\n")
    );
    tally
}

#[test]
fn thousands_of_damaged_files_never_panic_and_never_verify_with_changed_audio() {
    let rounds: usize = std::env::var("LJ_DAMAGE_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(600);
    let mut total = Tally::default();
    let mut inputs = 0;
    let cases: Vec<_> = write_fixtures::in_place()
        .into_iter()
        .chain(write_fixtures::rewrites())
        .collect();
    for (index, case) in cases.iter().enumerate() {
        let t = damage_case(
            case.name,
            &case.original,
            &case.edits,
            rounds,
            1000 + index as u64,
        );
        inputs += rounds;
        total.refused += t.refused;
        total.no_change += t.no_change;
        total.written += t.written;
        total.stream_refused += t.stream_refused;
        total.verify_rejected += t.verify_rejected;
    }
    println!(
        "damaged inputs: {inputs} over {} fixtures; {total:?}",
        cases.len()
    );
    // The damage must reach the writer, not only the refusals.
    assert!(
        total.written > 0,
        "no damaged input was ever written: {total:?}"
    );
}
