// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/SongSortingTest.kt

mod common;

use common::*;
use lj_library::kt;
use lj_library::song_sorting::{self, bucket, sections, sort, sort_key};
use lj_library::{SongSort, SongSortDirection, Track, TrackDescriptor};

fn track(id: &str, title: Option<&str>, artist: Option<&str>, added: Option<i64>) -> Track {
    TrackDescriptor {
        title: title.map(str::to_string),
        artist: artist.map(str::to_string),
        added_at_ms: added,
        ..d(id)
    }
    .arc()
}

fn titled(id: &str, title: &str) -> Track {
    track(id, Some(title), None, None)
}

fn buckets(sections: &[song_sorting::SongSection]) -> Vec<String> {
    sections.iter().map(|s| s.bucket.clone()).collect()
}

const ASC: SongSortDirection = SongSortDirection::Ascending;
const DESC: SongSortDirection = SongSortDirection::Descending;

#[test]
fn title_sort_ignores_leading_punctuation() {
    let sorted = sort(
        &[
            titled("1", "Zebra"),
            titled("2", "(I Just) Died in Your Arms"),
            titled("3", "Africa"),
        ],
        SongSort::Title,
        ASC,
    );
    assert_eq!(
        title_strs(&sorted),
        strings(&["Africa", "(I Just) Died in Your Arms", "Zebra"])
    );
}

#[test]
fn title_sort_shelves_leading_articles_under_the_next_word() {
    let sorted = sort(
        &[
            titled("1", "The Battle of Los Angeles"),
            titled("2", "Angel"),
            titled("3", "A Day in the Life"),
            titled("4", "Cocoon"),
            titled("5", "An Ending"),
        ],
        SongSort::Title,
        ASC,
    );
    assert_eq!(
        title_strs(&sorted),
        strings(&[
            "Angel",
            "The Battle of Los Angeles",
            "Cocoon",
            "A Day in the Life",
            "An Ending"
        ])
    );
}

#[test]
fn article_is_stripped_only_as_a_whole_word_before_more_name() {
    assert_eq!("T", bucket(Some("The The")));
    assert_eq!("A", bucket(Some("A-ha")));
    assert_eq!("A", bucket(Some("A")));
    assert_eq!("T", bucket(Some("Theatre of Tragedy")));
    assert_eq!("A", bucket(Some("Another Brick")));
    assert_eq!("B", bucket(Some("the beatles")));
    assert_eq!("P", bucket(Some("A Perfect Circle")));
    assert_eq!("#", bucket(Some("The 1975")));
    assert_eq!("the", sort_key(Some("The")));
}

#[test]
fn a_name_that_begins_with_the_micro_sign_is_filed_under_m() {
    assert_eq!("M", bucket(Some("\u{00B5}-Ziq")));
    let mut keys = vec!["Nirvana", "\u{00B5}-Ziq", "Lorde", "ZZ Top"];
    keys.sort_by(|a, b| kt::compare_utf16(&sort_key(Some(a)), &sort_key(Some(b))));
    assert_eq!(keys, vec!["Lorde", "\u{00B5}-Ziq", "Nirvana", "ZZ Top"]);
}

#[test]
fn artist_sort_shelves_the_band_under_its_name() {
    let sorted = sort(
        &[
            track("1", Some("Help"), Some("The Beatles"), None),
            track("2", Some("Dancing Queen"), Some("ABBA"), None),
            track("3", Some("Heroes"), Some("David Bowie"), None),
        ],
        SongSort::Artist,
        ASC,
    );
    assert_eq!(ids(&sorted), strings(&["2", "1", "3"]));
    assert_eq!(
        buckets(&sections(&sorted, SongSort::Artist, ASC)),
        strings(&["A", "B", "D"])
    );
}

