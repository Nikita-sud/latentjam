// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Mp4TagCodecTest.kt

#[path = "mp4_support/mod.rs"]
mod support;
#[path = "write_d_support/mod.rs"]
mod write_support;

use std::cell::Cell;

use lj_tags::checksums::Crc32;
use lj_tags::mp4_boxes;
use lj_tags::mp4_tag_codec as codec;
use lj_tags::pictures::ImageProbe;
use lj_tags::tag_codec::{Codec, HEAD_BYTES};
use lj_tags::tag_io::{Bytes, Source};
use lj_tags::tag_model::{CoverEdit, TagEdits};
use lj_tags::tag_verification::{self, Check};
use lj_tags::write_plan::{self, WritePlan};
use lj_tags::{CoverInfo, TagFormat, TagRefusal};
use support::test_images::{jpeg, png};
use support::{
    be32, chunk_offsets, container, covers, data, file, find, free, freeform, leaf, pair, put_be32,
    samples, text, Opts,
};
use write_support::{assert_write_matches_expectation, s};

const MP4: Codec = Codec::Mp4;

fn assert_samples_still_addressed(f: &[u8]) {
    let offsets = chunk_offsets(f);
    assert_eq!(samples()[0], f[offsets[0] as usize]);
    assert_eq!(samples()[1000], f[offsets[1] as usize]);
}

fn opts(free_after_ilst: usize) -> Opts {
    Opts {
        free_after_ilst,
        ..Opts::default()
    }
}

fn plan_of(f: &[u8], edits: &TagEdits) -> WritePlan {
    codec::plan(&Bytes(f), edits)
}

fn lyrics(n: usize, c: &str) -> TagEdits {
    TagEdits {
        lyrics: s(&c.repeat(n)),
        ..TagEdits::default()
    }
}

