// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: EmbeddedLyricsTest.kt

#[path = "misc_support/mod.rs"]
mod support;

use std::io;

use lj_tags::embedded_lyrics::{self, Lyrics};
use lj_tags::{ByteArraySource, RandomAccessSource};
use support::mp4;

fn le_u32(value: usize) -> Vec<u8> {
    (value as u32).to_le_bytes().to_vec()
}

fn vorbis_comment(comments: &[&str]) -> Vec<u8> {
    let vendor = b"test";
    let mut body = le_u32(vendor.len());
    body.extend_from_slice(vendor);
    body.extend(le_u32(comments.len()));
    for comment in comments {
        body.extend(le_u32(comment.len()));
        body.extend_from_slice(comment.as_bytes());
    }
    body
}

fn ogg_prefix(comments: &[&str]) -> Vec<u8> {
    let packet = [&b"OpusTags"[..], &vorbis_comment(comments)].concat();
    paged_ogg(&packet, 4080)
}

fn read(bytes: &[u8]) -> Option<Lyrics> {
    embedded_lyrics::read(&ByteArraySource::new(bytes)).expect("no I/O error")
}

fn parse(value: &str) -> Option<Lyrics> {
    embedded_lyrics::parse(value)
}

fn times(lyrics: &Lyrics) -> Vec<Option<i64>> {
    lyrics.lines.iter().map(|l| l.time_ms).collect()
}

fn texts(lyrics: &Lyrics) -> Vec<String> {
    lyrics.lines.iter().map(|l| l.text.clone()).collect()
}

fn timed(lyrics: &Lyrics) -> Vec<(Option<i64>, String)> {
    lyrics
        .lines
        .iter()
        .map(|l| (l.time_ms, l.text.clone()))
        .collect()
}

#[test]
fn opus_plain_lyrics_come_through() {
    // A LYRICS field plus a SYNCEDLYRICS sibling.
    let lyrics = read(&ogg_prefix(&[
        "TITLE=От винта!",
        "LYRICS=кто мечтает быть пилотом?\nочень смелый видно тот",
        "SYNCEDLYRICS=[00:14.23] кто мечтает быть пилотом?",
    ]))
    .unwrap();
    // Plain words next to a synced twin: the timed one is what the player shows.
    assert!(lyrics.synced());
    assert_eq!(vec![Some(14_230)], times(&lyrics));
    assert_eq!("кто мечтает быть пилотом?", lyrics.text());
}

#[test]
fn synced_only_lyrics_are_unstamped() {
    let lyrics = read(&ogg_prefix(&[
        "SYNCEDLYRICS=[00:14.23] первая строка\n[00:16.05] вторая строка\n[00:39.25] ",
    ]))
    .unwrap();
    assert_eq!(
        vec![Some(14_230), Some(16_050), Some(39_250)],
        times(&lyrics)
    );
    assert_eq!(vec!["первая строка", "вторая строка", ""], texts(&lyrics));
}

#[test]
fn a_plain_field_carrying_lrc_is_unstamped_too() {
    let lyrics = read(&ogg_prefix(&[
        "LYRICS=[00:01.00] слова\n[00:02.00] ещё слова",
    ]))
    .unwrap();
    assert_eq!("слова\nещё слова", lyrics.text());
    assert_eq!(vec![Some(1_000), Some(2_000)], times(&lyrics));
}

#[test]
fn flac_lyrics_come_from_the_comment_block() {
    let comment = vorbis_comment(&["UNSYNCEDLYRICS=text of the song"]);
    let mut file = b"fLaC".to_vec();
    file.extend([0, 0, 0, 34]);
    file.extend([0u8; 34]);
    file.extend([
        0x80 | 4,
        ((comment.len() >> 16) & 0xFF) as u8,
        ((comment.len() >> 8) & 0xFF) as u8,
        (comment.len() & 0xFF) as u8,
    ]);
    file.extend(comment);
    let lyrics = read(&file);
    assert_eq!(
        Some("text of the song".to_string()),
        lyrics.as_ref().map(Lyrics::text)
    );
    assert!(!lyrics.unwrap().synced());
}

#[test]
fn lyricsless_and_unknown_containers_decline() {
    assert_eq!(None, read(&ogg_prefix(&["TITLE=No words here"])));
    assert_eq!(None, read(b"RIFFjunkjunk"));
}

