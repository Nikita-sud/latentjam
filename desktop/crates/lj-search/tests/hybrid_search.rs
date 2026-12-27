// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `HybridSearchTest.kt` (composeApp commonTest), expectation for expectation.

mod support;

use std::collections::{HashMap, HashSet};

use lj_search::search_highlight_ranges;
use lj_search::text::normalize_search_text;
use support::*;

fn exact() -> lj_search::SearchTrack {
    track("exact", "Rock").artist("Different Artist")
}
fn prefix() -> lj_search::SearchTrack {
    track("prefix", "Rockstar").artist("Different Artist")
}
fn semantic() -> lj_search::SearchTrack {
    track("semantic", "Unrelated title").artist("Guitar Band")
}
fn weak() -> lj_search::SearchTrack {
    track("weak", "Another title").artist("Someone")
}

fn v(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| (*s).to_owned()).collect()
}

const NONE: &[lj_search::ScoredTrack] = &[];

#[test]
fn lexical_matches_lead_semantic_expansion() {
    let result = hybrid(
        &[weak(), prefix(), semantic(), exact()],
        "Rock",
        &ranked(vec![scored("semantic", 0.70), scored("exact", 0.68)]),
    );
    assert_eq!(result, v(&["exact", "prefix", "semantic"]));
}

#[test]
fn a_confident_semantic_cluster_expands_beyond_literal_search() {
    let result = hybrid(
        &[semantic()],
        "energetic guitars",
        &ranked(vec![scored("semantic", 0.61)]),
    );
    assert_eq!(result, v(&["semantic"]));
}

#[test]
fn a_diffuse_semantic_section_is_gated_by_margin() {
    let result = hybrid(
        &[semantic(), weak()],
        "energetic guitars",
        &ranked_with(vec![scored("semantic", 0.60)], 0.50, 160),
    );
    assert!(result.is_empty());
}

#[test]
fn a_weak_top_1_semantic_section_is_gated_by_threshold() {
    let result = hybrid(
        &[semantic()],
        "energetic guitars",
        &ranked(vec![scored("semantic", 0.40)]),
    );
    assert!(result.is_empty());
}

#[test]
fn too_few_semantic_candidates_decline() {
    let result = hybrid(
        &[semantic()],
        "energetic guitars",
        &[scored("semantic", 0.90)],
    );
    assert!(result.is_empty());
}

#[test]
fn multilingual_semantic_result_expands_cyrillic_morphology_without_a_word_rule() {
    let girl = track("girl", "О том, как девочка Алёна стала женщиной").artist("GSPD");
    let kino = track("kino", "Перемен").artist("КИНО");
    let result = hybrid(
        &[kino, girl],
        "девушки",
        &ranked(vec![scored("girl", 0.82), scored("kino", 0.02)]),
    );
    assert_eq!(result, v(&["girl"]));
    assert!(!result.contains(&"kino".to_owned()));
}

#[test]
fn cyrillic_query_without_evidence_returns_no_script_based_guess() {
    let kino = track("kino", "Перемен").artist("КИНО");
    assert!(hybrid(&[kino], "девушки", NONE).is_empty());
}

#[test]
fn script_alone_never_implies_a_language_or_genre() {
    let kino = track("kino", "Группа крови")
        .artist("КИНО")
        .genre("Post-Punk");
    let ukrainian = track("uk", "Пісня").artist("Український гурт").genre("Pop");
    assert!(hybrid(&[ukrainian, kino], "русский", NONE).is_empty());
}

#[test]
fn a_folded_latin_query_reaches_a_cyrillic_name() {
    let kino = track("kino", "Перемен").artist("КИНО");
    let other = track("other", "Hello").artist("World");
    assert_eq!(hybrid(&[other, kino], "kino", NONE), v(&["kino"]));
}

#[test]
fn a_one_edit_typo_still_reaches_the_artist_via_fuzzy() {
    let eminem = track("eminem", "Stan").artist("Eminem");
    let other = track("other", "Hello").artist("World");
    assert_eq!(hybrid(&[other, eminem], "eminm", NONE), v(&["eminem"]));
}