fn refusal(plan: WritePlan) -> TagRefusal {
    match plan {
        WritePlan::Refused(r) => r,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn moov_with(offsets: &[i64], items: &[Vec<u8>]) -> Vec<u8> {
    support::moov(offsets, Some(items), &Opts::default())
}

fn items() -> Vec<Vec<u8>> {
    vec![
        text(b"\xA9nam", "Song"),
        text(b"\xA9ART", "A; B"),
        pair(b"trkn", 3, 12, 8),
        pair(b"disk", 1, 2, 6),
        freeform("ARTISTS", &["A", "B"]),
        freeform("MusicBrainz Track Id", &["abc"]),
        covers(&[(13, jpeg(4, 4)), (14, png(2, 2))]),
    ]
}

fn default_file() -> Vec<u8> {
    file(Some(&items()), &Opts::default())
}

#[test]
fn recognizes_ftyp() {
    assert!(codec::recognizes(&default_file()[..HEAD_BYTES as usize]));
    assert!(!codec::recognizes(
        &[b"fLaC".to_vec(), vec![0; 60]].concat()
    ));
}

#[test]
fn reads_text_numbers_cover_and_credited_artists() {
    let snapshot = codec::read(&Bytes(&default_file()));
    assert_eq!(TagFormat::Mp4, snapshot.format);
    assert_eq!(Some("Song".to_string()), snapshot.title);
    assert_eq!(Some(3), snapshot.track_number);
    assert_eq!(Some(12), snapshot.track_total);
    assert_eq!(Some(1), snapshot.disc_number);
    assert_eq!(Some(2), snapshot.disc_total);
    assert_eq!(vec!["A".to_string(), "B".to_string()], snapshot.artists);
    assert_eq!(
        Some(CoverInfo::of(&jpeg(4, 4), ImageProbe::JPEG)),
        snapshot.cover
    );
    assert_eq!(
        Some(CoverInfo::of(&png(2, 2), ImageProbe::PNG)),
        snapshot.next_cover
    );
    assert_eq!(1, snapshot.other_pictures);
}

#[test]
fn a_multi_artist_edit_saves_over_an_artists_item_that_credits_nobody() {
    for nobody in ["", " ; "] {
        let f = file(
            Some(&[text(b"\xA9ART", "X"), freeform("ARTISTS", &[nobody])]),
            &opts(2000),
        );
        assert_eq!(Vec::<String>::new(), codec::read(&Bytes(&f)).artists);
        let out = assert_write_matches_expectation(
            MP4,
            &f,
            &TagEdits {
                artist: s("A; B"),
                ..TagEdits::default()
            },
        );
        assert_eq!(s("A; B"), codec::read(&Bytes(&out)).artist);
        assert_write_matches_expectation(
            MP4,
            &f,
            &TagEdits {
                artist: s("Solo"),
                ..TagEdits::default()
            },
        );
    }
}

#[test]
fn a_text_genre_replaces_the_numeric_one() {
    let f = file(
        Some(&[container(b"gnre", &[data(0, &[0, 18])])]),
        &opts(500),
    );
    assert_eq!(s("Rock"), codec::read(&Bytes(&f)).genre);
    let out = assert_write_matches_expectation(
        MP4,
        &f,
        &TagEdits {
            genre: s("Jazz"),
            ..TagEdits::default()
        },
    );
    assert_eq!(s("Jazz"), codec::read(&Bytes(&out)).genre);
}

#[test]
fn fragmented_files_are_refused() {
    let f = [default_file(), leaf(b"moof", &[0; 16])].concat();
    assert_eq!(
        Some(TagRefusal::Mp4Fragmented),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn protected_files_are_refused() {
    let o = Opts {
        sample_entry: *b"drms",
        ..Opts::default()
    };
    let f = file(Some(&items()), &o);
    assert_eq!(
        Some(TagRefusal::Mp4DrmProtected),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn unknown_offset_boxes_are_refused() {
    let o = Opts {
        extra_stbl: leaf(b"saio", &[0; 12]),
        ..Opts::default()
    };
    let f = file(Some(&items()), &o);
    assert_eq!(
        Some(TagRefusal::Mp4UnknownOffsetBox),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn a_sample_entry_with_a_huge_size_is_refused_without_crashing() {
    let mut f = default_file();
    let entry = find(&f, b"mp4a").expect("mp4a");
    put_be32(&mut f, entry - 8, 2); // two sample entries...
    put_be32(&mut f, entry - 4, 0x8000_0000); // ...the first claiming 2 GiB
    assert_eq!(
        Some(TagRefusal::Mp4MalformedAtoms),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn sample_entries_that_do_not_tile_their_box_are_refused() {
    // A second, unreadable entry could be the "enca" that marks the file protected.
    let mut f = default_file();
    let entry = find(&f, b"mp4a").expect("mp4a");
    put_be32(&mut f, entry - 8, 2); // two entries claimed, one present
    assert_eq!(
        Some(TagRefusal::Mp4MalformedAtoms),
        codec::read(&Bytes(&f)).refusal
    );
    put_be32(&mut f, entry - 8, 65); // more entries than are ever looked at
    assert_eq!(
        Some(TagRefusal::Mp4MalformedAtoms),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn a_compressed_moov_is_refused() {
    // cmov hides every chunk offset inside zlib data: none of them could be moved.
    let cmov = container(b"cmov", &[leaf(b"dcom", b"zlib"), leaf(b"cmvd", &[0; 12])]);
    let f = [
        support::ftyp(),
        container(b"moov", &[cmov]),
        leaf(b"mdat", &samples()),
    ]
    .concat();
    assert_eq!(
        Some(TagRefusal::Mp4UnknownOffsetBox),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn a_top_level_meta_is_refused() {
    let meta = leaf(b"meta", &[vec![0; 4], leaf(b"iloc", &[0; 16])].concat());
    let o = Opts {
        free_after_ilst: 2000,
        ..Opts::default()
    };
    let f = [file(Some(&items()), &o), meta].concat();
    assert_eq!(
        Some(TagRefusal::Mp4UnknownOffsetBox),
        codec::read(&Bytes(&f)).refusal
    );
}

#[test]
fn images_in_a_second_covr_item_are_counted_and_promoted() {
    let j = jpeg(4, 4);
    let p = png(2, 2);
    let f = file(
        Some(&[
            text(b"\xA9nam", "Song"),
            covers(&[(13, j.clone())]),
            covers(&[(14, p.clone())]),
        ]),
        &opts(2000),
    );
    let snapshot = codec::read(&Bytes(&f));
    assert_eq!(
        Some(CoverInfo::of(&p, ImageProbe::PNG)),
        snapshot.next_cover
    );
    assert_eq!(1, snapshot.other_pictures);
    let mut expected = vec![Crc32::of(&j), Crc32::of(&p)];
    expected.sort_unstable();
    assert_eq!(expected, snapshot.pictures);
    let removed = assert_write_matches_expectation(
        MP4,
        &f,
        &TagEdits {
            cover: CoverEdit::Remove,
            ..TagEdits::default()
        },
    );
    assert_eq!(
        Some(CoverInfo::of(&p, ImageProbe::PNG)),
        codec::read(&Bytes(&removed)).cover
    );
    assert_write_matches_expectation(
        MP4,
        &f,
        &TagEdits {
            cover: CoverEdit::Replace {
                bytes: png(6, 6),
                mime: ImageProbe::PNG.to_string(),
            },
            ..TagEdits::default()
        },
    );
}

#[test]
fn restating_lyrics_stored_with_surrounding_whitespace_writes_nothing() {
    let f = file(Some(&[text(b"\xA9lyr", "\n  la la  \n")]), &opts(500));
    assert_eq!(s("la la"), codec::read(&Bytes(&f)).lyrics);
    assert!(matches!(
        plan_of(
            &f,
            &TagEdits {
                lyrics: s("la la"),
                ..TagEdits::default()
            }
        ),
        WritePlan::NoChange
    ));
}

#[test]
fn a_quick_time_keys_meta_is_not_mistaken_for_the_tags() {
    let keys_meta = leaf(
        b"meta",
        &[
            leaf(b"hdlr", &[&[0u8; 8][..], b"mdta", &[0; 13]].concat()),
            leaf(
                b"keys",
                &[
                    vec![0; 4],
                    be32(1),
                    leaf(b"mdta", b"com.apple.quicktime.title"),
                ]
                .concat(),
            ),
            container(b"ilst", &[container(&[0, 0, 0, 1], &[data(1, b"Keyed")])]),
        ]
        .concat(),
    );
    let ftyp = support::ftyp();
    let moov = |mdat: i64| {
        container(
            b"moov",
            &[
                leaf(b"mvhd", &[0; 100]),
                support::trak(&[mdat + 8, mdat + 1008], &Opts::default()),
                keys_meta.clone(),
            ],
        )
    };
    let at = (ftyp.len() + moov(0).len()) as i64;
    let f = [ftyp, moov(at), leaf(b"mdat", &samples())].concat();
    assert_eq!(None, codec::read(&Bytes(&f)).title);
    let out = assert_write_matches_expectation(
        MP4,
        &f,
        &TagEdits {
            title: s("Named"),
            ..TagEdits::default()
        },
    );
    assert_samples_still_addressed(&out);
    let atoms = mp4_boxes::top_level(&Bytes(&out)).unwrap();
    let atom = atoms.iter().find(|a| &a.kind == b"moov").unwrap();
    let tree = mp4_boxes::parse(&out[atom.offset as usize..atom.end() as usize], false).unwrap();
    assert_eq!(Some(keys_meta), tree.child(b"meta").unwrap().serialize());
    let kinds: Vec<[u8; 4]> = tree
        .child(b"udta")
        .unwrap()
        .child(b"meta")
        .unwrap()
        .child(b"ilst")
        .unwrap()
        .children()
        .iter()
        .map(|b| b.kind)
        .collect();
    assert_eq!(vec![*b"\xA9nam"], kinds);
}

#[test]
fn edit_within_ilst_free_is_in_place_and_moves_nothing() {
    let f = file(Some(&items()), &opts(2000));
    let edits = TagEdits {
        title: s("A much longer song title"),
        ..TagEdits::default()
    };
    match plan_of(&f, &edits) {
        WritePlan::InPlacePatch(p) => assert_eq!(f.len() as i64, p.new_length()),
        other => panic!("{other:?}"),
    }
    let out = assert_write_matches_expectation(MP4, &f, &edits);
    assert_eq!(chunk_offsets(&f), chunk_offsets(&out));
}

#[test]
fn moov_grows_into_the_free_box_after_it() {
    let f = file(
        Some(&items()),
        &Opts {
            free_after_moov: 20_000,
            ..Opts::default()
        },
    );
    let edits = lyrics(1000, "x");
    match plan_of(&f, &edits) {
        WritePlan::InPlacePatch(p) => assert_eq!(f.len() as i64, p.new_length()),
        other => panic!("{other:?}"),
    }
    assert_samples_still_addressed(&assert_write_matches_expectation(MP4, &f, &edits));
}

#[test]
fn moov_last_is_rewritten_at_the_end_without_touching_the_audio() {
    let f = file(
        Some(&items()),
        &Opts {
            moov_first: false,
            ..Opts::default()
        },
    );
    let atoms = mp4_boxes::top_level(&Bytes(&f)).unwrap();
    let moov_offset = atoms.iter().find(|a| &a.kind == b"moov").unwrap().offset;
    let edits = lyrics(1000, "x");
    match plan_of(&f, &edits) {
        WritePlan::InPlacePatch(p) => {
            assert!(p.new_length() > f.len() as i64);
            assert!(p.writes().iter().all(|w| w.offset >= moov_offset));
        }
        other => panic!("{other:?}"),
    }
    assert_samples_still_addressed(&assert_write_matches_expectation(MP4, &f, &edits));
}

#[test]
fn moov_first_without_room_is_rewritten_and_chunk_offsets_follow_the_audio() {
    let f = default_file();
    let edits = lyrics(1000, "x");
    assert!(matches!(
        plan_of(&f, &edits),
        WritePlan::StreamingRewrite(_)
    ));
    let out = assert_write_matches_expectation(MP4, &f, &edits);
    assert_samples_still_addressed(&out);
    assert!(matches!(
        plan_of(
            &out,
            &TagEdits {
                title: s("Again"),
                ..TagEdits::default()
            }
        ),
        WritePlan::InPlacePatch(_)
    ));
}

#[test]
fn offsets_before_moov_stay_put() {
    let ftyp = support::ftyp();
    let first = leaf(b"mdat", &samples());
    let second = leaf(b"mdat", &[42; 500]);
    let moov = |after: i64| moov_with(&[ftyp.len() as i64 + 8, after + 8], &items());
    let moov_size = moov(0).len();
    let f = [
        ftyp.clone(),
        first.clone(),
        moov((ftyp.len() + first.len() + moov_size) as i64),
        second,
    ]
    .concat();
    let out = assert_write_matches_expectation(MP4, &f, &lyrics(1000, "y"));
    let offsets = chunk_offsets(&out);
    assert_eq!(ftyp.len() as i64 + 8, offsets[0]);
    assert_eq!(samples()[0], out[offsets[0] as usize]);
    assert_eq!(42u8, out[offsets[1] as usize]);
    assert!(offsets[1] > (ftyp.len() + first.len() + moov_size + 8) as i64);
}

#[test]
fn setting_the_same_values_writes_nothing() {
    let edits = TagEdits {
        title: s("Song"),
        track_number: s("3"),
        ..TagEdits::default()
    };
    assert!(matches!(
        plan_of(&default_file(), &edits),
        WritePlan::NoChange
    ));
}

#[test]
fn a_file_without_tags_gets_them() {
    assert_write_matches_expectation(
        MP4,
        &file(None, &Opts::default()),
        &TagEdits {
            title: s("First"),
            track_number: s("1"),
            cover: CoverEdit::Replace {
                bytes: png(3, 3),
                mime: ImageProbe::PNG.to_string(),
            },
            ..TagEdits::default()
        },
    );
}

#[test]
fn quick_time_style_meta_is_edited_too() {
    let f = file(
        Some(&items()),
        &Opts {
            free_after_ilst: 1000,
            iso: false,
            ..Opts::default()
        },
    );
    let edits = TagEdits {
        album: s("Record"),
        ..TagEdits::default()
    };
    assert!(matches!(plan_of(&f, &edits), WritePlan::InPlacePatch(_)));
    assert_write_matches_expectation(MP4, &f, &edits);
}

#[test]
fn cover_replace_and_remove_act_on_the_first_image_only() {
    let f = file(Some(&items()), &opts(5000));
    assert_write_matches_expectation(
        MP4,
        &f,
        &TagEdits {
            cover: CoverEdit::Replace {
                bytes: png(6, 6),
                mime: ImageProbe::PNG.to_string(),
            },
            ..TagEdits::default()
        },
    );
    let removed = assert_write_matches_expectation(
        MP4,
        &f,
        &TagEdits {
            cover: CoverEdit::Remove,
            ..TagEdits::default()
        },
    );
    assert_eq!(
        Some(CoverInfo::of(&png(2, 2), ImageProbe::PNG)),
        codec::read(&Bytes(&removed)).cover
    );
}

#[test]
fn removing_a_number_keeps_the_total() {
    let out = assert_write_matches_expectation(
        MP4,
        &default_file(),
        &TagEdits {
            track_number: s(""),
            ..TagEdits::default()
        },
    );
    let snapshot = codec::read(&Bytes(&out));
    assert_eq!(None, snapshot.track_number);
    assert_eq!(Some(12), snapshot.track_total);
}

#[test]
fn every_field_at_once_matches_the_expectation() {
    assert_write_matches_expectation(
        MP4,
        &default_file(),
        &TagEdits {
            title: s("Заголовок"),
            artist: s("X; Y"),
            album: s("Альбом"),
            album_artist: s("Various"),
            genre: s("Rock"),
            year: s("2004-05-06"),
            track_number: s("1"),
            track_total: s("9"),
            disc_number: s("2"),
            disc_total: s(""),
            lyrics: s("строка"),
            cover: CoverEdit::Replace {
                bytes: jpeg(7, 7),
                mime: ImageProbe::JPEG.to_string(),
            },
            ..TagEdits::default()
        },
    );
}

#[test]
fn long_non_latin_lyrics_round_trip() {
    let text = "Ночь, улица, фонарь, аптека. 夜の街を歩く。\n".repeat(400);
    let edits = TagEdits {
        lyrics: s(text.trim()),
        ..TagEdits::default()
    };
    assert_samples_still_addressed(&assert_write_matches_expectation(
        MP4,
        &default_file(),
        &edits,
    ));
}

#[test]
fn a_chunk_offset_inside_moov_refuses_the_rewrite() {
    let ftyp = support::ftyp();
    let moov = moov_with(&[ftyp.len() as i64 + 20, ftyp.len() as i64 + 30], &items());
    let f = [ftyp, moov, leaf(b"mdat", &samples())].concat();
    assert_eq!(
        TagRefusal::Mp4OffsetInsideRewrite,
        refusal(plan_of(&f, &lyrics(1000, "x")))
    );
}

#[test]
fn an_unknown_top_level_atom_refuses_only_the_rewrite_that_would_move_it() {
    let f = file(
        Some(&items()),
        &Opts {
            free_after_ilst: 2000,
            extra_top_level: leaf(b"xyzw", &[0; 40]),
            ..Opts::default()
        },
    );
    // Nothing moves: allowed.
    assert_write_matches_expectation(
        MP4,
        &f,
        &TagEdits {
            title: s("Short"),
            ..TagEdits::default()
        },
    );
    // The audio would move, and the unknown atom might address it.
    assert_eq!(
        TagRefusal::Mp4UnknownOffsetBox,
        refusal(plan_of(&f, &lyrics(5000, "x")))
    );
}

#[test]
fn known_top_level_atoms_do_not_stop_the_rewrite() {
    let known = [
        leaf(b"wide", &[]),
        leaf(b"pdin", &[0; 12]),
        leaf(b"uuid", &[0; 24]),
        leaf(b"skip", &[0; 8]),
    ]
    .concat();
    let f = file(
        Some(&items()),
        &Opts {
            extra_top_level: known,
            ..Opts::default()
        },
    );
    let edits = lyrics(1000, "x");
    assert!(matches!(
        plan_of(&f, &edits),
        WritePlan::StreamingRewrite(_)
    ));
    assert_samples_still_addressed(&assert_write_matches_expectation(MP4, &f, &edits));
}

#[test]
fn a_chunk_offset_inside_the_free_space_moov_grows_into_refuses_the_edit() {
    let ftyp = support::ftyp();
    let free_box = free(20_000);
    let mdat = leaf(b"mdat", &samples());
    let moov =
        |free_start: i64, mdat_start: i64| moov_with(&[free_start + 100, mdat_start + 8], &items());
    let moov_size = moov(0, 0).len();
    let free_start = (ftyp.len() + moov_size) as i64;
    let f = [
        ftyp,
        moov(free_start, free_start + free_box.len() as i64),
        free_box,
        mdat,
    ]
    .concat();
    assert_eq!(
        TagRefusal::Mp4OffsetInsideRewrite,
        refusal(plan_of(&f, &lyrics(1000, "x")))
    );
}

#[test]
fn moov_growing_over_several_free_atoms_still_verifies() {
    let ftyp = support::ftyp();
    let frees = [free(9_000), leaf(b"skip", &[0; 9_000])].concat();
    let mdat = leaf(b"mdat", &samples());
    let moov = |mdat_start: i64| moov_with(&[mdat_start + 8, mdat_start + 1008], &items());
    let at = (ftyp.len() + moov(0).len() + frees.len()) as i64;
    let f = [ftyp, moov(at), frees, mdat].concat();
    let edits = lyrics(1000, "x");
    assert!(matches!(plan_of(&f, &edits), WritePlan::InPlacePatch(_)));
    assert_samples_still_addressed(&assert_write_matches_expectation(MP4, &f, &edits));
}

#[test]
fn the_inventory_pins_where_every_chunk_offset_points() {
    let f = default_file();
    let edits = lyrics(1000, "x");
    let mut out = write_plan::apply_in_memory(&f, &plan_of(&f, &edits))
        .unwrap()
        .unwrap();
    let atoms = mp4_boxes::top_level(&Bytes(&out)).unwrap();
    let atom = atoms.iter().find(|a| &a.kind == b"moov").unwrap();
    let stco = (atom.offset as usize..atom.end() as usize)
        .find(|&i| &out[i..i + 4] == b"stco")
        .unwrap();
    // One entry left unshifted, as a buggy rewrite would leave it.
    let entry = stco + 4 + 8;
    let value = mp4_boxes::be32(&out, entry).unwrap();
    put_be32(&mut out, entry, value - 1);
    let failures = tag_verification::verify(MP4, &Bytes(&f), &Bytes(&out), &edits);
    assert_eq!(
        vec![Check::Inventory],
        failures.iter().map(|f| f.check).collect::<Vec<_>>()
    );
}

#[test]
fn co64_offsets_follow_the_audio_too() {
    let f = file(
        Some(&items()),
        &Opts {
            co64: true,
            ..Opts::default()
        },
    );
    let edits = lyrics(1000, "x");
    assert!(matches!(
        plan_of(&f, &edits),
        WritePlan::StreamingRewrite(_)
    ));
    let out = assert_write_matches_expectation(MP4, &f, &edits);
    assert_samples_still_addressed(&out);
    assert!(chunk_offsets(&out)[0] > chunk_offsets(&f)[0]);
}

#[test]
fn a_chunk_offset_that_would_pass_four_gibibytes_refuses_the_rewrite() {
    let ftyp = support::ftyp();
    let mdat = leaf(b"mdat", &samples());
    // Kotlin: 0xFFFF_FF00.toInt(), which be32 writes back as the same four bytes.
    let moov = |mdat_start: i64| moov_with(&[mdat_start + 8, 0xFFFF_FF00], &items());
    let at = (ftyp.len() + moov(0).len()) as i64;
    let f = [ftyp, moov(at), mdat].concat();
    assert_eq!(
        TagRefusal::Mp4OffsetOverflow,
        refusal(plan_of(&f, &lyrics(1000, "x")))
    );
}

#[test]
fn chunk_offset_past_eof_refuses_before_rewriting() {
    let ftyp = support::ftyp();
    let mdat = leaf(b"mdat", &samples());
    let moov = |mdat_start: i64| moov_with(&[mdat_start + 8, 1_000_000], &items());
    let at = (ftyp.len() + moov(0).len()) as i64;
    let f = [ftyp, moov(at), mdat.clone()].concat();
    // Both a streaming rewrite and appending to a now-final moov must refuse.
    for input in [f.clone(), f[..f.len() - mdat.len()].to_vec()] {
        let original = input.clone();
        let plan = plan_of(&input, &lyrics(1000, "x"));
        assert!(matches!(
            write_plan::apply_in_memory(&input, &plan),
            Ok(None)
        ));
        assert_eq!(TagRefusal::Mp4MalformedAtoms, refusal(plan));
        assert_eq!(original, input);
    }
}

#[test]
fn chunk_tables_inside_user_data_are_not_relocated() {
    let mut f = default_file();
    let at = find(&f, b"trak").unwrap();
    assert!(at > 0);
    f[at..at + 4].copy_from_slice(b"udta");
    let original = f.clone();
    assert_eq!(
        TagRefusal::Mp4UnknownOffsetBox,
        refusal(plan_of(&f, &lyrics(1000, "x")))
    );
    assert_eq!(original, f);
}

#[test]
fn a_sample_table_without_a_chunk_offset_table_refuses_the_rewrite() {
    let mut f = default_file();
    let at = find(&f, b"stco").unwrap();
    assert!(at > 0);
    f[at..at + 4].copy_from_slice(b"co65");
    let original = f.clone();
    assert_eq!(
        TagRefusal::Mp4UnknownOffsetBox,
        refusal(plan_of(&f, &lyrics(1000, "x")))
    );
    assert_eq!(original, f);
    // An edit that fits where the old tags were moves no audio, so it still goes ahead.
    let title = TagEdits {
        title: s("Sing"),
        ..TagEdits::default()
    };
    assert!(matches!(plan_of(&f, &title), WritePlan::InPlacePatch(_)));
}

#[test]
fn a_sample_table_with_two_chunk_offset_tables_refuses_the_rewrite() {
    let f = file(
        Some(&items()),
        &Opts {
            extra_stbl: leaf(b"stco", &[0; 8]),
            ..Opts::default()
        },
    );
    assert_eq!(
        TagRefusal::Mp4UnknownOffsetBox,
        refusal(plan_of(&f, &lyrics(1000, "x")))
    );
}

#[test]
fn user_data_inside_a_track_is_pinned_like_everything_else() {
    let make = |name: &str| {
        file(
            Some(&items()),
            &Opts {
                trak_extra: container(b"udta", &[leaf(b"name", name.as_bytes())]),
                ..Opts::default()
            },
        )
    };
    assert_ne!(
        codec::inventory(&Bytes(&make("Left"))),
        codec::inventory(&Bytes(&make("Rght")))
    );
}

/// `head`, zeros up to `tail_at`, then `tail`; remembers the largest single read.
struct SparseSource {
    head: Vec<u8>,
    tail_at: i64,
    tail: Vec<u8>,
    largest_read: Cell<i64>,
}

impl Source for SparseSource {
    fn length(&self) -> i64 {
        self.tail_at + self.tail.len() as i64
    }

    fn read(&self, offset: i64, count: i64) -> Option<Vec<u8>> {
        if offset < 0 || count < 0 || offset + count > self.length() {
            return None;
        }
        self.largest_read.set(self.largest_read.get().max(count));
        Some(
            (0..count)
                .map(|i| {
                    let at = offset + i;
                    if at < self.head.len() as i64 {
                        self.head[at as usize]
                    } else if at >= self.tail_at {
                        self.tail[(at - self.tail_at) as usize]
                    } else {
                        0
                    }
                })
                .collect(),
        )
    }
}

#[test]
fn a_huge_free_box_after_moov_is_not_read_into_memory() {
    let ftyp = support::ftyp();
    let free_size: i64 = 3 << 30;
    let mdat = leaf(b"mdat", &samples());
    // Kotlin: (mdatStart + 8).toInt(), the low 32 bits; be32 keeps those bits either way.
    let moov = |mdat_start: i64| moov_with(&[mdat_start + 8, mdat_start + 1008], &items());
    let moov_size = moov(0).len() as i64;
    let head = [
        ftyp.clone(),
        moov(ftyp.len() as i64 + moov_size + free_size),
        be32(free_size),
        b"free".to_vec(),
    ]
    .concat();
    let source = SparseSource {
        tail_at: head.len() as i64 - 8 + free_size,
        head,
        tail: mdat,
        largest_read: Cell::new(0),
    };
    let plan = codec::plan(&source, &lyrics(1000, "x"));
    assert!(matches!(plan, WritePlan::StreamingRewrite(_)), "{plan:?}");
    assert!(
        source.largest_read.get() <= 64 << 20,
        "read {} bytes at once",
        source.largest_read.get()
    );
}

/// An item of several `data` boxes, as a list of values is stored.
fn list(kind: &[u8; 4], values: &[&str]) -> Vec<u8> {
    let boxes: Vec<Vec<u8>> = values.iter().map(|v| data(1, v.as_bytes())).collect();
    container(kind, &boxes)
}

fn lists_file() -> Vec<u8> {
    let items = [
        list(b"\xA9gen", &["Rock", "Jazz"]),
        list(b"\xA9ART", &["Ann", "Bob"]),
        list(b"aART", &["Ann", "Cy"]),
        text(b"\xA9nam", "Song"),
    ];
    file(
        Some(&items),
        &Opts {
            free_after_ilst: 400,
            ..Opts::default()
        },
    )
}

#[test]
fn a_field_of_several_values_is_shown_whole_and_kept_whole() {
    let original = lists_file();
    let snapshot = codec::read(&Bytes(&original));
    assert_eq!(Some("Rock; Jazz".to_string()), snapshot.genre);
    assert_eq!(Some("Ann; Bob".to_string()), snapshot.artist);
    assert_eq!(Some("Ann; Cy".to_string()), snapshot.album_artist);

    // Saying the same again changes nothing, whatever else is edited.
    let same = TagEdits {
        title: Some("Other".into()),
        genre: snapshot.genre,
        artist: snapshot.artist,
        album_artist: snapshot.album_artist,
        ..TagEdits::default()
    };
    let out = assert_write_matches_expectation(MP4, &original, &same);
    for (kind, values) in [
        (b"\xA9gen", ["Rock", "Jazz"]),
        (b"\xA9ART", ["Ann", "Bob"]),
        (b"aART", ["Ann", "Cy"]),
    ] {
        assert!(find(&out, &list(kind, &values)).is_some(), "{values:?}");
    }

    // A genre goes back as one box a value, an artist as the text typed.
    let more = TagEdits {
        genre: Some("Rock; Jazz; Pop".into()),
        artist: Some("Ann; Bob; Di".into()),
        ..TagEdits::default()
    };
    let out = assert_write_matches_expectation(MP4, &original, &more);
    assert!(find(&out, &list(b"\xA9gen", &["Rock", "Jazz", "Pop"])).is_some());
    assert!(find(&out, &text(b"\xA9ART", "Ann; Bob; Di")).is_some());
}

#[test]
fn a_list_cut_down_to_its_first_value_is_saved() {
    let edits = TagEdits {
        genre: Some("Rock".into()),
        artist: Some("Ann".into()),
        album_artist: Some(String::new()),
        ..TagEdits::default()
    };
    let out = assert_write_matches_expectation(MP4, &lists_file(), &edits);
    let snapshot = codec::read(&Bytes(&out));
    assert_eq!(Some("Rock".to_string()), snapshot.genre);
    assert_eq!(Some("Ann".to_string()), snapshot.artist);
    assert_eq!(None, snapshot.album_artist);
}

#[test]
fn the_library_still_reads_the_first_value_of_a_list() {
    let file = lists_file();
    let source = lj_tags::ByteArraySource::new(&file);
    let scanned = lj_tags::read_tags(&source).unwrap().unwrap();
    assert_eq!(Some("Rock".to_string()), scanned.genre);
    assert_eq!(Some("Ann".to_string()), scanned.artist);
    assert_eq!(Some("Ann".to_string()), scanned.album_artist);
    let shown = lj_tags::read_tags_to_show(&source).unwrap().unwrap();
    assert_eq!(Some("Rock; Jazz".to_string()), shown.genre);
}
