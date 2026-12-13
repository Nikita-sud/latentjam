// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: GenreTagsTest.kt

use std::time::Instant;

use lj_tags::genre_tags::{self, ByteSource};

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn split(raw: &str) -> Vec<String> {
    genre_tags::split(Some(raw))
}

// ------------------------------------------------------------------ split

#[test]
fn split_keeps_multi_word_genres_whole() {
    assert_eq!(
        strings(&[
            "Electronic",
            "Rock",
            "Trip Hop",
            "Alternative Rock",
            "Hip Hop"
        ]),
        split("Electronic; Rock; Trip Hop; Alternative Rock; Hip Hop"),
    );
}

#[test]
fn split_handles_slash_comma_and_nul_joins() {
    assert_eq!(strings(&["Pop", "Rock"]), split("Pop/Rock"));
    assert_eq!(strings(&["Disco", "Funk"]), split("Disco, Funk"));
    assert_eq!(strings(&["Rock", "Pop"]), split("Rock\u{0}Pop"));
    // A space is NOT a separator: multi-word genres are one value.
    assert_eq!(strings(&["Phonk Drift"]), split("Phonk Drift"));
}

#[test]
fn split_expands_id3_numeric_references() {
    // ID3v2.3 wrote genre references as "(nn)" runs, optionally with refinement text.
    assert_eq!(strings(&["Rock", "Disco"]), split("(17)(4)"));
    assert_eq!(strings(&["Metal", "Doom"]), split("(9)Doom"));
    // A bare v1 index as the whole value.
    assert_eq!(strings(&["Trip-Hop"]), split("27"));
}

#[test]
fn split_drops_junk_and_deduplicates() {
    assert_eq!(Vec::<String>::new(), split("<unknown>"));
    assert_eq!(Vec::<String>::new(), split("   "));
    assert_eq!(strings(&["Rock"]), split("Rock; rock; ROCK"));
    // An out-of-table reference contributes nothing rather than a number.
    assert_eq!(strings(&["Rock"]), split("(17)(199)"));
}

#[test]
fn canonical_round_trips_through_split() {
    let genres = strings(&["Electronic", "Trip Hop"]);
    assert_eq!(
        genres,
        genre_tags::split(genre_tags::canonical(&genres).as_deref())
    );
    assert_eq!(None, genre_tags::canonical(&[]));
}

// ------------------------------------------------------------------- flac

struct ArraySource {
    bytes: Vec<u8>,
    position: i64,
}

impl ArraySource {
    fn new(bytes: Vec<u8>) -> ArraySource {
        ArraySource { bytes, position: 0 }
    }
}

impl ByteSource for ArraySource {
    fn read(&mut self, count: i64) -> Option<Vec<u8>> {
        if self.position + count > self.bytes.len() as i64 {
            return None;
        }
        let out = self.bytes[self.position as usize..(self.position + count) as usize].to_vec();
        self.position += count;
        Some(out)
    }

    fn read_up_to(&mut self, count: i64) -> Vec<u8> {
        let end = (self.bytes.len() as i64).min(self.position + count);
        let out = self.bytes[self.position as usize..end as usize].to_vec();
        self.position = end;
        out
    }

    fn skip(&mut self, count: i64) -> bool {
        if self.position + count > self.bytes.len() as i64 {
            return false;
        }
        self.position += count;
        true
    }
}

fn le_u32(value: usize) -> [u8; 4] {
    (value as u32).to_le_bytes()
}

fn vorbis_comment(vendor: &str, comments: &[&str]) -> Vec<u8> {
    let mut body = le_u32(vendor.len()).to_vec();
    body.extend_from_slice(vendor.as_bytes());
    body.extend_from_slice(&le_u32(comments.len()));
    for comment in comments {
        body.extend_from_slice(&le_u32(comment.len()));
        body.extend_from_slice(comment.as_bytes());
    }
    body
}

fn flac_file(blocks: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"fLaC".to_vec();
    for (index, (kind, body)) in blocks.iter().enumerate() {
        let last = if index == blocks.len() - 1 { 0x80 } else { 0 };
        let size = body.len();
        out.extend_from_slice(&[
            last | kind,
            (size >> 16) as u8,
            (size >> 8) as u8,
            size as u8,
        ]);
        out.extend_from_slice(body);
    }
    out
}

#[test]
fn flac_reads_every_genre_field_past_other_blocks() {
    // The shape of the real bug report: STREAMINFO, a fat PICTURE block, then a Vorbis
    // comment carrying five separate GENRE fields.
    let file = flac_file(&[
        (0, vec![0u8; 34]),
        (6, vec![0x7Fu8; 4096]),
        (
            4,
            vorbis_comment(
                "reference libFLAC",
                &[
                    "TITLE=Dirty Harry",
                    "GENRE=Electronic",
                    "GENRE=Rock",
                    "GENRE=Trip Hop",
                    "GENRE=Alternative Rock",
                    "GENRE=Hip Hop",
                    "ARTIST=Gorillaz",
                ],
            ),
        ),
    ]);
    assert_eq!(
        Some(strings(&[
            "Electronic",
            "Rock",
            "Trip Hop",
            "Alternative Rock",
            "Hip Hop"
        ])),
        genre_tags::flac_genres(&mut ArraySource::new(file)),
    );
}

#[test]
fn flac_without_comment_block_or_magic_declines() {
    assert_eq!(
        None,
        genre_tags::flac_genres(&mut ArraySource::new(flac_file(&[(0, vec![0u8; 34])])))
    );
    assert_eq!(
        None,
        genre_tags::flac_genres(&mut ArraySource::new(b"ID3junk".to_vec()))
    );
}