#[test]
fn within_a_lexical_tier_a_played_match_outranks_a_rarely_played_one_and_prefix_stays_pinned() {
    let now = 1_000i64 * 24 * 60 * 60 * 1000;
    let pinned = track("pin", "Rock Anthem").artist("A");
    let played = track("played", "Prock Loud").artist("B");
    let rare = track("rare", "Prock Quiet").artist("C");
    let stats_map = HashMap::from([
        ("played".to_owned(), stats(50, now)),
        ("rare".to_owned(), stats(1, now - 365 * 24 * 60 * 60 * 1000)),
    ]);
    let result = hybrid_with(
        &[rare, played, pinned],
        "rock",
        NONE,
        Options {
            stats: stats_map,
            now_ms: now,
            ..Options::default()
        },
    );
    assert_eq!(result, v(&["pin", "played", "rare"]));
}

#[test]
fn artist_and_title_terms_can_match_across_fields_in_either_order() {
    let song = track("song", "Mockingbird").artist("Eminem");
    let other = track("other", "Stan").artist("Eminem");
    for query in ["eminem mockingbird", "mockingbird eminem", "eminem mock"] {
        assert_eq!(
            hybrid(&[other.clone(), song.clone()], query, NONE),
            v(&["song"]),
            "{query}"
        );
    }
}

#[test]
fn combined_title_match_leads_songs_that_only_match_the_album() {
    let song = track("song", "Thriller")
        .artist("Michael Jackson")
        .album("Thriller");
    let sibling = track("sibling", "Beat It")
        .artist("Michael Jackson")
        .album("Thriller");
    assert_eq!(
        hybrid(&[sibling, song], "michael jackson thriller", NONE),
        v(&["song", "sibling"])
    );
}

#[test]
fn multiword_exact_title_keeps_literal_alternatives_without_typo_filler() {
    let song = track("song", "Blue Moon").artist("Singer");
    let version = track("version", "Blue Moon Live").artist("Singer");
    let typo = track("typo", "Blue Mood").artist("Other");
    assert_eq!(
        hybrid(&[typo, version, song], "blue moon", NONE),
        v(&["song", "version"])
    );
}

#[test]
fn a_bare_title_that_reads_as_a_description_keeps_its_confident_semantic_matches_below_it() {
    let song = track("song", "Summer Vibes").artist("Singer");
    let typo = track("typo", "Summer Vibe").artist("Other");
    let result = hybrid(
        &[semantic(), typo, song],
        "summer vibes",
        &ranked(vec![scored("semantic", 0.8)]),
    );
    assert_eq!(result, v(&["song", "semantic"]));
}

#[test]
fn naming_the_artist_with_the_title_leaves_out_semantic_matches() {
    let song = track("song", "Mockingbird").artist("Eminem");
    let result = hybrid(
        &[semantic(), song],
        "eminem mockingbird",
        &ranked(vec![scored("semantic", 0.8)]),
    );
    assert_eq!(result, v(&["song"]));
}

#[test]
fn combined_cyrillic_and_latin_metadata_use_the_same_fold() {
    let song = track("song", "Группа крови").artist("Кино");
    assert_eq!(hybrid(&[song], "kino gruppa krovi", NONE), v(&["song"]));
}

#[test]
fn unmatched_tokens_and_genre_tags_cannot_complete_an_identity_query() {
    let song = track("song", "Mockingbird").artist("Eminem").genre("Rock");
    for query in ["eminem mockingbird missing", "mockingbird rock"] {
        assert!(
            hybrid(std::slice::from_ref(&song), query, NONE).is_empty(),
            "{query}"
        );
    }
}

#[test]
fn artist_and_album_search_works_without_a_title_match() {
    let song = track("song", "Style").artist("Taylor Swift").album("1989");
    assert_eq!(hybrid(&[song], "taylor swift 1989", NONE), v(&["song"]));
}

