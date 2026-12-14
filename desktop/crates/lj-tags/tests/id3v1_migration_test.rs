// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3v1MigrationTest.kt

#[path = "id3b_support/mod.rs"]
mod support;
#[path = "write_c_support/mod.rs"]
mod write_support;

use lj_tags::id3_codec;
use lj_tags::id3_model::{Id3Parse, Id3Version};
use lj_tags::id3_tag_codec;
use lj_tags::id3_tags::{self, Id3Fields};
use lj_tags::id3v1;
use lj_tags::tag_codec::Codec;
use lj_tags::tag_io::Bytes;
use lj_tags::tag_model::TagEdits;
use lj_tags::write_plan::WritePlan;
use lj_tags::{TagRefusal, TagSnapshot};
use support::{
    build, cat, comment_frame, latin1_body, mp3_payload, utf16_body, v1_extended_trailer,
    v1_trailer, TestFrame, V1Trailer,
};
use write_support::{assert_write_matches_expectation, s};

/// ID3v1.2's TAG+ in front of its TAG block.
fn enhanced() -> Vec<u8> {
    cat(&[&v1_extended_trailer(), &v1_trailer()])
}

/// One TAG block more than a rewrite removes, so the oldest would be left standing.
fn over_stacked() -> Vec<u8> {
    (0..=id3v1::MAX_STACKED_TRAILERS)
        .flat_map(|_| v1_trailer())
        .collect()
}

fn titled(title: &str) -> Vec<u8> {
    build(3, &[TestFrame::new("TIT2", latin1_body(title))], 256)
}

/// `titled` with a stray byte in its padding: a tag refused as ID3_MALFORMED_FRAMES.
fn malformed() -> Vec<u8> {
    let mut tag = titled("Old");
    let at = tag.len() - 5;
    tag[at] = 0x41;
    tag
}

fn read(file: &[u8]) -> TagSnapshot {
    id3_tag_codec::read(&Bytes(file))
}

/// `text`'s UTF-8 bytes as one char per byte, which is how the v1 trailer fixture takes raw bytes.
fn utf8_bytes(text: &str) -> String {
    text.as_bytes().iter().map(|&b| b as char).collect()
}

fn plan(file: &[u8], edits: &TagEdits) -> WritePlan {
    id3_tag_codec::plan(&Bytes(file), edits)
}

