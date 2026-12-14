// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Not a Kotlin port: structures the writer does not understand, or that do not add up, are
// refused rather than rewritten. Each case breaks one structure of a valid WriteFixtures file on
// purpose; the codec's plan must be a refusal, `plan_safely` must agree, and the durable writer on
// a real copy must answer Refused and leave every byte as it was.

#[path = "write_e_support/mod.rs"]
mod support;

use std::fs;

use lj_tags::tag_codec::{self, Codec};
use lj_tags::tag_io::{ByteArraySource, Bytes};
use lj_tags::tag_model::TagEdits;
use lj_tags::write::{
    DurableWriter, FileRecoveryDirectory, FileTargetFile, RecoveryDirectory, WriteResult,
};
use lj_tags::write_plan::WritePlan;
use support::write_fixtures;

fn edit() -> TagEdits {
    TagEdits {
        title: Some("New".to_string()),
        ..TagEdits::default()
    }
}

fn fixture(name: &str) -> Vec<u8> {
    write_fixtures::in_place()
        .into_iter()
        .find(|c| c.name == name)
        .unwrap()
        .original
}

fn find(data: &[u8], what: &[u8], from: usize) -> usize {
    from + data[from..]
        .windows(what.len())
        .position(|w| w == what)
        .unwrap_or_else(|| panic!("no {what:?}"))
}

fn put32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

/// The size field of the MP4 box of type `kind` (the first one).
fn box_size_at(data: &[u8], kind: &[u8]) -> usize {
    find(data, kind, 0) - 4
}

fn rewrite_fixture(name: &str) -> (Vec<u8>, TagEdits) {
    let case = write_fixtures::rewrites()
        .into_iter()
        .find(|c| c.name == name)
        .unwrap();
    (case.original, case.edits)
}

fn cases() -> Vec<(&'static str, Codec, Vec<u8>, TagEdits)> {
    let mut out = Vec::new();

    // FLAC: blocks after "fLaC" (4 bytes); the first is STREAMINFO.
    let flac = fixture("flac");
    let mut f = flac.clone();
    f[5..8].copy_from_slice(&[0xFF, 0xFF, 0xFF]);
    out.push((
        "flac: STREAMINFO length past the end",
        Codec::Flac,
        f,
        edit(),
    ));
    let mut f = flac.clone();
    let second = 4 + 4 + 34;
    f[second] = (f[second] & 0x80) | 127;
    out.push((
        "flac: a block of the invalid type 127",
        Codec::Flac,
        f,
        edit(),
    ));
    let mut f = flac.clone();
    f[4] &= 0x80;
    f[4] |= 4;
    out.push((
        "flac: the first block is not STREAMINFO",
        Codec::Flac,
        f,
        edit(),
    ));
    let mut f = flac.clone();
    // Clear the last-block flag everywhere: the metadata walk runs into the audio.
    let mut at = 4;
    while at + 4 <= f.len() {
        let last = f[at] & 0x80 != 0;
        let size =
            (usize::from(f[at + 1]) << 16) | (usize::from(f[at + 2]) << 8) | usize::from(f[at + 3]);
        f[at] &= 0x7F;
        at += 4 + size;
        if last {
            break;
        }
    }
    out.push(("flac: no block is marked last", Codec::Flac, f, edit()));

    // Ogg Opus: the second page holds the comment header.
    let opus = fixture("opus");
    let page2 = find(&opus, b"OggS", 4);
    let mut o = opus.clone();
    let body = page2 + 27 + usize::from(o[page2 + 26]) + 12;
    o[body] ^= 0x20;
    out.push((
        "opus: the comment page fails its checksum",
        Codec::Ogg,
        o,
        edit(),
    ));
    let mut o = opus.clone();
    o[page2 + 14..page2 + 18].copy_from_slice(&[1, 2, 3, 4]);
    out.push((
        "opus: the comment page belongs to another stream",
        Codec::Ogg,
        o,
        edit(),
    ));
    let mut o = opus.clone();
    o[page2 + 4] = 1;
    out.push(("opus: an unknown Ogg page version", Codec::Ogg, o, edit()));

    // MP4.
    let m4a = fixture("m4a");
    let mut m = m4a.clone();
    let at = box_size_at(&m, b"moov");
    put32(&mut m, at, (m4a.len() * 2) as u32);
    out.push((
        "m4a: moov runs past the end of the file",
        Codec::Mp4,
        m,
        edit(),
    ));
    let mut m = m4a.clone();
    let at = box_size_at(&m, b"ilst");
    let size = u32::from_be_bytes(m[at..at + 4].try_into().unwrap());
    put32(&mut m, at, size + 4096);
    out.push(("m4a: ilst is larger than its parent", Codec::Mp4, m, edit()));
    let mut m = m4a.clone();
    let at = box_size_at(&m, b"udta");
    put32(&mut m, at, 3);
    out.push((
        "m4a: a box smaller than its own header",
        Codec::Mp4,
        m,
        edit(),
    ));
    // A growing edit of a file whose moov comes first moves the audio, so the chunk offsets must
    // be rewritten: a table that does not add up is then refused.
    let (mut m, grow) = rewrite_fixture("m4a");
    let at = box_size_at(&m, b"stco");
    put32(&mut m, at + 12, 0x0FFF_FFFF);
    out.push((
        "m4a: a chunk table that claims more entries than it holds",
        Codec::Mp4,
        m,
        grow.clone(),
    ));

    // ID3 (in an MP3).
    let mp3 = fixture("mp3");
    let mut d = mp3.clone();
    d[6..10].copy_from_slice(&[0x7F, 0x7F, 0x7F, 0x7F]);
    out.push((
        "mp3: the ID3 tag runs past the end of the file",
        Codec::Id3,
        d,
        edit(),
    ));
    let mut d = mp3.clone();
    d[3] = 5;
    out.push((
        "mp3: ID3v2.5, a version that does not exist",
        Codec::Id3,
        d,
        edit(),
    ));
    let mut d = mp3.clone();
    let frame = find(&d, b"TIT2", 0);
    put32(&mut d, frame + 4, 0x00FF_FFFF);
    out.push(("mp3: a frame larger than its tag", Codec::Id3, d, edit()));
    let mut d = mp3.clone();
    d[6] = 0x80;
    out.push((
        "mp3: a tag size that is not syncsafe",
        Codec::Id3,
        d,
        edit(),
    ));
    out
}