#[test]
fn an_exact_title_outside_the_requested_decade_cannot_suppress_its_semantic_matches() {
    let modern = track("modern", "Heavy Guitars").year(2020);
    let old = track("old", "Thunder").year(1985);
    let result = hybrid(
        &[modern, old],
        "heavy guitars 80s",
        &ranked(vec![scored("old", 0.8)]),
    );
    assert_eq!(result, v(&["old"]));
}

#[test]
fn a_decade_keeps_results_to_its_years_and_a_title_that_is_the_query_still_leads() {
    let take_on_me = track("take", "Take On Me").artist("a-ha").year(1985);
    let rock_song = track("rock", "Rock Song")
        .artist("Band")
        .genre("Rock")
        .year(1987);
    let rock_now = track("now", "Rock Now")
        .artist("Band")
        .genre("Rock")
        .year(2015);
    let song1985 = track("1985", "1985").artist("Bowling for Soup").year(2004);
    let lights = track("lights", "Blinding Lights")
        .artist("The Weeknd")
        .year(2019);
    let songs = [take_on_me, rock_song, rock_now, song1985, lights];
    assert_eq!(hybrid(&songs, "80s", NONE), v(&["rock", "take"]));
    assert_eq!(hybrid(&songs, "песни 80-х", NONE), v(&["rock", "take"]));
    assert_eq!(hybrid(&songs, "rock 80s", NONE), v(&["rock"]));
    assert_eq!(hybrid(&songs, "1985", NONE), v(&["1985", "take"]));
}

#[test]
fn year_filtering_happens_before_the_result_limit() {
    let mut songs: Vec<_> = (1..=100)
        .map(|i| track(&format!("modern-{i}"), &format!("Rock {i}")).year(2020))
        .collect();
    songs.push(track("eighties", "Rock Yesterday").year(1985));
    assert_eq!(hybrid(&songs, "rock 80s", NONE), v(&["eighties"]));
}

#[test]
fn year_filtering_happens_before_the_semantic_top_ten_limit() {
    let modern: Vec<_> = (1..=10)
        .map(|i| track(&format!("modern-{i}"), &format!("New {i}")).year(2020))
        .collect();
    let eighties = track("eighties", "Yesterday").year(1985);
    let mut head: Vec<_> = modern.iter().map(|t| scored(&t.id, 0.8)).collect();
    head.push(scored("eighties", 0.7));
    let mut songs = modern.clone();
    songs.push(eighties);
    assert_eq!(
        hybrid(&songs, "energetic guitars 80s", &ranked(head)),
        v(&["eighties"])
    );
}

#[test]
fn a_year_shows_its_confident_semantic_matches_but_not_rows_from_the_background() {
    let modern: Vec<_> = (1..=10)
        .map(|i| track(&format!("modern-{i}"), &format!("New {i}")).year(2020))
        .collect();
    let strong = track("strong", "Yesterday").year(1985);
    let faint: Vec<_> = (1..=9)
        .map(|i| track(&format!("faint-{i}"), &format!("Faint {i}")).year(1986))
        .collect();
    let mut head: Vec<_> = modern.iter().map(|t| scored(&t.id, 0.8)).collect();
    head.push(scored("strong", 0.7));
    head.extend(faint.iter().map(|t| scored(&t.id, 0.02)));
    let mut songs = modern.clone();
    songs.push(strong);
    songs.extend(faint);
    assert_eq!(
        hybrid(&songs, "energetic guitars 80s", &ranked(head)),
        v(&["strong"])
    );
}

#[test]
fn a_confident_modern_match_cannot_make_a_weak_eighties_match_confident() {
    let modern: Vec<_> = (1..=10)
        .map(|i| track(&format!("modern-{i}"), &format!("New {i}")).year(2020))
        .collect();
    let unrelated = track("unrelated", "Yesterday").year(1985);
    let mut head: Vec<_> = modern.iter().map(|t| scored(&t.id, 0.8)).collect();
    head.push(scored("unrelated", 0.02));
    let mut songs = modern.clone();
    songs.push(unrelated);
    let result = hybrid(&songs, "energetic guitars 80s", &ranked(head));
    assert!(!result.contains(&"unrelated".to_owned()));
}

