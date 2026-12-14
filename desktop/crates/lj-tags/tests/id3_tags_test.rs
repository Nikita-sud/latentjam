// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: Id3TagsTest.kt

#[path = "id3a_support/mod.rs"]
mod support;
#[path = "write_c_support/mod.rs"]
mod write_support;

use lj_tags::genre_tags;
use lj_tags::id3_codec;
use lj_tags::id3_model::{Id3Refusal, Id3TagInfo, Id3Version};
use lj_tags::id3_tags;
use lj_tags::id3_text;
use lj_tags::id3v1;
use lj_tags::tag_model::TagEdits;
use support::*;
use write_support::{raw_size_field_of, s, update, update_v};

const VERSIONS: [u8; 2] = [3, 4];

fn read(data: &[u8]) -> Id3TagInfo {
    id3_tags::read(data).expect("tag should parse")
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

fn mp3() -> Vec<u8> {
    mp3_payload(1024)
}

fn title(t: &str) -> TagEdits {
    TagEdits {
        title: s(t),
        ..TagEdits::default()
    }
}

fn year(y: &str) -> TagEdits {
    TagEdits {
        year: s(y),
        ..TagEdits::default()
    }
}

fn edit(file: &[u8], edits: &TagEdits) -> Vec<u8> {
    update(file, edits).expect("the edit should apply")
}

fn first_byte(file: &[u8], id: &str) -> u8 {
    frame_body(file, id).expect("frame")[0]
}

fn contains_run(data: &[u8], run: &[u8]) -> bool {
    data.windows(run.len()).any(|w| w == run)
}

// ---------------------------------------------------------------- text encoding

#[test]
fn existing_utf16_and_utf8_frames_are_read_correctly() {
    let title = "Всё идёт по плану";
    assert_eq!(
        Some(title.to_string()),
        read(&build(3, &[TestFrame::new("TIT2", utf16_body(title))])).title
    );
    assert_eq!(
        Some(title.to_string()),
        read(&build(4, &[TestFrame::new("TIT2", utf8_body(title))])).title
    );
    assert_eq!(
        Some(title.to_string()),
        read(&build(4, &[TestFrame::new("TIT2", utf16be_body(title))])).title
    );
}

// ---------------------------------------------------------------- frame sizes

#[test]
fn frames_longer_than127_bytes_parse_under_both_size_conventions() {
    for major in VERSIONS {
        let file = cat(&[
            &build(
                major,
                &[
                    art_frame(300),
                    TestFrame::new("TIT2", latin1_body("After the art")),
                ],
            ),
            &mp3_payload(1024),
        ]);
        let info = read(&file);
        assert_eq!(ids(&["APIC", "TIT2"]), info.frame_ids, "v2.{major}");
        assert_eq!(Some("After the art".to_string()), info.title, "v2.{major}");
    }
}

#[test]
fn v24_tag_written_with_plain_sizes_is_still_recovered() {
    let file = cat(&[
        &build_with(
            4,
            &[
                TestFrame::new("APIC", vec![1; 300]),
                TestFrame::new("TIT2", latin1_body("Recovered")),
            ],
            BuildOptions {
                sizes: FrameSizes::Plain,
                ..BuildOptions::default()
            },
        ),
        &mp3_payload(1024),
    ]);
    let info = id3_tags::read(&file).expect("plain-sized 2.4 tag should still be readable");
    assert_eq!(ids(&["APIC", "TIT2"]), info.frame_ids);
    assert_eq!(Some("Recovered".to_string()), info.title);
}

// ---------------------------------------------------------------- id3v1 trailer

#[test]
fn stacking_deeper_than_the_cap_is_reported_up_to_the_cap() {
    let audio = mp3_payload(1024);
    let mut file = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("Old"))]),
        &audio,
    ]);
    for _ in 0..id3v1::MAX_STACKED_TRAILERS + 1 {
        file.extend(v1_trailer_default());
    }
    assert_eq!(
        id3v1::MAX_STACKED_TRAILERS * id3v1::TRAILER_SIZE,
        id3v1::trailer_length(&file)
    );
    assert_eq!(
        id3v1::trailer_length(&file),
        id3v1::trailer_length(&file[file.len() - id3v1::MAX_TRAILER_SIZE..]),
        "the tail alone must answer the same as the whole file"
    );
}

// ---------------------------------------------------------------- api shape

#[test]
fn tag_length_reports_zero_for_an_untagged_file_and_null_when_too_short() {
    assert_eq!(Some(0), id3_tags::tag_length(&mp3_payload(1024)));
    assert_eq!(None, id3_tags::tag_length(&[0u8; 2]));
    assert_eq!(None, id3_tags::tag_length(b"ID3"));
}

#[test]
fn refusal_is_null_for_healthy_and_untagged_input() {
    assert_eq!(None, id3_tags::refusal_of(&mp3_payload(1024)));
    assert_eq!(
        None,
        id3_tags::refusal_of(&cat(&[
            &build(3, &[TestFrame::new("TIT2", latin1_body("x"))]),
            &mp3_payload(1024),
        ]))
    );
}

#[test]
fn tag_edits_knows_when_it_is_empty() {
    assert!(TagEdits::default().is_empty());
    assert!(!TagEdits {
        title: Some(String::new()),
        ..TagEdits::default()
    }
    .is_empty());
}

#[test]
fn a_byte_order_mark_before_each_utf16_value_is_not_part_of_the_value() {
    let tag = build(
        4,
        &[
            TestFrame::new("TPE1", utf16_body("Gorillaz\0\u{FEFF}Bootie Brown")),
            TestFrame::new("TCON", utf16_body("Rock\0\u{FEFF}Pop")),
        ],
    );
    assert_eq!(
        vec!["Gorillaz".to_string(), "Bootie Brown".to_string()],
        id3_tags::text_values(&tag, "TPE1")
    );
    assert_eq!(
        Some(vec!["Rock".to_string(), "Pop".to_string()]),
        genre_tags::id3_genres(&tag)
    );
}