/// Wraps a packet into real Ogg pages (27-byte header + segment table), like encoders do: only its
/// last segment is shorter than 255, and the pages after the first say that they go on.
fn paged_ogg(payload: &[u8], page_size: usize) -> Vec<u8> {
    let mut lacing = vec![255u8; payload.len() / 255];
    lacing.push((payload.len() % 255) as u8);
    let mut out = Vec::new();
    let mut offset = 0;
    for segments in lacing.chunks(page_size / 255) {
        let chunk: usize = segments.iter().map(|&n| usize::from(n)).sum();
        let mut header = [0u8; 27];
        header[..4].copy_from_slice(b"OggS");
        header[5] = u8::from(offset > 0);
        header[26] = segments.len() as u8;
        out.extend(header);
        out.extend(segments);
        out.extend_from_slice(&payload[offset..offset + chunk]);
        offset += chunk;
    }
    out
}

#[test]
fn lyrics_survive_real_ogg_paging() {
    // Encoders split the comment packet across ~4KB pages; bury the lyrics pages deep.
    let padding = format!("PAD={}", "x".repeat(12_000));
    let packet = [
        &b"OpusTags"[..],
        &vorbis_comment(&[&padding, "LYRICS=слова за границей страницы"]),
    ]
    .concat();
    let file = paged_ogg(&packet, 4080);
    assert_eq!(
        Some("слова за границей страницы".to_string()),
        read(&file).as_ref().map(Lyrics::text)
    );
}

#[test]
fn id_tags_are_dropped_offset_applied_and_chorus_stamps_expanded() {
    let lyrics = parse(
        "[ar:5sta Family]\n\
         [ti:Снова вместе]\n\
         [by:@LosslessRobot]\n\
         [offset:+500]\n\
         [00:10.00]Первый куплет\n\
         [00:20.00][00:40.00]Припев\n\
         [00:30.00]Второй <00:31.00>куплет <00:32.50>с пословными метками\n\
         [00:50.5]Конец",
    )
    .unwrap();
    assert!(lyrics.synced());
    assert_eq!(
        vec![
            "Первый куплет",
            "Припев",
            "Второй куплет с пословными метками",
            "Припев",
            "Конец"
        ],
        texts(&lyrics)
    );
    // Offset shifts every stamp; the chorus appears at both of its times, in time order.
    assert_eq!(
        vec![
            Some(9_500),
            Some(19_500),
            Some(29_500),
            Some(39_500),
            Some(50_000)
        ],
        times(&lyrics)
    );
    assert!(!lyrics.text().contains("LosslessRobot"));
}

#[test]
fn a_section_header_of_plain_lyrics_is_a_line_not_a_tag() {
    let lyrics = parse(
        "[ti:Love the Way You Lie]\n[Chorus: Rihanna]\nJust gonna stand there\n\n[Verse 1: Eminem]\nI can't tell you",
    )
    .unwrap();
    assert!(!lyrics.synced());
    // Only what LRC names is dropped; "[Chorus: Rihanna]" has the same shape and is part of the lyrics.
    assert_eq!(
        "[Chorus: Rihanna]\nJust gonna stand there\n\n[Verse 1: Eminem]\nI can't tell you",
        lyrics.text()
    );
}

#[test]
fn plain_lyrics_lose_their_id_tags_but_keep_their_stanzas() {
    let lyrics = parse("[by:@LosslessRobot]\n\nVerse one\nline two\n\n\nChorus\n\n").unwrap();
    assert!(!lyrics.synced());
    assert_eq!("Verse one\nline two\n\nChorus", lyrics.text());
    assert_eq!(None, parse("[ar:Nobody]\n[by:bot]\n\n"));
}

#[test]
fn unstamped_translation_follows_its_verse_after_out_of_order_cues_are_sorted() {
    let lyrics = parse(
        "[00:40]Later verse\nLater translation\n[00:10]Earlier verse\nEarlier translation\n[00:20]Middle verse",
    )
    .unwrap();
    assert_eq!(
        vec![
            "Earlier verse",
            "Earlier translation",
            "Middle verse",
            "Later verse",
            "Later translation"
        ],
        texts(&lyrics)
    );
}

