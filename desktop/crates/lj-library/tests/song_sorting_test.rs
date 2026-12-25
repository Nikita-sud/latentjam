// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: commonTest/.../library/SongSortingTest.kt

mod common;

use common::*;
use lj_library::catalog::in_album_order;
use lj_library::kt;
use lj_library::song_sorting::{
    self, bucket, follows_in_title_order, sections, sort, sort_key, SongOrders,
};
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

#[test]
fn a_name_with_its_marks_apart_is_filed_as_the_same_name_in_one_piece() {
    // File names from a Mac or an iPhone: "Йога" and "가방" in separate characters.
    let yoga = "\u{418}\u{306}ога";
    let bag = "\u{1100}\u{1161}\u{1107}\u{1161}\u{11BC}";
    let titles = [
        yoga,
        "Иа",
        "나라",
        "Игра",
        bag,
        "Йод",
        "カラス",
        "Коло",
        "가나",
        "Яма",
    ];
    let tracks: Vec<Track> = titles
        .iter()
        .enumerate()
        .map(|(i, t)| titled(&i.to_string(), t))
        .collect();
    assert_eq!(
        title_strs(&sort(&tracks, SongSort::Title, ASC)),
        strings(&[
            "Иа",
            "Игра",
            yoga,
            "Йод",
            "Коло",
            "Яма",
            "カラス",
            "가나",
            bag,
            "나라"
        ])
    );
    assert_eq!(
        buckets(&sections(&tracks, SongSort::Title, ASC)),
        strings(&["И", "Й", "К", "Я", "カ", "가", "나"])
    );
    for (apart, composed) in [
        ("\u{418}\u{306}ога", "\u{419}ога"),
        ("\u{415}\u{308}лка", "\u{401}лка"),
        (
            "\u{30AB}\u{3099}\u{30E9}\u{30B9}",
            "\u{30AC}\u{30E9}\u{30B9}",
        ),
        ("\u{1100}\u{1161}\u{1102}\u{1161}", "\u{AC00}\u{B098}"),
        ("\u{627}\u{654}\u{646}\u{627}", "\u{623}\u{646}\u{627}"),
        ("Bjo\u{308}rk", "Bj\u{F6}rk"),
        ("\u{C6}\u{301}on", "\u{1FC}on"),
    ] {
        assert_same_place(apart, composed);
    }
    assert_eq!("A", bucket(Some("\u{1FC}on")));
}

fn assert_same_place(apart: &str, composed: &str) {
    assert_eq!(
        sort_key(Some(composed)),
        sort_key(Some(apart)),
        "{composed}"
    );
    assert_eq!(bucket(Some(composed)), bucket(Some(apart)), "{composed}");
}

/// `ordered` is found again from its reverse and from a shuffle of it, A to Z and Z to A, with
/// `headers` over it, each standing once, and with a name that says nothing last both ways.
fn assert_alphabet(ordered: &[&str], headers: &[&str]) {
    let reversed: Vec<&str> = ordered.iter().rev().copied().collect();
    let mut shuffled: Vec<(usize, &str)> = ordered.iter().copied().enumerate().collect();
    shuffled.sort_by_key(|(i, _)| i * 7 % 11);
    let shuffled: Vec<&str> = shuffled.into_iter().map(|(_, t)| t).collect();
    let up = |names: &[&str], last: &str| -> Vec<String> {
        names.iter().chain([&last]).map(|n| n.to_string()).collect()
    };
    let down = |names: &[&str], last: &str| -> Vec<String> {
        let names: Vec<&str> = names.iter().rev().copied().collect();
        up(&names, last)
    };
    for input in [&reversed, &shuffled] {
        let mut tracks = vec![track("none", None, None, None)];
        tracks.extend((input.iter().enumerate()).map(|(i, t)| titled(&i.to_string(), t)));
        let orders = SongOrders::new(&tracks);
        for (direction, names, letters) in [
            (ASC, up(ordered, ""), up(headers, "?")),
            (DESC, down(ordered, ""), down(headers, "?")),
        ] {
            // The track without a title reads as "" here.
            let sorted = sort(&tracks, SongSort::Title, direction);
            assert_eq!(title_strs(&sorted), names, "{direction:?}");
            let found = sections(&tracks, SongSort::Title, direction);
            assert_eq!(buckets(&found), letters, "{direction:?}");
            // What the window shows.
            let shown = orders.sections(SongSort::Title, direction);
            let heads: Vec<String> = shown.iter().map(|(b, _)| b.clone()).collect();
            assert_eq!(heads, letters, "{direction:?}");
        }
    }
    // An album nobody numbered lists its titles in natural order: the letters stand in the same
    // runs there.
    let album: Vec<Track> = (reversed.iter().enumerate())
        .map(|(i, t)| titled(&i.to_string(), t))
        .collect();
    assert_eq!(title_strs(&in_album_order(&album)), strings(ordered));
    let keys: Vec<String> = ordered.iter().map(|t| sort_key(Some(t))).collect();
    for pair in keys.windows(2) {
        assert!(follows_in_title_order(&pair[0], &pair[1]), "{pair:?}");
        assert!(!follows_in_title_order(&pair[1], &pair[0]), "{pair:?}");
    }
}