// ---------------------------------------------------------------- preservation

#[test]
fn no_op_round_trip_is_byte_identical() {
    for major in VERSIONS {
        let file = cat(&[
            &build_padded(
                major,
                &[
                    TestFrame::new("TIT2", latin1_body("Original")),
                    art_frame(600),
                    comment_frame("ripped 2004"),
                    TestFrame::new(
                        "TXXX",
                        cat(&[
                            &latin1_body("replaygain_track_gain"),
                            &latin1_body("-6.34 dB"),
                        ]),
                    ),
                ],
                64,
            ),
            &mp3(),
        ]);
        let out = update(&file, &TagEdits::default()).expect("v2.{major}");
        assert_eq!(
            file, out,
            "no-op rewrite must not touch a single byte (v2.{major})"
        );
    }
}

#[test]
fn editing_title_leaves_every_other_frame_byte_identical() {
    for major in VERSIONS {
        let art = art_frame(5000);
        let comment = comment_frame("do not lose me");
        let (art_body, comment_body) = (art.body.clone(), comment.body.clone());
        let file = cat(&[
            &build(
                major,
                &[TestFrame::new("TIT2", latin1_body("Old")), art, comment],
            ),
            &mp3(),
        ]);
        let out = edit(&file, &title("New"));
        assert_eq!(
            Some(art_body),
            frame_body(&out, "APIC"),
            "album art (v2.{major})"
        );
        assert_eq!(
            Some(comment_body),
            frame_body(&out, "COMM"),
            "comment (v2.{major})"
        );
        assert_eq!(s("New"), read(&out).title);
    }
}

#[test]
fn unknown_frame_order_is_preserved() {
    let file = cat(&[
        &build(
            3,
            &[
                comment_frame("first"),
                TestFrame::new("TIT2", latin1_body("Old")),
                art_frame(200),
                TestFrame::new("WXXX", latin1_body("http://example.invalid")),
            ],
        ),
        &mp3(),
    ]);
    let out = edit(&file, &title("New"));
    assert_eq!(ids(&["COMM", "TIT2", "APIC", "WXXX"]), read(&out).frame_ids);
}

#[test]
fn duplicate_managed_frames_collapse_into_one() {
    let file = cat(&[
        &build(
            3,
            &[
                TestFrame::new("TIT2", latin1_body("First")),
                art_frame(100),
                TestFrame::new("TIT2", latin1_body("Second")),
            ],
        ),
        &mp3(),
    ]);
    let info = read(&edit(&file, &title("Only")));
    assert_eq!(ids(&["TIT2", "APIC"]), info.frame_ids);
    assert_eq!(s("Only"), info.title);
}

// ---------------------------------------------------------------- text encoding (writes)

#[test]
fn cyrillic_and_japanese_survive_a_write_read_cycle_in_both_versions() {
    let titles = [
        "Кино — Группа крови",
        "君の名は。",
        "初音ミク",
        "Ce seară",
        "Пикник",
    ];
    for major in VERSIONS {
        for text in titles {
            let file = cat(&[
                &build(
                    major,
                    &[
                        TestFrame::new("TIT2", latin1_body("placeholder")),
                        art_frame(300),
                    ],
                ),
                &mp3(),
            ]);
            let out = update(
                &file,
                &TagEdits {
                    title: s(text),
                    artist: s(text),
                    album: s(text),
                    ..TagEdits::default()
                },
            )
            .unwrap_or_else(|| panic!("v2.{major} {text}"));
            let info = read(&out);
            assert_eq!(s(text), info.title, "title v2.{major}");
            assert_eq!(s(text), info.artist, "artist v2.{major}");
            assert_eq!(s(text), info.album, "album v2.{major}");
        }
    }
}

#[test]
fn v23_never_writes_utf8_and_v24_does() {
    let text = "Группа крови";
    let v23 = edit(&cat(&[&build(3, &[]), &mp3()]), &title(text));
    // Encoding 3 (UTF-8) is not a legal ID3v2.3 encoding: a conforming reader
    // decodes those bytes as ISO-8859-1 and the title turns to mojibake.
    assert_eq!(
        id3_text::UTF_16_WITH_BOM,
        first_byte(&v23, "TIT2"),
        "v2.3 non-Latin text must go out as UTF-16"
    );
    let v24 = edit(&cat(&[&build(4, &[]), &mp3()]), &title(text));
    assert_eq!(
        id3_text::UTF_8,
        first_byte(&v24, "TIT2"),
        "v2.4 non-Latin text should go out as UTF-8"
    );
}

#[test]
fn ascii_text_uses_the_compact_latin1_encoding() {
    for major in VERSIONS {
        let out = edit(&cat(&[&build(major, &[]), &mp3()]), &title("Plain Title"));
        assert_eq!(id3_text::ISO_8859_1, first_byte(&out, "TIT2"), "v2.{major}");
        assert_eq!(s("Plain Title"), read(&out).title);
    }
}

#[test]
fn latin1_accents_round_trip_through_the_single_byte_encoding() {
    let text = "Björk — Jóga";
    for major in VERSIONS {
        let out = edit(&cat(&[&build(major, &[]), &mp3()]), &title(text));
        assert_eq!(s(text), read(&out).title, "v2.{major}");
    }
}