#[test]
fn in_a_time_only_search_the_most_played_tracks_of_those_years_come_first() {
    let quiet = track("quiet", "A Song").year(1983);
    let loved = track("loved", "B Song").year(1981);
    let result = hybrid_with(
        &[quiet, loved],
        "80s",
        NONE,
        Options {
            stats: HashMap::from([("loved".to_owned(), stats(9, 1_000))]),
            now_ms: 1_000,
            ..Options::default()
        },
    );
    assert_eq!(result, v(&["loved", "quiet"]));
}

#[test]
fn a_number_that_turns_out_to_name_something_falls_back_to_the_ordinary_search() {
    let style = track("style", "Style")
        .artist("Taylor Swift")
        .album("1989")
        .year(2014);
    let result = hybrid(
        &[style],
        "Taylor Swift 1989",
        &ranked(vec![scored("style", 0.8)]),
    );
    assert_eq!(result, v(&["style"]));
}

#[test]
fn a_title_match_outranks_any_artist_or_album_match() {
    let results = hybrid(
        &[
            track("1", "Bad Guy").artist("Young Thug"),
            track("2", "Forever Young").artist("Alphaville"),
            track("3", "Something").album("Young Hearts"),
        ],
        "young",
        NONE,
    );
    assert_eq!(results[0], "2");
    let rest: HashSet<&str> = results[1..].iter().map(String::as_str).collect();
    assert_eq!(rest, HashSet::from(["1", "3"]));
}

#[test]
fn artist_and_album_share_a_tier_and_genre_sits_below_them() {
    let results = hybrid(
        &[
            track("g", "Track G").genre("Phonk"),
            track("a", "Track A").artist("Phonk Killa"),
        ],
        "phonk",
        NONE,
    );
    assert_eq!(results, v(&["a", "g"]));
}

#[test]
fn within_the_title_tier_quality_still_orders() {
    let results = hybrid(
        &[
            track("substr", "Ayoung"),
            track("exact", "Young"),
            track("prefix", "Youngblood"),
            track("token", "Forever Young"),
        ],
        "young",
        NONE,
    );
    assert_eq!(results, v(&["exact", "prefix", "token", "substr"]));
}

#[test]
fn highlight_ranges_address_the_original_text_through_the_fold() {
    assert_eq!(
        search_highlight_ranges("Forever Young", "young"),
        vec![8..=12]
    );
    assert_eq!(search_highlight_ranges("Young Thug", "YOUNG"), vec![0..=4]);
    // Transliteration changes lengths; the range still addresses the Cyrillic original.
    assert_eq!(search_highlight_ranges("Цой жив", "tsoi"), vec![0..=2]);
    // A fuzzy-only match must NOT pretend to be literal.
    assert!(search_highlight_ranges("Forever Young", "yuong").is_empty());
}

#[test]
fn an_alias_identification_outranks_typo_family_and_substring_guesses() {
    let results = hybrid_with(
        &[
            track("fuzz", "Tsok"),
            track("kino", "Группа крови").artist("Кино"),
            track("strong", "Tsoi Forever"),
        ],
        "tsoi",
        NONE,
        Options {
            alias: Some(Box::new(|query, artist| {
                query == "tsoi" && artist == Some("Кино")
            })),
            ..Options::default()
        },
    );
    assert_eq!(results, v(&["strong", "kino", "fuzz"]));
}

#[test]
fn a_name_written_with_spaces_is_found_typed_with_a_hyphen_or_a_slash() {
    let juicy = track("h", "Juicy")
        .artist("The Notorious B.I.G.")
        .genre("Hip Hop");
    let cream = track("w", "C.R.E.A.M.").artist("Wu Tang Clan");
    let tnt = track("t", "T.N.T.").artist("AC DC");
    let songs = [juicy, cream, tnt];
    assert_eq!(hybrid(&songs, "hip-hop", NONE), v(&["h"]));
    assert_eq!(hybrid(&songs, "wu-tang", NONE), v(&["w"]));
    assert_eq!(hybrid(&songs, "ac/dc", NONE), v(&["t"]));
}