#[test]
fn ukrainian_and_belarusian_letters_stand_where_their_alphabets_put_them() {
    // Their code units are above "я": "Їжак" and "Єва" came after "Яблуко", at the bottom of the
    // list and the rail.
    assert_alphabet(
        &[
            "Арфа",
            "Гора",
            "Гуси",
            "Ґанок",
            "Дім",
            "Есе",
            "Єва",
            "Жито",
            "Ирій",
            "Іва",
            "Іній",
            "Їжак",
            "Йод",
            "Калина",
            "Хвиля",
            "Яблуко",
        ],
        &[
            "А", "Г", "Ґ", "Д", "Е", "Є", "Ж", "И", "І", "Ї", "Й", "К", "Х", "Я",
        ],
    );
    assert_alphabet(
        &["Зорка", "Ільвы", "Йод", "Ута", "Ўзор", "Фарба"],
        &["З", "І", "Й", "У", "Ў", "Ф"],
    );
    // Inside a name as at its beginning, and in small letters.
    assert_alphabet(&["вигін", "віз", "вїзд", "вйо", "вода"], &["В"]);
    // Written as a letter and a mark of its own, they are the same names.
    assert_same_place("\u{406}\u{308}жак", "\u{407}жак");
    assert_same_place("\u{423}\u{306}зор", "\u{40E}зор");
}

#[test]
fn letters_of_other_cyrillic_alphabets_stand_where_those_alphabets_put_them() {
    // Serbian, then Macedonian, then the letters every Turkic and Mongolian alphabet that has them
    // puts there.
    assert_alphabet(
        &[
            "Дом",
            "Ђаво",
            "Ехо",
            "Игра",
            "Јутро",
            "Киша",
            "Лето",
            "Љубав",
            "Мир",
            "Небо",
            "Његош",
            "Очи",
            "Туга",
            "Ћук",
            "Улица",
            "Чаша",
            "Џез",
            "Шума",
        ],
        &[
            "Д", "Ђ", "Е", "И", "Ј", "К", "Л", "Љ", "М", "Н", "Њ", "О", "Т", "Ћ", "У", "Ч", "Џ",
            "Ш",
        ],
    );
    assert_alphabet(
        &[
            "Дом",
            "Ѓавол",
            "Елен",
            "Зора",
            "Ѕвезда",
            "Игра",
            "Јаболко",
            "Тага",
            "Ќерка",
            "Утро",
        ],
        &["Д", "Ѓ", "Е", "З", "Ѕ", "И", "Ј", "Т", "Ќ", "У"],
    );
    assert_alphabet(
        &[
            "Нан",
            "Ңәрсә",
            "Ой",
            "Өлең",
            "Пана",
            "Ут",
            "Ұлы",
            "Үміт",
            "Фото",
        ],
        &["Н", "Ң", "О", "Ө", "П", "У", "Ұ", "Ү", "Ф"],
    );
}

#[test]
fn greek_letters_with_accents_file_with_their_plain_letters() {
    // "άνοιξη" came before every "α" and "όνειρο" after "ωδή", each under a letter of its own.
    assert_alphabet(
        &[
            "Αγάπη",
            "Άνοιξη",
            "Απόψε",
            "Έλα",
            "Ελπίδα",
            "Ήλιος",
            "Ημέρα",
            "Ίσως",
            "Ιωάννα",
            "Όνειρο",
            "Ουρανός",
            "Ύμνος",
            "Υπόσχεση",
            "Ωδή",
            "Ώρα",
        ],
        &["Α", "Ε", "Η", "Ι", "Ο", "Υ", "Ω"],
    );
    assert_eq!("Α", bucket(Some("\u{1F00}\u{3B3}\u{3AC}\u{3C0}\u{3B7}")));
    assert_same_place("\u{39F}\u{301}νειρο", "\u{38C}νειρο");
}

#[test]
fn hindi_letters_with_a_dot_file_with_the_letters_under_it() {
    // In one character these came after "ह"; as a letter and a dot they were among their plain
    // letters already.
    for zindagi in ["\u{95B}िंदगी", "\u{91C}\u{93C}िंदगी"] {
        assert_alphabet(
            &["चलो", "जादू", zindagi, "जीवन", "झूम", "हम"],
            &["च", "ज", "झ", "ह"],
        );
    }
}

#[test]
fn persian_and_urdu_letters_stand_beside_the_arabic_ones_they_follow() {
    // Their code units are above the last Arabic letter.
    let letters = [
        "ا", "ب", "پ", "ت", "ٹ", "ث", "ج", "چ", "ح", "د", "ڈ", "ذ", "ر", "ڑ", "ز", "ژ", "س", "ف",
        "ڤ", "ق", "ک", "گ", "ل", "م", "ن", "ی",
    ];
    let names: Vec<String> = letters.iter().map(|l| format!("{l}ا")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    assert_alphabet(&names, &letters);
}

#[test]
fn names_without_such_letters_keep_the_key_they_had() {
    for name in [
        "яблоко",
        "йога",
        "объем",
        "zebra",
        "αγαπη",
        "楽章",
        "가방",
        "カラス",
        "كتاب",
        "أنا",
        "שלום",
        "हम",
    ] {
        assert_eq!(name, sort_key(Some(name)));
    }
}