#[test]
fn latin1_text_whose_bytes_also_read_as_utf8_goes_out_as_unicode() {
    // "É" and a no-break space are the Latin-1 bytes C9 A0, which are also well-formed UTF-8
    // for "ɠ". The reader takes such encoding-0 bytes as UTF-8, so the writer must not
    // produce them: the save would read back as "LIBERTɠ!" and fail verification.
    let text = "LIBERTÉ\u{A0}!";
    for (major, encoding) in [(3u8, id3_text::UTF_16_WITH_BOM), (4, id3_text::UTF_8)] {
        let out = edit(
            &cat(&[&build(major, &[]), &mp3()]),
            &TagEdits {
                title: s(text),
                lyrics: s(text),
                ..TagEdits::default()
            },
        );
        assert_eq!(encoding, first_byte(&out, "TIT2"), "TIT2 v2.{major}");
        assert_eq!(encoding, first_byte(&out, "USLT"), "USLT v2.{major}");
        assert_eq!(s(text), read(&out).title, "v2.{major}");
    }
    // Latin-1 accents that cannot pass for UTF-8 keep the compact encoding.
    let cafe = edit(&cat(&[&build(3, &[]), &mp3()]), &title("Café Müller"));
    assert_eq!(id3_text::ISO_8859_1, first_byte(&cafe, "TIT2"));
}

#[test]
fn emoji_and_surrogate_pairs_survive() {
    let text = "Song 🎵 Two";
    for major in VERSIONS {
        let out = edit(&cat(&[&build(major, &[]), &mp3()]), &title(text));
        assert_eq!(s(text), read(&out).title, "v2.{major}");
    }
}

// ---------------------------------------------------------------- frame sizes (writes)

#[test]
fn a_rewritten_v24_tag_uses_syncsafe_frame_sizes() {
    let file = cat(&[
        &build_with(
            4,
            &[
                TestFrame::new("APIC", vec![1; 300]),
                TestFrame::new("TIT2", latin1_body("x")),
            ],
            BuildOptions {
                sizes: FrameSizes::Plain,
                ..BuildOptions::default()
            },
        ),
        &mp3(),
    ]);
    let out = edit(&file, &title("y"));
    assert_eq!(
        syncsafe(300).to_vec(),
        raw_size_field_of(&out, "APIC"),
        "the rewrite must repair the size encoding, not copy the wrong one"
    );
    assert_ne!(plain(300).to_vec(), raw_size_field_of(&out, "APIC"));
}

#[test]
fn a_rewritten_v23_tag_uses_plain_frame_sizes() {
    let file = cat(&[
        &build_with(
            3,
            &[
                TestFrame::new("APIC", vec![1; 300]),
                TestFrame::new("TIT2", latin1_body("x")),
            ],
            BuildOptions {
                sizes: FrameSizes::Syncsafe,
                ..BuildOptions::default()
            },
        ),
        &mp3(),
    ]);
    let out = edit(&file, &title("y"));
    assert_eq!(plain(300).to_vec(), raw_size_field_of(&out, "APIC"));
}

#[test]
fn tag_size_field_is_always_syncsafe() {
    for major in VERSIONS {
        let out = edit(
            &cat(&[&build(major, &[art_frame(40_000)]), &mp3()]),
            &title("Big"),
        );
        // Every byte of the tag size field has its high bit clear, in both
        // versions — unlike frame sizes, this one is never plain.
        for (i, byte) in out.iter().enumerate().take(10).skip(6) {
            assert_eq!(0, byte & 0x80, "tag size byte {i} (v2.{major})");
        }
        assert_eq!(
            Some((out.len() - mp3().len()) as i32),
            id3_tags::tag_length(&out)
        );
    }
}

// ---------------------------------------------------------------- growth

#[test]
fn growing_within_padding_keeps_the_tag_footprint() {
    let file = cat(&[
        &build_padded(3, &[TestFrame::new("TIT2", latin1_body("ab"))], 512),
        &mp3(),
    ]);
    let original_tag_length = id3_tags::tag_length(&file).expect("tag") as usize;
    let edits = title("a considerably longer title");
    let update_ = id3_tags::build_update(&file, &edits, Id3Version::V2_3, &[]).expect("update");
    assert!(update_.is_same_length(), "padding should absorb the growth");
    assert_eq!(original_tag_length, update_.tag.len());
    let out = edit(&file, &edits);
    assert_eq!(file.len(), out.len());
    assert_eq!(
        mp3().as_slice(),
        &out[original_tag_length..],
        "audio must not move"
    );
}

#[test]
fn growing_beyond_padding_grows_the_tag_and_keeps_the_audio() {
    let file = cat(&[
        &build_padded(
            3,
            &[TestFrame::new("TIT2", latin1_body("ab")), art_frame(2000)],
            0,
        ),
        &mp3(),
    ]);
    let original_tag_length = id3_tags::tag_length(&file).expect("tag");
    let text = "T".repeat(5000);
    let update_ =
        id3_tags::build_update(&file, &title(&text), Id3Version::V2_3, &[]).expect("update");
    assert!(
        update_.tag.len() > original_tag_length as usize,
        "tag should have grown"
    );
    assert_eq!(original_tag_length, update_.replaced_length);
    let out = edit(&file, &title(&text));
    let info = read(&out);
    assert_eq!(Some(text), info.title);
    assert_eq!(
        mp3().as_slice(),
        &out[info.total_length as usize..],
        "audio must survive intact"
    );
    assert_eq!(Some(art_frame(2000).body), frame_body(&out, "APIC"));
}

#[test]
fn shrinking_keeps_the_footprint_and_pads_the_remainder() {
    let file = cat(&[
        &build_padded(
            3,
            &[TestFrame::new(
                "TIT2",
                latin1_body("a very long title indeed"),
            )],
            0,
        ),
        &mp3(),
    ]);
    let original_tag_length = id3_tags::tag_length(&file).expect("tag") as usize;
    let out = edit(&file, &title("s"));
    assert_eq!(
        file.len(),
        out.len(),
        "a shrunk tag keeps its footprint so the audio never moves"
    );
    assert_eq!(s("s"), read(&out).title);
    assert_eq!(mp3().as_slice(), &out[original_tag_length..]);
}

