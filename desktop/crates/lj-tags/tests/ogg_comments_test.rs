// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! What an Ogg file says of itself, read wherever in its header it lies.

#[path = "xiph_support/mod.rs"]
mod xiph;

use std::cell::Cell;

use lj_tags::{read_facts, read_lyrics, ByteArraySource, RandomAccessSource};
use xiph::ogg::{lacing_of, serialize, HEADER_SIZE};
use xiph::ogg_fixtures::{self, SERIAL};

const TAGS: [(&str, &str); 5] = [
    ("GENRE", "Jazz"),
    ("ORIGINALDATE", "1973-05-01"),
    ("LANGUAGE", "rus"),
    ("ALBUM", "Words"),
    ("LYRICS", "one line\nanother line"),
];

/// The tags behind a cover of `size` bytes.
fn behind_a_cover(size: usize) -> Vec<(String, String)> {
    let mut all = vec![ogg_fixtures::picture(3, &vec![7; size])];
    all.extend(TAGS.map(|(k, v)| (k.to_string(), v.to_string())));
    all
}

fn borrowed(all: &[(String, String)]) -> Vec<(&str, &str)> {
    all.iter().map(|(k, v)| (&k[..], &v[..])).collect()
}

/// A file that counts the bytes read from it.
struct Counted<'a>(&'a [u8], Cell<usize>);

impl RandomAccessSource for Counted<'_> {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        self.1.set(self.1.get() + buf.len());
        ByteArraySource::new(self.0).read_at(offset, buf)
    }
}

fn assert_all_read(name: &str, file: &[u8]) {
    let source = ByteArraySource::new(file);
    let facts = read_facts(&source).unwrap();
    assert_eq!(vec!["Jazz".to_string()], facts.genres, "{name}");
    assert_eq!(Some(1973), facts.original_year, "{name}");
    assert_eq!(Some("Words".to_string()), facts.album, "{name}");
    let lyrics = read_lyrics(&source).unwrap();
    let lyrics = lyrics.unwrap_or_else(|| panic!("{name}: no lyrics"));
    assert_eq!("one line\nanother line", lyrics.text(), "{name}");
}

#[test]
fn everything_behind_a_large_cover_is_read_and_the_cover_is_not() {
    for size in [100, 60_000, 500_000, 3_000_000] {
        let tags = behind_a_cover(size);
        for (name, file) in [
            ("opus", ogg_fixtures::opus(&borrowed(&tags), 0)),
            ("vorbis", ogg_fixtures::vorbis(&borrowed(&tags), 0)),
        ] {
            assert_all_read(&format!("{name}, cover of {size}"), &file);
            let counted = Counted(&file, Cell::new(0));
            read_facts(&counted).unwrap();
            read_lyrics(&counted).unwrap();
            // The first page of the cover and the last, twice, and the head of every page.
            let most = 4 * 65_536 + file.len() / 60;
            assert!(counted.1.get() < most, "{} bytes read", counted.1.get());
        }
    }
}

/// The pages of a file made here.
fn pages(file: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < file.len() {
        let segments = usize::from(file[at + 26]);
        let table = at + HEADER_SIZE;
        let body: usize = file[table..table + segments]
            .iter()
            .map(|&n| usize::from(n))
            .sum();
        let end = table + segments + body;
        out.push(file[at..end].to_vec());
        at = end;
    }
    out
}

#[test]
fn pages_of_another_stream_in_between_are_passed_over() {
    let tags = behind_a_cover(200_000);
    let file = ogg_fixtures::opus(&borrowed(&tags), 0);
    let other = serialize(0, 0, SERIAL + 1, 3, &lacing_of(90), &[9; 90]);
    let mixed: Vec<u8> = pages(&file)
        .into_iter()
        .flat_map(|page| [page, other.clone()].concat())
        .collect();
    assert_all_read("two streams", &mixed);
}

#[test]
fn only_the_first_of_two_songs_in_one_file_is_read() {
    let tags = behind_a_cover(100_000);
    let first = ogg_fixtures::opus(&borrowed(&tags), 0);
    let second = ogg_fixtures::opus(&[("GENRE", "Rock"), ("ORIGINALDATE", "1999")], 0);
    assert_all_read("chained", &[first, second].concat());
}

#[test]
fn a_header_cut_short_gives_what_came_before_the_cut() {
    let mut tags = vec![("GENRE".to_string(), "Rock".to_string())];
    tags.extend(behind_a_cover(300_000));
    let file = ogg_fixtures::opus(&borrowed(&tags), 0);
    let cut = &file[..200_000];
    let facts = read_facts(&ByteArraySource::new(cut)).unwrap();
    assert_eq!(vec!["Rock".to_string()], facts.genres);
    assert!(!facts.album_known, "the album may lie behind the cut");
    assert_eq!(None, read_lyrics(&ByteArraySource::new(cut)).unwrap());
}

#[test]
fn damaged_lengths_and_endless_pages_come_to_an_end() {
    let tags = behind_a_cover(2_000);
    let file = ogg_fixtures::opus(&borrowed(&tags), 0);
    // Every length of the comment packet, as large as it can be.
    let packet = file.windows(8).position(|w| w == b"OpusTags").unwrap() + 8;
    for at in [packet, packet + 4 + 11, packet + 4 + 11 + 4] {
        for value in [u32::MAX, i32::MAX as u32, 1 << 20, 0] {
            let mut damaged = file.clone();
            damaged[at..at + 4].copy_from_slice(&value.to_le_bytes());
            let source = ByteArraySource::new(&damaged);
            read_facts(&source).unwrap();
            read_lyrics(&source).unwrap();
        }
    }
    // A packet that never ends: megabytes of pages with nothing on them.
    let head = pages(&file);
    let mut endless = [&head[0][..], &head[1]].concat();
    endless[head[0].len() + 26] = 1;
    endless.truncate(head[0].len() + HEADER_SIZE + 1);
    endless[head[0].len() + HEADER_SIZE] = 255;
    endless.extend_from_slice(b"OpusTags");
    endless.extend_from_slice(&(i32::MAX as u32).to_le_bytes());
    endless.extend_from_slice(&[0; 243]);
    let empty = serialize(1, -1, SERIAL, 2, &[], &[]);
    for _ in 0..200_000 {
        endless.extend_from_slice(&empty);
    }
    let counted = Counted(&endless, Cell::new(0));
    read_facts(&counted).unwrap();
    assert!(counted.1.get() < 3 << 20, "{} bytes read", counted.1.get());
}