#[test]
fn artist_sort_is_case_insensitive_then_by_title() {
    let sorted = sort(
        &[
            track("1", Some("Beta side"), Some("queen"), None),
            track("2", Some("Alpha side"), Some("Queen"), None),
            track("3", Some("Only"), Some("ABBA"), None),
        ],
        SongSort::Artist,
        ASC,
    );
    assert_eq!(ids(&sorted), strings(&["3", "2", "1"]));
}

#[test]
fn recent_sort_is_newest_first_with_unknowns_last() {
    let sorted = sort(
        &[
            track("old", None, None, Some(1_000)),
            track("unknown", None, None, None),
            track("new", None, None, Some(9_000)),
        ],
        SongSort::Recent,
        SongSort::Recent.default_direction(),
    );
    assert_eq!(ids(&sorted), strings(&["new", "old", "unknown"]));
}

#[test]
fn title_sort_can_run_descending_without_promoting_missing_titles() {
    let sorted = sort(
        &[
            titled("alpha", "Alpha"),
            track("unknown", None, None, None),
            titled("zebra", "Zebra"),
            titled("middle", "Middle"),
        ],
        SongSort::Title,
        DESC,
    );
    assert_eq!(
        ids(&sorted),
        strings(&["zebra", "middle", "alpha", "unknown"])
    );
}

#[test]
fn artist_sort_can_run_descending_with_descending_title_tie_breaks() {
    let sorted = sort(
        &[
            track("queen-a", Some("Alpha side"), Some("Queen"), None),
            track("unknown", Some("Tagged title"), None, None),
            track("abba", Some("Only"), Some("ABBA"), None),
            track("queen-b", Some("Beta side"), Some("queen"), None),
        ],
        SongSort::Artist,
        DESC,
    );
    assert_eq!(
        ids(&sorted),
        strings(&["queen-b", "queen-a", "abba", "unknown"])
    );
}

#[test]
fn recent_sort_can_run_oldest_first_without_promoting_unknown_dates() {
    let sorted = sort(
        &[
            track("new", None, None, Some(9_000)),
            track("unknown", None, None, None),
            track("old", None, None, Some(1_000)),
        ],
        SongSort::Recent,
        ASC,
    );
    assert_eq!(ids(&sorted), strings(&["old", "new", "unknown"]));
}

#[test]
fn each_sort_has_a_listener_friendly_default_direction() {
    assert_eq!(ASC, SongSort::Title.default_direction());
    assert_eq!(ASC, SongSort::Artist.default_direction());
    assert_eq!(DESC, SongSort::Recent.default_direction());
    assert_eq!(DESC, ASC.toggled());
    assert_eq!(ASC, DESC.toggled());
}

#[test]
fn sections_bucket_by_initial_including_non_latin() {
    let sections = sections(
        &[
            titled("1", "Africa"),
            titled("2", "Кафель"),
            titled("3", "90"),
            titled("4", "Anthem"),
        ],
        SongSort::Title,
        ASC,
    );
    assert_eq!(buckets(&sections), strings(&["#", "A", "К"]));
    assert_eq!(
        2,
        sections
            .iter()
            .find(|s| s.bucket == "A")
            .unwrap()
            .tracks
            .len()
    );
}

#[test]
fn unknown_titles_stay_at_the_end_in_their_own_bucket() {
    let sections = sections(
        &[
            track("unknown", None, None, None),
            titled("number", "7 rings"),
            titled("alpha", "Alpha"),
            titled("punctuation", "!!!"),
        ],
        SongSort::Title,
        ASC,
    );
    assert_eq!(buckets(&sections), strings(&["#", "A", "?"]));
    let flat: Vec<String> = sections.iter().flat_map(|s| ids(&s.tracks)).collect();
    assert_eq!(
        flat,
        strings(&["number", "alpha", "unknown", "punctuation"])
    );
}

#[test]
fn artist_sections_bucket_by_artist_initial() {
    let sections = sections(
        &[track("1", Some("Zebra"), Some("ABBA"), None)],
        SongSort::Artist,
        ASC,
    );
    assert_eq!(buckets(&sections), strings(&["A"]));
}