#[test]
fn a_new_tag_is_created_when_the_file_has_none() {
    let audio = mp3();
    let out = edit(
        &audio,
        &TagEdits {
            title: s("Заголовок"),
            artist: s("Artist"),
            album: s("Album"),
            year: s("2001"),
            ..TagEdits::default()
        },
    );
    let info = read(&out);
    assert_eq!(Id3Version::V2_3, info.version);
    assert_eq!(s("Заголовок"), info.title);
    assert_eq!(s("Artist"), info.artist);
    assert_eq!(s("2001"), info.year);
    assert_eq!(
        audio.as_slice(),
        &out[info.total_length as usize..],
        "audio must be untouched"
    );
    assert_eq!(
        0,
        id3_tags::build_update(&audio, &title("x"), Id3Version::V2_3, &[])
            .expect("update")
            .replaced_length
    );
}

#[test]
fn a_no_op_on_untagged_compatible_audio_is_byte_identical() {
    let audio = mp3();
    assert_eq!(Some(audio.clone()), update(&audio, &TagEdits::default()));
}

#[test]
fn a_new_tag_can_be_created_at_v24_on_request() {
    let out = update_v(&mp3(), &title("君の名は。"), Id3Version::V2_4).expect("update");
    let info = read(&out);
    assert_eq!(Id3Version::V2_4, info.version);
    assert_eq!(s("君の名は。"), info.title);
}

#[test]
fn a_new_tag_can_be_created_on_an_adts_aac_stream() {
    // MPEG-4 AAC-LC, 44.1 kHz, stereo, one 7-byte ADTS frame.
    let adts = cat(&[&[0xFF, 0xF1, 0x50, 0x80, 0x00, 0xFF, 0xFC], &[0; 64]]);
    let out = edit(&adts, &title("AAC title"));
    assert_eq!(s("AAC title"), read(&out).title);
}

// ---------------------------------------------------------------- years

#[test]
fn year_goes_to_tyer_on_v23_and_tdrc_on_v24() {
    let v23 = edit(&cat(&[&build(3, &[]), &mp3()]), &year("2001"));
    assert_eq!(ids(&["TYER"]), read(&v23).frame_ids);
    let v24 = edit(&cat(&[&build(4, &[]), &mp3()]), &year("2001"));
    assert_eq!(ids(&["TDRC"]), read(&v24).frame_ids);
    assert_eq!(s("2001"), read(&v23).year);
    assert_eq!(s("2001"), read(&v24).year);
}

#[test]
fn the_other_versions_year_frame_is_removed_so_they_cannot_disagree() {
    let file = cat(&[
        &build(
            3,
            &[
                TestFrame::new("TYER", latin1_body("1999")),
                TestFrame::new("TDRC", latin1_body("1999-01-01")),
            ],
        ),
        &mp3(),
    ]);
    let info = read(&edit(&file, &year("2001")));
    assert_eq!(ids(&["TYER"]), info.frame_ids);
    assert_eq!(s("2001"), info.year);
}

#[test]
fn a_full_timestamp_is_narrowed_for_tyer_but_kept_for_tdrc() {
    let v23 = edit(&cat(&[&build(3, &[]), &mp3()]), &year("2001-05-03"));
    assert_eq!(
        s("2001"),
        read(&v23).year,
        "TYER is defined as exactly four characters"
    );
    let v24 = edit(&cat(&[&build(4, &[]), &mp3()]), &year("2001-05-03"));
    assert_eq!(s("2001-05-03"), read(&v24).year);
}

// ---------------------------------------------------------------- removal

#[test]
fn an_empty_string_removes_a_frame_and_null_leaves_it_alone() {
    let file = cat(&[
        &build(
            3,
            &[
                TestFrame::new("TIT2", latin1_body("Title")),
                TestFrame::new("TPE1", latin1_body("Artist")),
                art_frame(100),
            ],
        ),
        &mp3(),
    ]);
    let cleared = read(&edit(&file, &title("")));
    assert_eq!(
        ids(&["TPE1", "APIC"]),
        cleared.frame_ids,
        "an empty edit removes the frame"
    );
    assert_eq!(None, cleared.title);
    assert_eq!(
        s("Artist"),
        cleared.artist,
        "an untouched field must survive"
    );
    let untouched = read(&edit(&file, &TagEdits::default()));
    assert_eq!(ids(&["TIT2", "TPE1", "APIC"]), untouched.frame_ids);
}

#[test]
fn a_v24_genre_with_several_values_keeps_them_separate_when_edited() {
    let file = cat(&[
        &build(
            4,
            &[
                TestFrame::new("TPE1", utf8_body("A\0B")),
                TestFrame::new("TCON", utf8_body("Rock\0Pop")),
            ],
        ),
        &mp3(),
    ]);
    assert_eq!(s("Rock; Pop"), read(&file).genre);
    let edited = edit(
        &file,
        &TagEdits {
            artist: s("A; Имя"),
            genre: s("Rock; Pop; Indie"),
            ..TagEdits::default()
        },
    );
    let tag = read(&edited);
    assert_eq!(s("Rock; Pop; Indie"), tag.genre);
    assert_eq!(s("A; Имя"), tag.artist);
    // Three genres with a NUL between them, not one text with semicolons; the artist is one text.
    assert!(contains_run(&edited, "Rock\0Pop\0Indie".as_bytes()));
    assert!(contains_run(&edited, "A; Имя".as_bytes()));
    // Typed any other way it is one text, as before, and so is a single name.
    let typed = edit(
        &file,
        &TagEdits {
            genre: s("Rock;Pop"),
            artist: s("Solo"),
            ..TagEdits::default()
        },
    );
    assert_eq!(s("Rock;Pop"), read(&typed).genre);
    assert_eq!(s("Solo"), read(&typed).artist);
}