#[test]
fn chorus_timestamps_may_be_separated_by_whitespace() {
    let lyrics = parse("[00:10.1]  [00:20:12]\t[00:30.123]Chorus").unwrap();
    assert_eq!(
        vec![Some(10_100), Some(20_120), Some(30_123)],
        times(&lyrics)
    );
    assert_eq!(vec!["Chorus", "Chorus", "Chorus"], texts(&lyrics));
}

fn single_time(value: &str) -> Option<i64> {
    let lyrics = parse(value).unwrap();
    assert_eq!(1, lyrics.lines.len());
    lyrics.lines[0].time_ms
}

#[test]
fn extreme_offsets_never_wrap_later_cues_back_to_the_beginning() {
    assert_eq!(
        Some(i64::MAX),
        single_time(&format!("[offset:{}]\n[00:10]Later", i64::MIN))
    );
    assert_eq!(
        Some(0),
        single_time(&format!("[offset:{}]\n[00:10]Earlier", i64::MAX))
    );
    assert_eq!(Some(10_500), single_time("[offset:-500]\n[00:10]Later"));
}

#[test]
fn many_chorus_stamps_preserve_every_cue_and_one_shared_text() {
    // A long embedded field must scan stamp positions without repeatedly copying its suffix.
    let lyrics = parse(&format!("{}Chorus", "[00:10]".repeat(10_000))).unwrap();
    assert_eq!(10_000, lyrics.lines.len());
    assert!(lyrics
        .lines
        .iter()
        .all(|l| l.time_ms == Some(10_000) && l.text == "Chorus"));
}

// ------------------------------------------------------------------ MP4 (©lyr)

#[test]
fn m4a_plain_lyrics_come_from_the_lyr_atom() {
    let file = mp4::file(Some(&[mp4::text("©lyr", "Plain words, no timing")]), true);
    let lyrics = read(&file);
    assert_eq!(
        Some("Plain words, no timing".to_string()),
        lyrics.as_ref().map(Lyrics::text)
    );
    assert!(!lyrics.unwrap().synced());
}

#[test]
fn m4a_lrc_lyrics_in_the_lyr_atom_come_out_synced() {
    let file = mp4::file(
        Some(&[mp4::text(
            "©lyr",
            "[00:01.00]First line\n[00:02.00]Second line",
        )]),
        true,
    );
    let lyrics = read(&file).unwrap();
    assert!(lyrics.synced());
    assert_eq!(vec![Some(1_000), Some(2_000)], times(&lyrics));
    assert_eq!(vec!["First line", "Second line"], texts(&lyrics));
}

#[test]
fn m4a_without_a_lyr_atom_has_no_lyrics() {
    let file = mp4::file(Some(&[mp4::text("©nam", "Song")]), true);
    assert_eq!(None, read(&file));
}

#[test]
fn m4a_lyrics_come_through_regardless_of_moov_mdat_order() {
    let items = [mp4::text("©lyr", "Lyrics after the audio atom")];
    let file = mp4::file(Some(&items), false);
    assert_eq!(
        Some("Lyrics after the audio atom".to_string()),
        read(&file).as_ref().map(Lyrics::text)
    );
}

#[test]
fn a_malformed_mp4_box_yields_no_lyrics_without_throwing() {
    // A trak child claiming a size that runs past its parent moov.
    let bad_moov = mp4::leaf(
        "moov",
        &[mp4::be32(100), mp4::typ("trak"), vec![0u8; 10]].concat(),
    );
    let file = [mp4::ftyp(), bad_moov].concat();
    assert_eq!(None, read(&file));
}

/// Answers the initial 8-byte `ftyp` sniff, then fails every later read: an I/O error, not a
/// malformed file.
struct ThrowingAfterSniffSource(Vec<u8>);

impl RandomAccessSource for ThrowingAfterSniffSource {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if offset == 0 && buf.len() == 8 {
            buf.copy_from_slice(&self.0[..8]);
            return Ok(());
        }
        Err(io::Error::other("simulated read failure"))
    }
}

#[test]
fn a_read_failure_on_an_mp4_source_propagates_rather_than_being_swallowed() {
    // An unreadable file must be retried, never cached as "no lyrics".
    let file = mp4::file(Some(&[mp4::text("©lyr", "text")]), true);
    assert!(embedded_lyrics::read(&ThrowingAfterSniffSource(file)).is_err());
}