fn refusal_of(plan: WritePlan) -> TagRefusal {
    match plan {
        WritePlan::Refused(reason) => reason,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn title(t: &str) -> TagEdits {
    TagEdits {
        title: s(t),
        ..TagEdits::default()
    }
}

fn artist(a: &str) -> TagEdits {
    TagEdits {
        artist: s(a),
        ..TagEdits::default()
    }
}

fn fields(file: &[u8]) -> Id3Fields {
    id3_tags::read_fields(file, &[]).expect("fields")
}

fn write(original: &[u8], edits: &TagEdits) -> Vec<u8> {
    assert_write_matches_expectation(Codec::Id3, original, edits)
}

#[test]
fn legacy_fields_survive_a_title_only_edit_and_verification_reads_them() {
    let mut trailer = V1Trailer {
        artist: "Legacy artist",
        album: "Legacy album",
        comment: "Keep this comment",
        ..V1Trailer::default()
    }
    .bytes();
    trailer[125] = 0;
    trailer[126] = 7;
    let original = cat(&[&mp3_payload(), &trailer]);
    let before = read(&original);
    assert_eq!(s("Legacy artist"), before.artist);
    assert_eq!(Some(7), before.track_number);
    let edited = write(&original, &title("New"));
    let fields = fields(&edited);
    assert_eq!(s("Legacy artist"), fields.artist);
    assert_eq!(s("Legacy album"), fields.album);
    assert_eq!(s("1999"), fields.year);
    assert_eq!(s("Rock"), fields.genre);
    assert_eq!(s("7"), fields.track);
    assert_eq!(
        1,
        fields
            .unmanaged
            .iter()
            .filter(|e| e.starts_with("COMM:"))
            .count()
    );
    assert_eq!(0, id3v1::trailer_length(&edited));
}

/// A v2 tag holding `comment` as its only COMM, beside a v1 trailer whose comment is `legacy`.
fn commented(major: u8, comment: TestFrame, legacy: &str, track: u8) -> Vec<u8> {
    let mut trailer = V1Trailer {
        comment: legacy,
        ..V1Trailer::default()
    }
    .bytes();
    if track > 0 {
        trailer[125] = 0;
        trailer[126] = track;
    }
    cat(&[
        &build(
            major,
            &[TestFrame::new("TIT2", latin1_body("Old")), comment],
            256,
        ),
        &mp3_payload(),
        &trailer,
    ])
}

/// A UTF-16 COMM frame with an empty descriptor, as most Windows taggers write it.
fn utf16_comment(text: &str) -> TestFrame {
    let text16 = utf16_body(text);
    TestFrame::new(
        "COMM",
        cat(&[&[1], b"eng", &[0xFF, 0xFE, 0, 0], &text16[1..]]),
    )
}

fn comments(file: &[u8]) -> usize {
    fields(file)
        .unmanaged
        .iter()
        .filter(|e| e.starts_with("COMM:"))
        .count()
}

fn take(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

#[test]
fn a_v1_comment_the_v2_tag_already_holds_is_not_added_twice() {
    let long = "Ripped from the original vinyl pressing, 1987";
    let spaced = "abcdefghij abcdefghij abcdefg and more";
    for major in [3u8, 4] {
        // Equal, truncated to 30 (no track) and to 28 (track byte set), and space-padded.
        let cases = [
            commented(major, comment_frame("Great album"), "Great album", 0),
            commented(major, comment_frame(long), &take(long, 30), 0),
            commented(major, comment_frame(long), &take(long, 28), 5),
            commented(
                major,
                comment_frame("1"),
                "1                             ",
                0,
            ),
            // The cut lands on a space, which trimming takes off: 29 characters, still a cut.
            commented(major, comment_frame(spaced), &take(spaced, 30), 0),
            commented(
                major,
                utf16_comment("Caf\u{e9} del Mar, the long mix"),
                "Caf\u{e9} del Mar, the long mix",
                0,
            ),
        ];
        for (i, original) in cases.iter().enumerate() {
            assert_eq!(
                1,
                comments(original),
                "case {i} starts with one comment (v2.{major})"
            );
            let edited = write(original, &title("New"));
            assert_eq!(
                1,
                comments(&edited),
                "case {i} keeps one comment (v2.{major})"
            );
            assert_eq!(0, id3v1::trailer_length(&edited));
        }
    }
}

#[test]
fn a_short_v1_comment_that_only_begins_the_v2_one_is_a_different_comment_and_survives() {
    // "Great" was not cut from "Great album": it ends well before the field's width, so it is
    // its own comment, and the trailer holding it is about to be removed.
    for legacy in ["Great", "Ripped from the original"] {
        let original = commented(
            3,
            comment_frame(&format!("{legacy} album, remastered")),
            legacy,
            0,
        );
        let edited = write(&original, &title("New"));
        assert_eq!(2, comments(&edited), "{legacy}");
    }
}

#[test]
fn a_v1_comment_the_v2_tag_does_not_hold_is_still_carried_beside_it() {
    let original = commented(
        3,
        comment_frame("Great album"),
        "Bought at the flea market",
        0,
    );
    let edited = write(&original, &title("New"));
    assert_eq!(2, comments(&edited));
}

#[test]
fn a_v1_field_stored_as_utf8_is_carried_over_as_the_text_it_spells() {
    let album = utf8_bytes("Gr\u{fc}\u{df}e");
    let comment = utf8_bytes("\u{0421}\u{043f}\u{043b}\u{0438}\u{043d}");
    for major in [3u8, 4] {
        let trailer = V1Trailer {
            artist: "Caf\u{e9} Tacvba",
            album: &album,
            comment: &comment,
            ..V1Trailer::default()
        }
        .bytes();
        let original = cat(&[
            &build(major, &[TestFrame::new("TIT2", latin1_body("Old"))], 256),
            &mp3_payload(),
            &trailer,
        ]);
        assert_eq!(
            s("Gr\u{fc}\u{df}e"),
            read(&original).album,
            "read before the edit (v2.{major})"
        );
        let edited = write(&original, &title("New"));
        let fields = fields(&edited);
        assert_eq!(s("Gr\u{fc}\u{df}e"), fields.album, "v2.{major}");
        // A genuine Latin-1 field beside it keeps reading as Latin-1.
        assert_eq!(s("Caf\u{e9} Tacvba"), fields.artist, "v2.{major}");
        let version = if major == 3 {
            Id3Version::V2_3
        } else {
            Id3Version::V2_4
        };
        let tag = match id3_codec::parse(&edited) {
            Id3Parse::Parsed(tag) => tag,
            other => panic!("expected a parsed tag, got {other:?}"),
        };
        assert_eq!(
            vec!["\u{0421}\u{043f}\u{043b}\u{0438}\u{043d}".to_string()],
            id3_tags::comment_texts(version, &tag.frames),
            "v2.{major}"
        );
    }
}

#[test]
fn a_utf8_v1_field_cut_mid_character_by_the_thirty_byte_width_keeps_the_characters_before_the_cut()
{
    // 15 two-byte letters fill 30 bytes exactly; 16 overflow, and the cut lands inside the last.
    let cyrillic = "\u{0410}\u{0431}\u{0432}\u{0433}\u{0434}\u{0435}\u{0436}\u{0437}\u{0438}\u{0439}\u{043a}\u{043b}\u{043c}\u{043d}\u{043e}";
    let truncated = take(&utf8_bytes(&format!("x{cyrillic}")), 30);
    let original = cat(&[
        &mp3_payload(),
        &V1Trailer {
            title: &truncated,
            ..V1Trailer::default()
        }
        .bytes(),
    ]);
    let edited = write(&original, &artist("New"));
    let mut expected = format!("x{cyrillic}");
    expected.pop();
    assert_eq!(Some(expected), fields(&edited).title);
}

#[test]
fn a_full_latin1_v1_field_ending_in_what_could_start_a_utf8_letter_stays_latin1() {
    // 0xE9 is "é" in Latin-1 and would lead a three-byte UTF-8 sequence. Nothing before it is
    // UTF-8, so the field is not a cut UTF-8 one.
    let title = format!("{}\u{e9}", "a".repeat(29));
    let original = cat(&[
        &mp3_payload(),
        &V1Trailer {
            title: &title,
            ..V1Trailer::default()
        }
        .bytes(),
    ]);
    let edited = write(&original, &artist("New"));
    assert_eq!(Some(title), fields(&edited).title);
}

#[test]
fn clearing_a_legacy_only_field_is_not_mistaken_for_a_no_op() {
    let original = cat(&[&mp3_payload(), &v1_trailer()]);
    let edited = write(&original, &artist(""));
    assert_eq!(None, read(&edited).artist);
    assert_eq!(
        s("Old v1 album"),
        id3_tags::read(&edited).and_then(|i| i.album)
    );
}

#[test]
fn a_partial_v2_tag_keeps_its_values_and_inherits_missing_legacy_fields() {
    let original = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("V2 title"))], 512),
        &mp3_payload(),
        &V1Trailer {
            comment: "Legacy comment",
            ..V1Trailer::default()
        }
        .bytes(),
    ]);
    let edited = write(
        &original,
        &TagEdits {
            genre: s("Jazz"),
            ..TagEdits::default()
        },
    );
    let info = id3_tags::read(&edited).expect("tag");
    assert_eq!(s("V2 title"), info.title);
    assert_eq!(s("Old v1 artist"), info.artist);
    assert_eq!(s("Jazz"), info.genre);
}