#[test]
fn descending_sections_and_alphabet_rail_buckets_share_the_same_order() {
    let sections = sections(
        &[
            titled("a", "Alpha"),
            titled("z", "Zebra"),
            titled("m", "Middle"),
        ],
        SongSort::Title,
        DESC,
    );
    assert_eq!(buckets(&sections), strings(&["Z", "M", "A"]));
}

#[test]
fn recent_sections_are_a_single_unlabeled_run() {
    let result = sections(
        &[
            track("1", None, None, Some(5)),
            track("2", None, None, Some(9)),
        ],
        SongSort::Recent,
        DESC,
    );
    assert_eq!(1, result.len());
    assert_eq!("", result[0].bucket);
    assert_eq!(2, result[0].tracks.len());
    assert!(sections(&[], SongSort::Recent, DESC).is_empty());
}

#[test]
fn letters_with_marks_file_with_their_plain_letters_and_not_after_z() {
    let titles = [
        "Zebra",
        "Élan",
        "Яблоко",
        "Eagle",
        "Ștefan",
        "Emerald",
        "Ёлка",
        "Sun",
        "Енот",
        "Österreich",
        "Ель",
        "Æon",
        "Ørsted",
        "Łódź",
        "İstanbul",
        "Isla",
    ];
    let tracks: Vec<Track> = titles
        .iter()
        .enumerate()
        .map(|(i, t)| titled(&i.to_string(), t))
        .collect();
    assert_eq!(
        title_strs(&sort(&tracks, SongSort::Title, ASC)),
        strings(&[
            "Æon",
            "Eagle",
            "Élan",
            "Emerald",
            "Isla",
            "İstanbul",
            "Łódź",
            "Ørsted",
            "Österreich",
            "Ștefan",
            "Sun",
            "Zebra",
            "Ёлка",
            "Ель",
            "Енот",
            "Яблоко",
        ])
    );
    assert_eq!(
        buckets(&sections(&tracks, SongSort::Title, ASC)),
        strings(&["A", "E", "I", "L", "O", "S", "Z", "Е", "Я"])
    );
}

#[test]
fn a_name_and_its_accented_twin_keep_one_order_whichever_comes_first() {
    let plain = titled("1", "Elan");
    let accented = titled("2", "Élan");
    let later = titled("3", "Elan B");
    for input in [
        vec![plain.clone(), accented.clone(), later.clone()],
        vec![later.clone(), accented.clone(), plain.clone()],
    ] {
        assert_eq!(
            title_strs(&sort(&input, SongSort::Title, ASC)),
            strings(&["Elan", "Élan", "Elan B"])
        );
    }
    assert_eq!("E", bucket(Some("E\u{0301}lan")));
    assert_eq!("S", bucket(Some("\u{1e9e}eta")));
    assert_eq!("I", bucket(Some("\u{0130}stanbul")));
    let before_nul = |k: String| k.split('\0').next().unwrap().to_string();
    assert_eq!(
        before_nul(sort_key(Some("\u{00c9}lan"))),
        before_nul(sort_key(Some("E\u{0301}lan")))
    );
}

#[test]
fn letters_that_are_letters_of_their_own_stay_where_their_alphabet_puts_them() {
    let tracks: Vec<Track> = ["Кино", "Йога", "Игра", "Июль"]
        .iter()
        .enumerate()
        .map(|(i, t)| titled(&i.to_string(), t))
        .collect();
    assert_eq!(
        title_strs(&sort(&tracks, SongSort::Title, ASC)),
        strings(&["Игра", "Июль", "Йога", "Кино"])
    );
    assert_eq!(
        buckets(&sections(&tracks, SongSort::Title, ASC)),
        strings(&["И", "Й", "К"])
    );
    assert_eq!("wall", sort_key(Some("The Wall")));
    assert_eq!("кафель", sort_key(Some("Кафель")));
}