#[test]
fn a_hyphenated_name_is_not_buried_under_tracks_that_only_share_its_letters() {
    let take_on_me = track("a", "Take On Me").artist("a-ha");
    let decoy = track("d", "Hallelujah").artist("Alexandra Burke");
    let pain = track("p", "Pain").artist("The War on Drugs");
    let tpain = track("t", "Buy U a Drank").artist("T-Pain");
    let romeo = track("r", "Romeo and Juliet")
        .artist("Dire Straits")
        .album("Best of");
    let rnb = track("g", "No Scrubs").artist("TLC").genre("R&B");
    let songs = [decoy, pain, romeo, take_on_me, tpain, rnb];
    assert_eq!(hybrid(&songs, "a-ha", NONE), v(&["a"]));
    assert_eq!(hybrid(&songs, "t-pain", NONE)[0], "t");
    assert_eq!(hybrid(&songs, "r&b", NONE)[0], "g");
}

#[test]
fn the_word_and_typed_alone_does_not_find_every_ampersand() {
    let boxer = track("s", "The Boxer").artist("Simon & Garfunkel");
    let angie = track("a", "Andy").artist("The Killers");
    let songs = [boxer, angie];
    assert_eq!(hybrid(&songs, "and", NONE)[0], "a");
    assert_eq!(hybrid(&songs, "an", NONE), v(&["a"]));
    assert_eq!(hybrid(&songs, "simon and garfunkel", NONE), v(&["s"]));
}

#[test]
fn a_title_typed_with_its_hyphen_is_the_whole_of_that_title() {
    let forever = track("f", "Wu Tang Forever").artist("Drake");
    let other = track("o", "Hold On").artist("Drake");
    let results = hybrid_with(
        &[other, forever],
        "wu-tang forever",
        NONE,
        Options {
            lyric_matches: HashSet::from(["o".to_owned()]),
            ..Options::default()
        },
    );
    assert_eq!(results, v(&["f", "o"]));
}

#[test]
fn a_spoken_and_with_a_word_of_another_field_still_finds_the_song() {
    let boxer = track("s", "The Boxer").artist("Simon & Garfunkel");
    let bobby = track("j", "Me & Bobby McGee").artist("Janis Joplin");
    let other = track("o", "Hello").artist("Adele");
    let songs = [other, boxer, bobby];
    assert_eq!(
        hybrid(&songs, "simon and garfunkel the boxer", NONE),
        v(&["s"])
    );
    assert_eq!(
        hybrid(&songs, "me and bobby mcgee janis joplin", NONE),
        v(&["j"])
    );
}

#[test]
fn a_hyphenated_query_with_a_word_of_another_field_finds_a_name_written_with_a_space() {
    let anti_hero = track("h", "Anti Hero").artist("Taylor Swift");
    let thunder = track("t", "Thunderstruck").artist("AC DC");
    let take_on_me = track("a", "Take On Me").artist("A Ha");
    let decoy = track("d", "Hallelujah")
        .artist("Alexandra Burke")
        .album("Take On Me Covers");
    let songs = [decoy, anti_hero, thunder, take_on_me];
    assert_eq!(hybrid(&songs, "anti-hero taylor", NONE), v(&["h"]));
    assert_eq!(hybrid(&songs, "ac/dc thunderstruck", NONE), v(&["t"]));
    assert_eq!(hybrid(&songs, "a-ha take on me", NONE), v(&["a"]));
}