#[test]
fn a_frame_with_one_value_and_every_v23_frame_is_written_as_typed() {
    let genre = |g: &str| TagEdits {
        genre: s(g),
        ..TagEdits::default()
    };
    let one = cat(&[
        &build(4, &[TestFrame::new("TCON", utf8_body("Rock"))]),
        &mp3(),
    ]);
    let edited_one = edit(&one, &genre("Rock; Pop"));
    assert!(contains_run(&edited_one, b"Rock; Pop"));
    let old = cat(&[
        &build(3, &[TestFrame::new("TCON", latin1_body("Rock\0Pop"))]),
        &mp3(),
    ]);
    let edited_old = edit(&old, &genre("Rock; Pop; Indie"));
    assert!(contains_run(&edited_old, b"Rock; Pop; Indie"));
    assert_eq!(s("Rock; Pop; Indie"), read(&edited_old).genre);
}

// ---------------------------------------------------------------- refusals

#[test]
fn a_truncated_tag_is_refused_rather_than_guessed_at() {
    let file = cat(&[&build(3, &[art_frame(4000)]), &mp3()]);
    let short = &file[..200];
    assert_eq!(None, update(short, &title("x")));
    assert_eq!(Some(Id3Refusal::Truncated), id3_tags::refusal_of(short));
    assert!(id3_tags::read(short).is_none());
}

#[test]
fn a_tag_whose_frames_do_not_add_up_is_refused_wholesale() {
    // Garbage where a frame header should be. Stopping here and keeping the
    // frames read so far would silently delete the album art on write.
    let junk = [0x7Fu8; 40];
    let mut body = b"TIT2".to_vec();
    body.extend_from_slice(&plain(4));
    body.push(0);
    body.push(0);
    body.extend(latin1_body("ok").into_iter().take(4));
    body.extend_from_slice(&junk);
    let mut tag = vec![b'I', b'D', b'3', 3, 0, 0];
    tag.extend_from_slice(&syncsafe(body.len() as i32));
    tag.extend_from_slice(&body);
    let file = cat(&[&tag, &mp3()]);
    assert_eq!(None, update(&file, &title("x")));
    assert_eq!(
        Some(Id3Refusal::MalformedFrames),
        id3_tags::refusal_of(&file)
    );
}

#[test]
fn non_zero_bytes_after_the_frames_are_refused_not_treated_as_padding() {
    let frames = [TestFrame::new("TIT2", latin1_body("Title"))];
    let mut poisoned = build_padded(3, &frames, 32);
    let at = poisoned.len() - 5;
    poisoned[at] = 0x41; // a stray byte inside what claims to be padding
    let file = cat(&[&poisoned, &mp3()]);
    assert_eq!(
        Some(Id3Refusal::MalformedFrames),
        id3_tags::refusal_of(&file)
    );
    assert_eq!(None, update(&file, &title("x")));
}

#[test]
fn a_tag_body_that_starts_with_padding_but_is_not_clean_is_refused() {
    // The frame walk's very first step has no preceding frame to bound it,
    // so this is the only path where the padding check itself is what stands
    // between a damaged tag and a rewrite that drops whatever follows.
    let mut poisoned = build_padded(3, &[], 32);
    let at = poisoned.len() - 5;
    poisoned[at] = 0x41;
    let file = cat(&[&poisoned, &mp3()]);
    assert_eq!(
        Some(Id3Refusal::MalformedFrames),
        id3_tags::refusal_of(&file)
    );
    assert_eq!(None, update(&file, &title("x")));
    // Clean padding with no frames at all is perfectly legal, though.
    let clean = cat(&[&build_padded(3, &[], 32), &mp3()]);
    assert_eq!(None, id3_tags::refusal_of(&clean));
    assert_eq!(s("x"), read(&edit(&clean, &title("x"))).title);
}

#[test]
fn a_tag_body_too_short_to_hold_a_frame_header_must_still_be_clean() {
    // Fewer than ten bytes left and none of them zero: not a frame, not
    // padding, so the tag is not something this codec can account for.
    let junk = [0x41u8, 0x42, 0x43, 0x44];
    let mut tag = vec![b'I', b'D', b'3', 3, 0, 0];
    tag.extend_from_slice(&syncsafe(junk.len() as i32));
    tag.extend_from_slice(&junk);
    let file = cat(&[&tag, &mp3()]);
    assert_eq!(
        Some(Id3Refusal::MalformedFrames),
        id3_tags::refusal_of(&file)
    );
    assert_eq!(None, update(&file, &title("x")));
}

#[test]
fn unsynchronised_tags_are_refused_rather_than_mangled() {
    let file = cat(&[
        &build_with(
            3,
            &[TestFrame::new("TIT2", latin1_body("Title")), art_frame(300)],
            BuildOptions {
                header_flags: 0x80,
                ..BuildOptions::default()
            },
        ),
        &mp3(),
    ]);
    assert_eq!(
        Some(Id3Refusal::Unsynchronised),
        id3_tags::refusal_of(&file)
    );
    assert_eq!(
        None,
        update(&file, &title("x")),
        "refusing is correct; mangling is not"
    );
}

#[test]
fn id3v22_and_future_versions_are_refused() {
    for major in [2u8, 5] {
        let file = cat(&[
            &build(major, &[TestFrame::new("TIT2", latin1_body("x"))]),
            &mp3(),
        ]);
        assert_eq!(
            Some(Id3Refusal::UnsupportedVersion),
            id3_tags::refusal_of(&file),
            "v2.{major}"
        );
        assert_eq!(None, update(&file, &title("y")), "v2.{major}");
    }
}