#[test]
fn a_stamp_written_with_a_decimal_comma_is_a_stamp() {
    let lyrics = parse("[00:12,34]Hello\n[00:20,5]there <00:21,00>friend").unwrap();
    assert!(lyrics.synced());
    assert_eq!(vec!["Hello", "there friend"], texts(&lyrics));
    assert_eq!(vec![Some(12_340), Some(20_500)], times(&lyrics));
}

#[test]
fn a_stamp_with_hours_is_a_time_and_not_text_in_brackets() {
    // Hours, minutes, seconds and a fraction.
    let lyrics =
        parse("[00:59:58.00]before the hour\n[01:02:03.45]after it\n[01:02:04,5]and on").unwrap();
    assert_eq!(
        vec![
            (Some(3_598_000), "before the hour".to_string()),
            (Some(3_723_450), "after it".to_string()),
            (Some(3_724_500), "and on".to_string()),
        ],
        timed(&lyrics)
    );
    // Three parts with no fraction stay minutes, seconds and hundredths.
    assert_eq!(Some(62_030), single_time("[01:02:03]line"));
}

#[test]
fn a_word_time_with_hours_is_not_left_in_the_line() {
    let lyrics = parse("[01:02:03.45]<01:02:03.45>after <01:02:03.90>it").unwrap();
    assert_eq!(vec!["after it"], texts(&lyrics));
}

#[test]
fn a_byte_order_mark_left_at_the_start_of_an_embedded_value_is_not_part_of_its_first_line() {
    let lyrics = parse("\u{FEFF}[00:12.00]first\n[00:15.00]second").unwrap();
    assert_eq!(
        vec![
            (Some(12_000), "first".to_string()),
            (Some(15_000), "second".to_string())
        ],
        timed(&lyrics)
    );
    // And a tag line there is still a tag.
    assert_eq!(
        vec!["words"],
        texts(&parse("\u{FEFF}[ar:Someone]\nwords").unwrap())
    );
}

#[test]
fn a_line_with_thousands_of_times_does_not_fill_the_memory() {
    let words = "la ".repeat(10_000);
    let line = format!("{}{words}\n[00:09.00]the end", "[00:01.00]".repeat(2_000));
    let lyrics = parse(&line).unwrap();
    // Every line is there at least once, in its order.
    assert_eq!(Some(1_000), lyrics.lines.first().unwrap().time_ms);
    assert_eq!("the end", lyrics.lines.last().unwrap().text);
    let held: usize = lyrics.lines.iter().map(|l| l.text.len()).sum();
    assert!(held <= 1_048_576, "{held} bytes");
    // Short words: the lines themselves are bounded.
    let many = parse(&format!("{}la", "[00:01.00]".repeat(100_000))).unwrap();
    assert_eq!(20_000, many.lines.len());
}

/// What is built from a lyrics text stays bounded, far above any real lyrics.
#[test]
fn endless_lyrics_end() {
    let many = parse(&"la la\n".repeat(170_000)).unwrap();
    assert_eq!(20_000, many.lines.len());
    let stamps = parse(&format!("la la{}", "\n[00:01]".repeat(120_000))).unwrap();
    assert_eq!(20_000, stamps.lines.len());
    assert_eq!("la la", stamps.lines[0].text);
    let long = format!("{}\n", "é".repeat(100_000)).repeat(30);
    let long = parse(&long).unwrap();
    assert_eq!(10, long.lines.len());
    // Line breaks alone are none, and between two lines they are one stanza break.
    assert_eq!(None, parse(&"\n".repeat(1_000_000)));
    let spaced = parse(&format!("one{}two\n\n", "\n".repeat(900_000))).unwrap();
    let texts: Vec<&str> = spaced.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(vec!["one", "", "two"], texts);
    // A whole book reads in full.
    let book: String = (0..15_000)
        .map(|i| format!("[{}:{}]Line number {i} of a book\n", i * 4 / 60, i * 4 % 60))
        .collect();
    assert_eq!(15_000, parse(&book).unwrap().lines.len());
}

#[test]
fn a_chorus_sung_many_times_is_at_every_one_of_them() {
    let stamps: String = (0..200)
        .map(|i| format!("[{:02}:{:02}.00]", i / 60, i % 60))
        .collect();
    let lyrics = parse(&format!("{stamps}{}", "a line of a chorus ".repeat(5))).unwrap();
    assert_eq!(200, lyrics.lines.len());
    assert_eq!(Some(199_000), lyrics.lines.last().unwrap().time_ms);
}