#[test]
fn a_hyphenated_pair_alone_is_not_spread_over_the_fields() {
    let vacation = track("g", "Vacation").artist("The Go-Go's");
    let let_it_go = track("l", "Let It Go").artist("Idina Menzel");
    let old_town = track("o", "Old Town Road (feat. Billy Ray Cyrus)").artist("Lil Nas X");
    let spex = track("x", "Identity").artist("X-Ray Spex");
    let songs = [let_it_go, old_town, vacation, spex];
    assert_eq!(hybrid(&songs, "go-go", NONE), v(&["g"]));
    assert_eq!(hybrid(&songs, "x-ray", NONE), v(&["x"]));
}

#[test]
fn a_spoken_and_counts_only_beside_the_words_of_its_own_name() {
    let christmas = track("c", "White Christmas").artist("Black Eyed Peas & Friends");
    let black_and_white = track("b", "Black & White").artist("Three Dog Night");
    assert_eq!(
        hybrid(&[christmas, black_and_white], "black and white", NONE),
        v(&["b"])
    );
}

#[test]
fn a_hyphenated_name_being_typed_keeps_its_results() {
    let cream = track("w", "C.R.E.A.M.").artist("Wu Tang Clan");
    let hard = track("b", "A Hard Day's Night").artist("The Beatles");
    let take_on_me = track("a", "Take On Me").artist("a-ha");
    let songs = [hard, cream, take_on_me];
    for typed in ["wu-t", "wu-ta", "wu-tan", "wu-tang"] {
        assert_eq!(hybrid(&songs, typed, NONE), v(&["w"]), "{typed}");
    }
    assert_eq!(hybrid(&songs, "a-ha", NONE), v(&["a", "b"]));
}

#[test]
fn the_typographic_hyphen_of_a_tagger_is_a_hyphen() {
    let cream = track("w", "C.R.E.A.M.").artist("Wu\u{2010}Tang Clan");
    let take_on_me = track("a", "Take On Me").artist("a\u{2011}ha");
    let songs = [cream, take_on_me];
    for query in ["wu-tang", "wutang", "wu tang"] {
        assert_eq!(hybrid(&songs, query, NONE), v(&["w"]), "{query}");
    }
    assert_eq!(hybrid(&songs, "a-ha", NONE), v(&["a"]));
}

#[test]
fn and_typed_for_an_ampersand_or_a_plus_finds_the_name() {
    let boxer = track("s", "The Boxer").artist("Simon & Garfunkel");
    let dog_days = track("f", "Dog Days Are Over").artist("Florence + the Machine");
    let bobby = track("b", "Me & Bobby McGee").artist("Janis Joplin");
    let songs = [boxer, dog_days, bobby];
    assert_eq!(hybrid(&songs, "simon and garfunkel", NONE), v(&["s"]));
    assert_eq!(hybrid(&songs, "florence and the machine", NONE), v(&["f"]));
    assert_eq!(hybrid(&songs, "me and bobby mcgee", NONE), v(&["b"]));
    assert_eq!(hybrid(&songs, "simon garfunkel", NONE), v(&["s"]));
}

#[test]
fn an_arabic_word_stretched_with_tatweel_is_found_by_its_letters() {
    let love = track("l", "ح\u{0640}\u{0640}ب").artist("X");
    assert_eq!(hybrid(&[love], "حب", NONE), v(&["l"]));
}

#[test]
fn a_track_started_and_skipped_does_not_climb_above_one_that_was_heard() {
    let skipped = track("s", "Love Song").artist("A");
    let heard = track("h", "Love Story").artist("B");
    let now = 1_800_000_000_000i64;
    let stats_map = HashMap::from([
        (
            "s".to_owned(),
            lj_search::Listens {
                listens: 0,
                last_listened_at_ms: 0,
            },
        ),
        (
            "h".to_owned(),
            lj_search::Listens {
                listens: 2,
                last_listened_at_ms: now - 86_400_000,
            },
        ),
    ]);
    let result = hybrid_with(
        &[skipped, heard],
        "love",
        NONE,
        Options {
            stats: stats_map,
            now_ms: now,
            ..Options::default()
        },
    );
    assert_eq!(result, v(&["h", "s"]));
}