#[test]
fn unknown_header_flags_are_refused() {
    let file = cat(&[
        &build_with(
            3,
            &[TestFrame::new("TIT2", latin1_body("x"))],
            BuildOptions {
                header_flags: 0x08,
                ..BuildOptions::default()
            },
        ),
        &mp3(),
    ]);
    assert_eq!(
        Some(Id3Refusal::UnknownHeaderFlags),
        id3_tags::refusal_of(&file)
    );
    assert_eq!(None, update(&file, &title("y")));
}

#[test]
fn foreign_containers_never_get_an_id3_tag_stapled_on() {
    let flac = cat(&[b"fLaC", &[7; 500]]);
    let ogg = cat(&[b"OggS", &[7; 500]]);
    let wav = cat(&[b"RIFF", &[7; 500]]);
    let m4a = cat(&[&[0; 4], b"ftyp", &[7; 500]]);
    for data in [flac, ogg, wav, m4a] {
        assert_eq!(
            None,
            update(&data, &title("x")),
            "{}",
            String::from_utf8_lossy(&data[..4])
        );
    }
}

#[test]
fn arbitrary_untagged_bytes_are_refused_even_without_a_known_container_magic() {
    let unknown = cat(&[b"not-a-known-container", &[7; 500]]);
    assert_eq!(None, update(&unknown, &title("x")));
}

#[test]
fn malformed_mpeg_sync_words_are_not_enough_to_authorize_prepending() {
    let reserved_version = cat(&[&[0xFF, 0xEB, 0x90, 0x00], &[0; 100]]);
    let invalid_bitrate = cat(&[&[0xFF, 0xFB, 0xF0, 0x00], &[0; 100]]);
    assert_eq!(None, update(&reserved_version, &title("x")));
    assert_eq!(None, update(&invalid_bitrate, &title("x")));
}

#[test]
fn empty_and_tiny_inputs_are_refused_not_crashed() {
    for data in [Vec::new(), vec![0u8], vec![b'I'; 3]] {
        assert_eq!(None, update(&data, &title("x")));
    }
}

#[test]
fn every_truncation_of_a_real_tag_is_handled_without_throwing() {
    // The reader must survive arbitrary garbage: a file can be truncated
    // anywhere, and a tag editor that throws mid-scan is a crashed app.
    let file = cat(&[
        &build_padded(
            4,
            &[
                TestFrame::new("TIT2", utf8_body("Название")),
                art_frame(900),
                comment_frame("hi"),
            ],
            16,
        ),
        &mp3_payload(64),
    ]);
    for length in 0..=file.len() {
        let prefix = &file[..length];
        let _ = id3_tags::read(prefix);
        let _ = id3_tags::tag_length(prefix);
        let _ = id3_tags::refusal_of(prefix);
        // Whatever comes back must itself be a readable tag.
        if let Some(out) = update(prefix, &title("T")) {
            assert!(
                id3_tags::read(&out).is_some(),
                "output at truncation {length}"
            );
        }
    }
}

#[test]
fn corrupted_bytes_anywhere_never_produce_garbage_output() {
    let file = cat(&[
        &build_padded(
            3,
            &[TestFrame::new("TIT2", latin1_body("Title")), art_frame(400)],
            8,
        ),
        &mp3_payload(32),
    ]);
    for index in (0..file.len()).step_by(7) {
        for value in [0x00u8, 0x01, 0x7F, 0x80, 0xFF] {
            let mut mutated = file.clone();
            mutated[index] = value;
            if let Some(out) = update(&mutated, &title("T")) {
                let info =
                    id3_tags::read(&out).unwrap_or_else(|| panic!("index {index} value {value}"));
                assert_eq!(s("T"), info.title, "index {index} value {value}");
            }
        }
    }
}

// ---------------------------------------------------------------- exotic headers

#[test]
fn a_v23_extended_header_is_skipped_and_dropped() {
    // 2.3: a plain big-endian size that excludes its own four bytes.
    let ext = cat(&[&plain(6), &[0, 0], &plain(0)]);
    let file = cat(&[
        &build_with(
            3,
            &[TestFrame::new("TIT2", latin1_body("Old")), art_frame(300)],
            BuildOptions {
                header_flags: 0x40,
                extended_header: Some(ext),
                ..BuildOptions::default()
            },
        ),
        &mp3(),
    ]);
    let info = id3_tags::read(&file).expect("extended header should not defeat the parse");
    assert_eq!(ids(&["TIT2", "APIC"]), info.frame_ids);
    let out = edit(&file, &title("New"));
    assert_eq!(
        0,
        out[5] & 0x40,
        "the rewritten tag declares no extended header"
    );
    assert_eq!(s("New"), read(&out).title);
    assert_eq!(Some(art_frame(300).body), frame_body(&out, "APIC"));
}

#[test]
fn a_v24_extended_header_is_skipped_and_dropped() {
    // 2.4: a syncsafe size that includes its own four bytes.
    let ext = cat(&[&syncsafe(6), &[1, 0]]);
    let file = cat(&[
        &build_with(
            4,
            &[TestFrame::new("TIT2", utf8_body("Old")), art_frame(300)],
            BuildOptions {
                header_flags: 0x40,
                extended_header: Some(ext),
                ..BuildOptions::default()
            },
        ),
        &mp3(),
    ]);
    assert_eq!(ids(&["TIT2", "APIC"]), read(&file).frame_ids);
    let out = edit(&file, &title("New"));
    assert_eq!(0, out[5] & 0x40);
    assert_eq!(Some(art_frame(300).body), frame_body(&out, "APIC"));
}