#[test]
fn clearing_missing_fields_on_an_untagged_file_preserves_it_exactly() {
    let original = mp3_payload();
    assert!(matches!(plan(&original, &artist("")), WritePlan::NoChange));
    assert_eq!(
        Some(original.clone()),
        id3_tags::update_tag(&original, &TagEdits::default(), Id3Version::V2_3)
    );
}

#[test]
fn enhanced_legacy_tags_are_not_discarded() {
    let original = cat(&[&mp3_payload(), &v1_extended_trailer(), &v1_trailer()]);
    assert!(matches!(
        plan(&original, &title("New")),
        WritePlan::Refused(_)
    ));
    assert_eq!(
        None,
        id3_tags::update_tag(&original, &title("New"), Id3Version::V2_3)
    );
}

#[test]
fn a_trailer_that_cannot_be_migrated_reads_as_the_legacy_refusal() {
    for trailer in [enhanced(), over_stacked()] {
        assert_eq!(
            Some(TagRefusal::Id3UnsupportedLegacyTag),
            read(&cat(&[&titled("Old"), &mp3_payload(), &trailer])).refusal
        );
        assert_eq!(
            Some(TagRefusal::Id3UnsupportedLegacyTag),
            read(&cat(&[&mp3_payload(), &trailer])).refusal
        );
    }
}