#[test]
fn broken_structures_are_refused_and_left_byte_for_byte() {
    let dir = std::env::temp_dir().join(format!("lj-tags-garbage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let mut problems = Vec::new();
    for (index, (name, codec, data, edits)) in cases().into_iter().enumerate() {
        let recognised = tag_codec::for_source_inner(&Bytes(&data));
        let plan = codec.plan_from(&Bytes(&data), &edits);
        let safe = tag_codec::plan_safely(codec, &ByteArraySource::new(&data), &edits);
        let path = dir.join(format!("{index}.bin"));
        fs::write(&path, &data).unwrap();
        let store = FileRecoveryDirectory::new(dir.join("store"));
        let writer = DurableWriter::new(&store, || "w1".to_string(), None);
        let target = FileTargetFile::open(&path).unwrap();
        let result = writer.write(path.to_str().unwrap(), &target, &edits, None, None);
        drop(target);
        let untouched = fs::read(&path).unwrap() == data;
        let refused = |p: &WritePlan| matches!(p, WritePlan::Refused(_));
        println!(
            "{name}: recognised as {recognised:?}; plan {}; plan_safely {}; writer {result:?}; untouched {untouched}",
            describe(&plan),
            describe(&safe)
        );
        if !refused(&plan)
            || !refused(&safe)
            || !matches!(result, WriteResult::Refused(_))
            || !untouched
        {
            problems.push(name);
        }
        assert!(store.names().unwrap().is_empty(), "{name}: store not empty");
    }
    fs::remove_dir_all(&dir).unwrap();
    assert!(problems.is_empty(), "not refused: {problems:?}");
}

fn describe(plan: &WritePlan) -> String {
    match plan {
        WritePlan::Refused(r) => format!("Refused({r:?})"),
        WritePlan::NoChange => "NoChange".to_string(),
        WritePlan::InPlacePatch(_) => "InPlacePatch".to_string(),
        WritePlan::StreamingRewrite(_) => "StreamingRewrite".to_string(),
    }
}

/// Where no offset moves (an in-place M4A patch of the ilst alone), a damaged chunk table is not
/// read and not rewritten: the save goes ahead, as in Kotlin, and every byte outside the patched
/// item list is the same, the damaged table included.
#[test]
fn a_damaged_chunk_table_is_left_as_it_is_by_a_patch_that_moves_nothing() {
    let mut m = fixture("m4a");
    let at = box_size_at(&m, b"stco");
    put32(&mut m, at + 12, 0x0FFF_FFFF);
    let plan = Codec::Mp4.plan_from(&Bytes(&m), &edit());
    let WritePlan::InPlacePatch(_) = plan else {
        panic!("{}", describe(&plan))
    };
    let out = lj_tags::write_plan::apply_in_memory(&m, &plan)
        .unwrap()
        .unwrap();
    assert_eq!(out.len(), m.len());
    let ilst = box_size_at(&m, b"ilst");
    let ilst_end = ilst + u32::from_be_bytes(m[ilst..ilst + 4].try_into().unwrap()) as usize;
    let free_end = {
        let f = find(&m, b"free", ilst_end) - 4;
        f + u32::from_be_bytes(m[f..f + 4].try_into().unwrap()) as usize
    };
    // Changed bytes lie within ilst and the free box after it (whose sizes trade places).
    let changed: Vec<usize> = (0..m.len()).filter(|&i| m[i] != out[i]).collect();
    assert!(
        changed.iter().all(|&i| i >= ilst && i < free_end),
        "{changed:?}"
    );
    assert_eq!(out[at..at + 16], m[at..at + 16]);
}

/// KOTLIN DEFECT, ported as it is (Mp4TagCodec.kt:378-381, hasUnexpectedChunkTable at 408-411):
/// the guard before moving the audio refuses an `stco`/`co64` found outside a sample table, but
/// never asks that every sample table HAS one. A track whose table is missing, or is of a type
/// the writer does not know (here `stco` renamed `co65`), is moved with nothing to follow it. Such
/// a file did not play before either (the table is mandatory), and the audio bytes are the same,
/// so verification passes. Proposed fix: refuse case C with MP4_UNKNOWN_OFFSET_BOX unless every
/// `moov/trak/mdia/minf/stbl` holds exactly one `stco` or `co64`.
#[test]
fn kotlin_defect_a_sample_table_without_a_chunk_offset_table_is_moved_not_refused() {
    let (mut m, grow) = rewrite_fixture("m4a");
    let at = box_size_at(&m, b"stco");
    m[at + 4..at + 8].copy_from_slice(b"co65");
    let plan = Codec::Mp4.plan_from(&Bytes(&m), &grow);
    assert!(
        matches!(plan, WritePlan::StreamingRewrite(_)),
        "{}",
        describe(&plan)
    );
    let out = lj_tags::write_plan::apply_in_memory(&m, &plan)
        .unwrap()
        .unwrap();
    let failures = lj_tags::tag_verification::verify(Codec::Mp4, &Bytes(&m), &Bytes(&out), &grow);
    assert!(failures.is_empty(), "{failures:?}");
}