#[test]
fn a_no_op_preserves_extended_headers_and_footers_byte_for_byte() {
    let v23_extended = cat(&[&plain(6), &[0, 0], &plain(0)]);
    let with_extended_header = cat(&[
        &build_with(
            3,
            &[TestFrame::new("TIT2", latin1_body("Old")), art_frame(64)],
            BuildOptions {
                header_flags: 0x40,
                extended_header: Some(v23_extended),
                padding: 17,
                ..BuildOptions::default()
            },
        ),
        &mp3(),
    ]);
    let with_footer = cat(&[
        &build_with(
            4,
            &[TestFrame::new("TIT2", utf8_body("Old")), art_frame(64)],
            BuildOptions {
                with_footer: true,
                padding: 17,
                ..BuildOptions::default()
            },
        ),
        &mp3(),
    ]);
    for file in [with_extended_header, with_footer] {
        assert_eq!(Some(file.clone()), update(&file, &TagEdits::default()));
    }
}

#[test]
fn an_implausible_extended_header_is_refused() {
    let ext = cat(&[&plain(9999), &[0, 0]]);
    let file = cat(&[
        &build_with(
            3,
            &[TestFrame::new("TIT2", latin1_body("x"))],
            BuildOptions {
                header_flags: 0x40,
                extended_header: Some(ext),
                ..BuildOptions::default()
            },
        ),
        &mp3(),
    ]);
    assert_eq!(
        Some(Id3Refusal::BadExtendedHeader),
        id3_tags::refusal_of(&file)
    );
    assert_eq!(None, update(&file, &title("y")));
}

#[test]
fn a_v24_footer_is_accounted_for_so_the_audio_is_not_clipped() {
    let audio = mp3();
    let file = cat(&[
        &build_with(
            4,
            &[TestFrame::new("TIT2", utf8_body("Old")), art_frame(200)],
            BuildOptions {
                with_footer: true,
                ..BuildOptions::default()
            },
        ),
        &audio,
    ]);
    let tag_length = id3_tags::tag_length(&file).expect("tag length");
    assert_eq!(
        (file.len() - audio.len()) as i32,
        tag_length,
        "the footer counts towards the tag length"
    );
    let out = edit(&file, &title("New"));
    let info = read(&out);
    assert_eq!(s("New"), info.title);
    assert_eq!(
        audio.as_slice(),
        &out[info.total_length as usize..],
        "audio must not be clipped or doubled"
    );
    assert_eq!(0, out[5] & 0x10, "the rewritten tag declares no footer");
}

#[test]
fn a_v24_footer_flag_without_a_footer_is_refused_instead_of_deleting_audio() {
    let mut tag = build(4, &[TestFrame::new("TIT2", utf8_body("Old"))]);
    tag[5] |= 0x10;
    let audio = mp3();
    let file = cat(&[&tag, &audio]);
    assert_eq!(
        Some(tag.len() as i32 + id3_codec::FOOTER_SIZE),
        id3_tags::tag_length(&file)
    );
    assert_eq!(Some(Id3Refusal::BadFooter), id3_tags::refusal_of(&file));
    assert_eq!(None, update(&file, &title("New")));
    assert_eq!(audio.as_slice(), &file[tag.len()..]);
}

#[test]
fn an_inconsistent_v24_footer_is_refused() {
    let file = cat(&[
        &build_with(
            4,
            &[TestFrame::new("TIT2", utf8_body("Old"))],
            BuildOptions {
                with_footer: true,
                ..BuildOptions::default()
            },
        ),
        &mp3(),
    ]);
    let footer =
        (id3_tags::tag_length(&file).expect("tag length") - id3_codec::FOOTER_SIZE) as usize;
    let mut corrupt = file.clone();
    corrupt[footer + 9] ^= 1;
    assert_eq!(Some(Id3Refusal::BadFooter), id3_tags::refusal_of(&corrupt));
    assert_eq!(
        None,
        update(
            &corrupt,
            &TagEdits {
                artist: s("New"),
                ..TagEdits::default()
            }
        )
    );
}

// ---------------------------------------------------------------- id3v1 trailer (writes)

#[test]
fn an_edit_that_changes_something_removes_the_id3v1_trailer() {
    for major in VERSIONS {
        let audio = mp3();
        let file = cat(&[
            &build(
                major,
                &[TestFrame::new("TIT2", latin1_body("Old")), art_frame(200)],
            ),
            &audio,
            &v1_trailer_default(),
        ]);
        let out = update(&file, &title("New")).expect("v2.{major}");
        let info = read(&out);
        assert_eq!(s("New"), info.title, "v2.{major}");
        assert_eq!(
            0,
            id3v1::trailer_length(&out),
            "the stale v1 trailer must be gone (v2.{major})"
        );
        assert_eq!(
            audio.as_slice(),
            &out[info.total_length as usize..],
            "only the trailer goes — the audio is untouched (v2.{major})"
        );
    }
}

#[test]
fn a_no_op_edit_leaves_the_id3v1_trailer_exactly_where_it_was() {
    let file = cat(&[
        &build_padded(
            3,
            &[TestFrame::new("TIT2", latin1_body("Old")), art_frame(200)],
            64,
        ),
        &mp3(),
        &v1_trailer_default(),
    ]);
    let out = edit(&file, &TagEdits::default());
    assert_eq!(file, out, "a no-op rewrite must stay usable as a probe");
    assert_eq!(id3v1::TRAILER_SIZE, id3v1::trailer_length(&out));
}

#[test]
fn an_enhanced_trailer_is_refused_until_its_extra_fields_can_be_preserved() {
    let file = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("Old"))]),
        &mp3(),
        &v1_extended_trailer(),
        &v1_trailer_default(),
    ]);
    let artist = TagEdits {
        artist: s("New"),
        ..TagEdits::default()
    };
    assert_eq!(None, update(&file, &artist));
    assert_eq!(Some(file.clone()), update(&file, &TagEdits::default()));
}