#[test]
fn a_malformed_tag_keeps_its_own_refusal_whatever_the_trailer() {
    for trailer in [Vec::new(), v1_trailer(), enhanced(), over_stacked()] {
        let file = cat(&[&malformed(), &mp3_payload(), &trailer]);
        assert_eq!(Some(TagRefusal::Id3MalformedFrames), read(&file).refusal);
        assert_eq!(
            TagRefusal::Id3MalformedFrames,
            refusal_of(plan(&file, &title("New")))
        );
    }
}

#[test]
fn an_untagged_file_that_is_not_mpeg_reads_and_plans_as_it_did_without_a_trailer() {
    let riff = cat(&[b"RIFF", &[0; 600]]);
    let alone = read(&riff);
    for trailer in [v1_trailer(), enhanced(), over_stacked()] {
        let file = cat(&[&riff, &trailer]);
        assert_eq!(alone, read(&file));
        assert_eq!(
            TagRefusal::Id3NotTaggable,
            refusal_of(plan(&file, &title("New")))
        );
    }
}

#[test]
fn read_fields_fails_only_for_the_tag_itself_never_for_the_trailer() {
    // The trailer check belongs to the callers, each of which reports it as its own refusal.
    let tagged = cat(&[&titled("Old"), &mp3_payload()]);
    assert_eq!(
        s("Old"),
        id3_tags::read_fields(&tagged, &enhanced())
            .expect("fields")
            .title
    );
    assert_eq!(
        s("Old"),
        id3_tags::read_fields(&tagged, &over_stacked())
            .expect("fields")
            .title
    );
    assert!(id3_tags::read_fields(&cat(&[&malformed(), &mp3_payload()]), &v1_trailer()).is_none());
    assert!(id3_tags::read_fields(&cat(&[b"RIFF", &[0; 12]]), &v1_trailer()).is_none());
}

#[test]
fn a_save_that_changes_nothing_leaves_a_file_with_an_unmigratable_trailer_alone() {
    for trailer in [enhanced(), over_stacked()] {
        assert!(matches!(
            plan(
                &cat(&[&titled("Old"), &mp3_payload(), &trailer]),
                &title("Old")
            ),
            WritePlan::NoChange
        ));
        let clear = TagEdits {
            artist: s(""),
            lyrics: s(""),
            ..TagEdits::default()
        };
        assert!(matches!(
            plan(&cat(&[&mp3_payload(), &trailer]), &clear),
            WritePlan::NoChange
        ));
    }
}

#[test]
fn a_real_edit_on_a_file_with_an_unmigratable_trailer_is_refused_as_legacy() {
    for trailer in [enhanced(), over_stacked()] {
        let tagged = cat(&[&titled("Old"), &mp3_payload(), &trailer]);
        assert_eq!(
            TagRefusal::Id3UnsupportedLegacyTag,
            refusal_of(plan(&tagged, &title("New")))
        );
        assert_eq!(
            TagRefusal::Id3UnsupportedLegacyTag,
            refusal_of(plan(&cat(&[&mp3_payload(), &trailer]), &title("New")))
        );
        assert_eq!(
            None,
            id3_tags::update_tag(&tagged, &title("New"), Id3Version::V2_3)
        );
    }
}