#[test]
fn a_name_joined_by_a_hyphen_a_slash_or_an_underscore_is_found_typed_with_a_space() {
    let anti_hero = track("a", "Anti-Hero").artist("Taylor Swift");
    let cream = track("w", "C.R.E.A.M.").artist("Wu-Tang Clan");
    let juicy = track("h", "Juicy")
        .artist("The Notorious B.I.G.")
        .genre("Hip-Hop");
    let tnt = track("t", "T.N.T.").artist("AC/DC");
    let untagged = track("u", "linkin_park-numb");
    let songs = [anti_hero, cream, juicy, tnt, untagged];
    assert_eq!(hybrid(&songs, "anti hero", NONE), v(&["a"]));
    assert_eq!(hybrid(&songs, "wu tang", NONE), v(&["w"]));
    assert_eq!(hybrid(&songs, "hip hop", NONE), v(&["h"]));
    assert_eq!(hybrid(&songs, "ac dc", NONE), v(&["t"]));
    assert_eq!(hybrid(&songs, "linkin park", NONE), v(&["u"]));
    assert_eq!(hybrid(&songs, "taylor anti hero", NONE), v(&["a"]));
    assert_eq!(hybrid(&songs, "antihero", NONE), v(&["a"]));
    assert_eq!(hybrid(&songs, "anti-hero", NONE), v(&["a"]));
}

#[test]
fn a_title_typed_whole_with_spaces_for_its_hyphens_ranks_as_the_whole_title() {
    let exact = track("exact", "Anti-Hero").artist("Taylor Swift");
    let longer = track("longer", "Anti-Hero Worship").artist("Taylor Swift");
    assert_eq!(
        hybrid(&[longer, exact], "taylor anti hero", NONE),
        v(&["exact", "longer"])
    );
}

#[test]
fn a_kana_or_devanagari_title_is_not_confused_with_a_word_one_mark_away() {
    let crow = track("crow", "カラス");
    let glass = track("glass", "ガラス");
    assert_eq!(
        hybrid(&[crow.clone(), glass.clone()], "ガラス", NONE),
        v(&["glass"])
    );
    assert_eq!(hybrid(&[crow, glass], "カラス", NONE), v(&["crow"]));

    let heart = track("heart", "दिल");
    let lentils = track("lentils", "दाल");
    assert_eq!(hybrid(&[lentils, heart], "दिल", NONE), v(&["heart"]));
    // A word stays one word: its vowel signs do not break it into single consonants.
    assert_eq!(normalize_search_text("दिल  से"), "दिल से");
}

#[test]
fn a_name_made_only_of_symbols_is_found_by_typing_it() {
    let moon = track("moon", "Must Be the Moon").artist("!!!");
    let divide = track("divide", "Perfect").artist("Ed Sheeran").album("÷");
    let question = track("q", "?").artist("Somebody");
    let why = track("why", "Why?").artist("Somebody");
    let songs = [why, moon, divide, question];
    assert_eq!(hybrid(&songs, "!!!", NONE), v(&["moon"]));
    assert_eq!(hybrid(&songs, "!!", NONE), v(&["moon"]));
    assert_eq!(hybrid(&songs, " ÷ ", NONE), v(&["divide"]));
    assert_eq!(hybrid(&songs, "?", NONE), v(&["q"]));
    assert!(hybrid(&songs, "#", NONE).is_empty());
}

#[test]
fn a_nukta_is_an_accent_and_a_word_is_found_typed_without_it() {
    let life = track("z", "ज़िंदगी");
    assert_eq!(
        hybrid(std::slice::from_ref(&life), "जिंदगी", NONE),
        v(&["z"])
    );
    assert_eq!(hybrid(&[life], "जिंद", NONE), v(&["z"]));
}