#[test]
fn stacked_id3v1_trailers_all_go_together() {
    // A tagger that appends a block without removing the old one. Only the
    // last is ever read, so removing just that one promotes an older lie.
    let audio = mp3();
    let file = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("Old"))]),
        &audio,
        &v1_trailer("Older", "Older artist", "Old v1 album", "1999", "", 17),
        &v1_trailer("Newer", "Newer artist", "Old v1 album", "1999", "", 17),
    ]);
    assert_eq!(2 * id3v1::TRAILER_SIZE, id3v1::trailer_length(&file));
    let out = edit(&file, &title("New"));
    let info = read(&out);
    assert_eq!(0, id3v1::trailer_length(&out));
    assert_eq!(audio.as_slice(), &out[info.total_length as usize..]);
}

#[test]
fn a_tag_plus_block_with_no_trailer_behind_it_is_not_touched() {
    let audio = mp3();
    let orphan = v1_extended_trailer();
    let file = cat(&[
        &build(3, &[TestFrame::new("TIT2", latin1_body("Old"))]),
        &audio,
        &orphan,
    ]);
    // Found only by counting back from a `TAG` block, so without one there is
    // nothing here this codec claims to recognise.
    assert_eq!(0, id3v1::trailer_length(&file));
    let out = edit(&file, &title("New"));
    let info = read(&out);
    assert_eq!(cat(&[&audio, &orphan]), out[info.total_length as usize..]);
}

#[test]
fn a_file_with_only_an_id3v1_trailer_gains_a_v2_tag_and_loses_the_v1() {
    let audio = mp3();
    let file = cat(&[
        &audio,
        &v1_trailer("Only v1", "Old v1 artist", "Old v1 album", "1999", "", 17),
    ]);
    let out = edit(&file, &title("Fresh"));
    let info = read(&out);
    assert_eq!(s("Fresh"), info.title);
    assert_eq!(0, id3v1::trailer_length(&out));
    assert_eq!(audio.as_slice(), &out[info.total_length as usize..]);
}

#[test]
fn a_trailer_that_would_overlap_the_tag_is_ignored_rather_than_cut_audio() {
    // Almost all tag, and `TAG` falls 128 bytes from the end by coincidence —
    // inside the tag's own frame data, not after the audio.
    let tag = build(3, &[TestFrame::new("TXXX", vec![1; 300])]);
    let audio = mp3_payload(60);
    let mut file = cat(&[&tag, &audio]);
    let at = file.len() - id3v1::TRAILER_SIZE;
    assert!(
        (id3_codec::HEADER_SIZE as usize..tag.len()).contains(&at),
        "fixture must put the match inside the tag"
    );
    file[at..at + 3].copy_from_slice(b"TAG");
    assert_eq!(
        id3v1::TRAILER_SIZE,
        id3v1::trailer_length(&file),
        "the coincidence does look like a trailer"
    );
    let out = edit(&file, &title("New"));
    let info = read(&out);
    assert_eq!(
        &file[tag.len()..],
        &out[info.total_length as usize..],
        "no audio may be cut on the strength of three bytes"
    );
    let frame_start = (id3_codec::HEADER_SIZE + id3_codec::FRAME_HEADER_SIZE) as usize;
    assert_eq!(
        Some(file[frame_start..tag.len()].to_vec()),
        frame_body(&out, "TXXX"),
        "and the frame those bytes really belong to is intact"
    );
}

#[test]
fn the_streaming_path_drops_the_same_trailer_as_a_whole_file_rewrite() {
    let audio = mp3();
    let file = cat(&[
        &build(
            3,
            &[TestFrame::new("TIT2", latin1_body("Old")), art_frame(300)],
        ),
        &audio,
        &v1_trailer_default(),
    ]);
    let edits = title("New");
    // What a streaming caller does at both ends: header, then exactly the
    // tag, then just enough of the tail to know where to stop.
    let tag_length = id3_tags::tag_length(&file[..id3_codec::HEADER_SIZE as usize])
        .expect("tag length") as usize;
    let tail = &file[file.len() - id3v1::MAX_TRAILER_SIZE..];
    let update_ = id3_tags::build_update(&file[..tag_length], &edits, Id3Version::V2_3, tail)
        .expect("update");
    assert_eq!(
        id3v1::TRAILER_SIZE,
        id3_tags::dropped_trailer_length(tail, &edits)
    );
    assert_eq!(
        0,
        id3_tags::dropped_trailer_length(tail, &TagEdits::default()),
        "nothing changed, nothing went stale"
    );
    let rebuilt = cat(&[
        &update_.tag,
        &file[update_.replaced_length as usize
            ..file.len() - id3_tags::dropped_trailer_length(tail, &edits)],
    ]);
    assert_eq!(update(&file, &edits), Some(rebuilt));
}

// ---------------------------------------------------------------- api shape (writes)

#[test]
fn build_update_works_from_the_leading_bytes_alone() {
    let audio = mp3();
    let file = cat(&[
        &build(
            3,
            &[TestFrame::new("TIT2", latin1_body("Old")), art_frame(300)],
        ),
        &audio,
    ]);
    // What a streaming caller does: read the header, ask how long the tag
    // is, read exactly that much, and never load the audio at all.
    let header = &file[..id3_codec::HEADER_SIZE as usize];
    let tag_length = id3_tags::tag_length(header).expect("tag length");
    let prefix = &file[..tag_length as usize];
    let update_ =
        id3_tags::build_update(prefix, &title("New"), Id3Version::V2_3, &[]).expect("update");
    assert_eq!(tag_length, update_.replaced_length);
    let rebuilt = cat(&[&update_.tag, &file[update_.replaced_length as usize..]]);
    assert_eq!(update(&file, &title("New")), Some(rebuilt.clone()));
    assert_eq!(audio.as_slice(), &rebuilt[update_.tag.len()..]);
}