/// Counts the reads and skips a walk makes.
struct CountingSource {
    inner: ArraySource,
    calls: usize,
}

impl ByteSource for CountingSource {
    fn read(&mut self, count: i64) -> Option<Vec<u8>> {
        self.calls += 1;
        self.inner.read(count)
    }

    fn read_up_to(&mut self, count: i64) -> Vec<u8> {
        self.calls += 1;
        self.inner.read_up_to(count)
    }

    fn skip(&mut self, count: i64) -> bool {
        self.calls += 1;
        self.inner.skip(count)
    }
}

#[test]
fn a_flac_block_chain_that_runs_into_zeros_is_left_after_a_few_reads() {
    // STREAMINFO not marked last, then a megabyte of zeros: every four of them read as one more
    // empty STREAMINFO block, and the walk used to go on to the end of the file.
    let mut file = b"fLaC".to_vec();
    file.extend_from_slice(&[0, 0, 0, 34]);
    file.extend(vec![0u8; 34]);
    file.extend(vec![0u8; 1 << 20]);
    let mut source = CountingSource {
        inner: ArraySource::new(file),
        calls: 0,
    };
    assert_eq!(None, genre_tags::embedded_comments_stream(&mut source));
    assert!(source.calls < 16, "{} reads", source.calls);
}

#[test]
fn a_flac_file_must_open_with_its_stream_info_and_hold_no_invalid_block() {
    let comment = vorbis_comment("v", &["GENRE=Rock"]);
    let genres = |blocks: &[(u8, Vec<u8>)]| {
        genre_tags::flac_genres(&mut ArraySource::new(flac_file(blocks)))
    };
    // The comment block first: not a FLAC stream.
    assert_eq!(None, genres(&[(4, comment.clone())]));
    // STREAMINFO of another length, a second STREAMINFO, and the invalid block type 127.
    assert_eq!(None, genres(&[(0, vec![0u8; 30]), (4, comment.clone())]));
    assert_eq!(
        None,
        genres(&[(0, vec![0u8; 34]), (0, vec![0u8; 34]), (4, comment.clone())])
    );
    assert_eq!(
        None,
        genres(&[
            (0, vec![0u8; 34]),
            (127, vec![0u8; 8]),
            (4, comment.clone())
        ])
    );
    assert_eq!(
        Some(strings(&["Rock"])),
        genres(&[(0, vec![0u8; 34]), (4, comment)])
    );
}

#[test]
fn flac_truncated_mid_block_declines_rather_than_misreads() {
    let comment = vorbis_comment("v", &["GENRE=Rock", "GENRE=Pop"]);
    let file = flac_file(&[(0, vec![0u8; 34]), (4, comment)]);
    // The block header claims more bytes than the file holds: a corrupt file, declined.
    let cut = file[..file.len() - 3].to_vec();
    assert_eq!(None, genre_tags::flac_genres(&mut ArraySource::new(cut)));
}

#[test]
fn a_comment_truncated_inside_its_body_keeps_what_was_read() {
    // The ogg path parses whatever prefix arrived: values completed before the cut survive.
    let comment = vorbis_comment("libopus", &["GENRE=Rock", "GENRE=Pop"]);
    let mut prefix = b"OggS".to_vec();
    prefix.extend(vec![0u8; 20]);
    prefix.extend_from_slice(b"OpusTags");
    prefix.extend(comment);
    let cut = &prefix[..prefix.len() - 3];
    assert_eq!(Some(strings(&["Rock"])), genre_tags::ogg_genres(cut));
}

// -------------------------------------------------------------------- ogg

#[test]
fn ogg_opus_comment_is_found() {
    let comment = vorbis_comment("libopus", &["GENRE=Ambient", "GENRE=Drone"]);
    let mut prefix = b"OggS".to_vec();
    prefix.extend(vec![0u8; 60]);
    prefix.extend_from_slice(b"OpusTags");
    prefix.extend(comment);
    assert_eq!(
        Some(strings(&["Ambient", "Drone"])),
        genre_tags::ogg_genres(&prefix)
    );
}

#[test]
fn non_ogg_prefix_declines() {
    assert_eq!(None, genre_tags::ogg_genres(b"fLaC...."));
}

#[test]
fn a_run_of_opening_brackets_is_read_in_one_pass() {
    // Each "(" looked for its ")" to the end of the string: a genre field of a megabyte of
    // brackets held the scan for hours.
    let started = Instant::now();
    assert_eq!(Vec::<String>::new(), split(&"(".repeat(400_000)));
    assert_eq!(strings(&["Rock"]), split(&("(".repeat(200_000) + "17)")));
    assert!(
        started.elapsed().as_millis() < 3_000,
        "took {:?}",
        started.elapsed()
    );
    // References still read as they did.
    assert_eq!(strings(&["Rock", "Custom"]), split("(17)Custom"));
    assert_eq!(strings(&["(Live) Jazz"]), split("(Live) Jazz"));
    // A number the list does not have is still a reference to nothing, however many digits it has.
    assert_eq!(strings(&["Indie"]), split("(2010)Indie"));
    assert_eq!(strings(&["Rock"]), split("(0017)"));
    assert_eq!(strings(&["Rock"]), split("(+17)"));
    assert_eq!(Vec::<String>::new(), split("(1234)"));
    assert_eq!(strings(&["(17"]), split("(17"));
}