#[test]
fn a_hyphenated_title_typed_with_spaces_keeps_the_tiers_a_plain_title_keeps() {
    let anti_hero = track("a", "Anti-Hero").artist("Taylor Swift");
    let other = track("o", "Something Else").artist("Somebody");
    let results = hybrid_with(
        &[anti_hero, other],
        "anti hero",
        NONE,
        Options {
            lyric_matches: HashSet::from(["o".to_owned()]),
            ..Options::default()
        },
    );
    assert_eq!(results, v(&["a", "o"]));
}

#[test]
fn typographic_apostrophes_cannot_mint_orphan_tokens() {
    let songs = [track("1", "Can\u{2019}t Stop").artist("Red Hot Chili Peppers")];
    assert!(hybrid(&songs, "tsoi", NONE).is_empty());
}

#[test]
fn the_apostrophe_fold_makes_the_latin_query_reach_the_curly_title() {
    assert_eq!(
        hybrid(&[track("1", "Can\u{2019}t Stop")], "cant stop", NONE),
        v(&["1"])
    );
}

#[test]
fn an_initial_in_the_artist_is_not_kin_to_every_t_word() {
    let songs = [track("1", "Sex Bomb").artist("Tom Jones & Mousse T.")];
    assert!(hybrid(&songs, "tsunami", NONE).is_empty());
}

#[test]
fn cyrillic_phonk_finds_the_phonk_genre_exactly_and_ranks_it_above_funk_and_folk_fuzz() {
    let results = hybrid(
        &[
            track("folk", "Tarantella Napoletana").genre("Folk"),
            track("phonk", "Noite De Esmeralda").genre("Phonk"),
            track("funk", "Love Rollercoaster").genre("Funk"),
        ],
        "\u{0444}\u{043e}\u{043d}\u{043a}",
        NONE,
    );
    assert_eq!(results[0], "phonk");
}

#[test]
fn cyrillic_funk_still_reaches_the_funk_genre_through_fuzz() {
    let results = hybrid(
        &[track("funk", "Give It Up").genre("Funk")],
        "\u{0444}\u{0430}\u{043d}\u{043a}",
        NONE,
    );
    assert_eq!(results, v(&["funk"]));
}

#[test]
fn the_ph_digraph_highlights_as_one_unit() {
    assert_eq!(
        search_highlight_ranges("Phonk Anthem", "\u{0444}\u{043e}\u{043d}\u{043a}"),
        vec![0..=4]
    );
    assert_eq!(search_highlight_ranges("Fonk!", "phonk"), vec![0..=3]);
}

#[test]
fn a_name_with_ph_is_found_at_every_letter_typed() {
    let library = [
        track("stefani", "Cool").artist("Gwen Stefani"),
        track("foo", "Everlong").artist("Foo Fighters"),
        track("song", "Forever Young").artist("Alphaville"),
        track("stephen", "Hello").artist("Anti-Phon & Stephen"),
    ];
    let found = |query: &str| hybrid(&library, query, &[]);
    let has_song = |query: &str| found(query).contains(&"song".to_owned());
    for length in 1..="Alphaville".len() {
        let typed = &"Alphaville"[..length];
        assert!(has_song(typed), "{typed}");
        let both = format!("forever {typed}");
        assert!(has_song(&both), "{both}");
    }
    assert_eq!(found("step"), ["stephen"]);
    assert_eq!(found("antip"), ["stephen"]);
    let mut both = found("p");
    both.sort();
    assert_eq!(both, ["song", "stephen"]);
    for (name, typed) in [
        ("\u{201C}Alphaville\u{201D}", "alphaville"),
        ("Song\u{2013}Alphaville", "alphaville"),
        ("\u{3010}Phonk\u{3011} Night", "phonk"),
        ("Metamorphosis", "morphosis"),
        ("Streets of Philadelphia", "philadelphia"),
        ("Streets of Philadelphia", "streets of philadelphia"),
        ("Phosphorescent", "phosphorescent"),
        ("Sapphire", "sapphire"),
    ] {
        for length in 1..=typed.len() {
            let typed = &typed[..length];
            assert_eq!(
                hybrid(&[track("named", name)], typed, &[]),
                ["named"],
                "{name}: {typed}"
            );
        }
    }
}
