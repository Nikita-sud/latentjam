// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of MetadataRerankTest.kt (core/smart commonTest, `smart.chain`), with branch tests of the
//! hand-written title patterns and of `songVersionKey`.

use lj_smart::text::genres;
use lj_smart::text::metadata::{
    self, adjust_multiplier, normalize_title, seed_genre_support, seed_intent_multiplier,
    song_version_key, CROSS_GENRE_MALUS, SAME_ARTIST_BONUS, SAME_GENRE_BONUS,
    SEED_CROSS_GENRE_PENALTY, SEED_GENRE_PREFIX_TARGET,
};
use lj_smart::text::{TrackMeta, TrackMetaFields};
use lj_smart::TrackDescriptor;

fn meta_titled(title: &str, genre: Option<&str>) -> TrackMeta {
    TrackMeta::basic(Some(title), Some("Artist"), None, genre, None)
}

fn meta(genre: Option<&str>) -> TrackMeta {
    meta_titled("Track", genre)
}

fn set(values: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = values.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

fn sorted(values: &[String]) -> Vec<String> {
    let mut v = values.to_vec();
    v.sort();
    v
}

fn with_languages(m: &TrackMeta, languages: &[&str]) -> TrackMeta {
    m.copy(|f| f.artist_languages = Some(languages.iter().map(|s| s.to_string()).collect()))
}

fn close(want: f32, got: f32, tolerance: f32) {
    assert!((want - got).abs() <= tolerance, "{want} vs {got}");
}

#[test]
fn a_copied_track_recomputes_its_genre_families_from_the_edited_tag() {
    let original = meta(Some("Trip Hop; Rock / House"));
    let edited = original.copy(|f| f.genre = Some("Classical; Orchestral".to_string()));
    assert_eq!(
        genres::families(original.fields().genre.as_deref()),
        original.genre_families()
    );
    assert_eq!(sorted(edited.genre_families()), set(&["classical"]));
    assert_eq!(
        sorted(original.genre_families()),
        set(&["electronic", "hiphop", "rock", "dance"])
    );
    assert!(original
        .copy(|f| f.genre = None)
        .genre_families()
        .is_empty());
}

#[test]
fn versions_of_one_song_share_a_title_and_a_movement_keeps_its_own() {
    for version in [
        "Moves Like Jagger - Studio Recording From The Voice Performance",
        "Moves Like Jagger - Remix",
        "Moves Like Jagger (feat. Christina Aguilera)",
        "Moves Like Jagger - Radio Edit - Remastered 2011",
        "Moves Like Jagger \u{2013} Live",
    ] {
        assert_eq!(
            normalize_title(Some(version), false),
            "moves like jagger",
            "{version}"
        );
    }
    assert_eq!(
        normalize_title(Some("Piano Sonata No. 14 - I. Adagio sostenuto"), false),
        "piano sonata no. 14 - i. adagio sostenuto"
    );
    assert_eq!(
        normalize_title(Some("Nowadays/Hot Honey Rag - Medley Title"), false),
        "nowadays/hot honey rag - medley title"
    );
    // A title that is nothing but a version word stays what it is.
    assert_eq!(normalize_title(Some("Remix"), false), "remix");
}

#[test]
fn the_v2_version_key_keeps_a_part_or_piece_bracket_like_reference_strip_brackets() {
    let cases: [(Option<&str>, &str); 40] = [
        (Some("Song (Pt. 2)"), "song pt. 2"),
        (Some("Song (pt. 1)"), "song pt. 1"),
        (Some("Song (Part II)"), "song part ii"),
        (Some("Song [Vol.3]"), "song vol.3"),
        (Some("Song (Volume 12) - Remastered 2011"), "song volume 12"),
        (Some("Symphony No. 5 (Movement 4)"), "symphony no. 5 movement 4"),
        (Some("Song (Mvt. iv)"), "song mvt. iv"),
        (Some("Track (Intro)"), "track intro"),
        (Some("Track (Interlude)"), "track interlude"),
        (Some("Track (Outro) [Live]"), "track outro"),
        (Some("Song (Reprise)"), "song reprise"),
        (Some("Prelude (Overture)"), "prelude overture"),
        (Some("Skit (skit)"), "skit skit"),
        (Some("Song (Remix)"), "song"),
        (Some("Song (Live at Wembley)"), "song"),
        (Some("Song (feat. X) (Pt. 3)"), "song pt. 3"),
        (Some("Song (Part 2\u{00e9})"), "song"),
        (Some("Song (part2)"), "song part2"),
        (Some("Song (apart 2)"), "song"),
        (Some("Song (Act 1, Scene 2)"), "song act 1, scene 2"),
        (Some("Song (Chapter 7) - Radio Edit"), "song chapter 7"),
        (Some("Song (Chap. 3)"), "song chap. 3"),
        (Some("Song (intro mix)"), "song intro mix"),
        (Some("Song (introduction)"), "song"),
        (Some("Song (Partial 2)"), "song"),
        (Some("Song (pt 2) - Live"), "song pt 2"),
        (Some("Song\u{00a0}(Pt. 2)\u{00a0}"), "song pt. 2"),
        (Some("Song (Part X)"), "song part x"),
        (Some("Song (Part XI)"), "song part xi"),
        (Some("Song (Part 2_)"), "song"),
        (Some("(Pt. 1)"), "pt. 1"),
        (Some("(Remix)"), ""),
        (Some("Song (vol. iii) [bonus]"), "song vol. iii"),
        (Some("Song (Movement \u{0663})"), "song"),
        (Some("Song (outro)  - acoustic version"), "song outro"),
        (Some("\u{041f}\u{0435}\u{0441}\u{043d}\u{044f} (\u{0447}\u{0430}\u{0441}\u{0442}\u{044c} 2)"), "\u{043f}\u{0435}\u{0441}\u{043d}\u{044f}"),
        (Some("Song (Act IV)"), "song act iv"),
        (Some("Song ((Pt. 2))"), "song ( pt. 2 )"),
        (Some(""), ""),
        (None, ""),
    ];
    for (title, expected) in cases {
        assert_eq!(normalize_title(title, true), expected, "{title:?}");
    }
    // v1 (the shipped models) still drops every bracket.
    assert_eq!(normalize_title(Some("Song (Pt. 2)"), false), "song");
}

#[test]
fn supported_seed_family_softly_penalizes_an_early_cross_family_candidate() {
    let seed_genre = genres::families(Some("Brazilian Phonk"));
    let mut pool: Vec<TrackMeta> = (0..6).map(|_| meta(Some("Phonk"))).collect();
    pool.push(meta(Some("House")));
    let support = seed_genre_support(&seed_genre, &pool);
    assert_eq!(support, 6);
    assert_eq!(
        seed_intent_multiplier(&seed_genre, support, 2, &meta(Some("House"))),
        SEED_CROSS_GENRE_PENALTY
    );
}

#[test]
fn unsupported_or_completed_seed_prefix_stays_neutral() {
    let seed_genre = genres::families(Some("Brazilian Phonk"));
    let dance = meta(Some("House"));
    assert_eq!(seed_intent_multiplier(&seed_genre, 5, 0, &dance), 1f32);
    assert_eq!(
        seed_intent_multiplier(&seed_genre, 20, SEED_GENRE_PREFIX_TARGET, &dance),
        1f32
    );
}

#[test]
fn title_genre_bait_is_irrelevant_to_the_seed_guard() {
    let seed_genre = genres::families(Some("Brazilian Phonk"));
    let candidate = meta_titled("Jazz Techno Classical Mix", Some("Phonk"));
    assert_eq!(seed_intent_multiplier(&seed_genre, 12, 0, &candidate), 1f32);
}

#[test]
fn same_album_is_diversified_softly_instead_of_vetoed() {
    let seed = TrackMeta::basic(
        Some("Seed"),
        Some("Artist"),
        Some("Album"),
        Some("Rock"),
        Some(1990),
    );
    let neighbour = TrackMeta::basic(
        Some("Neighbour"),
        Some("Artist"),
        Some("Album"),
        Some("Rock"),
        Some(1990),
    );
    assert!(
        adjust_multiplier(&seed, &neighbour) > 0.5f32,
        "a genuine same-album neighbour must remain competitive"
    );
}

#[test]
fn same_artist_is_a_modest_first_hop_confidence_signal() {
    let seed = TrackMeta::basic(Some("Seed"), Some("Band"), Some("First"), None, None);
    let neighbour = TrackMeta::basic(Some("Neighbour"), Some("band"), Some("Second"), None, None);
    assert_eq!(adjust_multiplier(&seed, &neighbour), SAME_ARTIST_BONUS);
}

#[test]
fn artist_identity_normalizes_case_edge_whitespace_and_repeated_whitespace() {
    let seed = TrackMeta::basic(Some("Seed"), Some("  The   Band\t"), None, None, None);
    let neighbour = TrackMeta::basic(Some("Neighbour"), Some("the band"), None, None, None);
    assert_eq!(seed.artist_key(), "the band");
    assert_eq!(seed.artist_key(), neighbour.artist_key());
    assert_eq!(adjust_multiplier(&seed, &neighbour), SAME_ARTIST_BONUS);
}

#[test]
fn genre_families_compare_by_overlap_and_score_softly() {
    let rock = meta(Some("Rock"));
    let metal = meta(Some("Metalcore"));
    let jazz = meta(Some("Jazz"));
    let half = meta(Some("Rock; Jazz"));
    let same = adjust_multiplier(&rock, &metal);
    assert_eq!(
        adjust_multiplier(&rock, &rock),
        same,
        "a sub-genre carries its parent"
    );
    close(
        CROSS_GENRE_MALUS / SAME_GENRE_BONUS,
        adjust_multiplier(&rock, &jazz) / same,
        1e-6,
    );
    assert_eq!(
        adjust_multiplier(&rock, &half),
        same,
        "nested sets overlap fully"
    );
    let pop = meta(Some("Pop; Jazz"));
    let partial = adjust_multiplier(&half, &pop) / same;
    assert!(
        partial > CROSS_GENRE_MALUS / SAME_GENRE_BONUS && partial < 1f32,
        "partial overlap: {partial}"
    );
}

#[test]
fn languages_compare_as_sets_with_the_script_as_the_fallback() {
    let base = meta(None);
    let duo = with_languages(&base, &["ru", "en"]);
    let english = with_languages(&base, &["en"]);
    let instrumental = with_languages(&base, &["instrumental"]);
    assert!(duo.shares_language_with(&english));
    assert_eq!(
        instrumental.languages(),
        &[english.language().to_string()],
        "instrumental is no sung language"
    );
    assert_eq!(base.languages(), &[base.language().to_string()]);
    assert_eq!(
        with_languages(&base, &["ru"]).languages(),
        &["ru".to_string()]
    );
    assert!(with_languages(&base, &["ru"]).shares_language_with(&duo));
    assert!(!with_languages(&base, &["ja"]).shares_language_with(&duo));
}

#[test]
fn a_pack_language_never_meets_the_script_guess_of_an_unknown_artist_as_a_different_language() {
    let known = TrackMeta::new(TrackMetaFields {
        title: Some("Обійми".to_string()),
        artist: Some("Океан Ельзи".to_string()),
        genre: Some("Rock".to_string()),
        year: Some(2007),
        artist_languages: Some(vec!["uk".to_string()]),
        ..TrackMetaFields::default()
    });
    let unknown = TrackMeta::basic(
        Some("Пісня"),
        Some("Невідомий гурт"),
        None,
        Some("Rock"),
        Some(2007),
    );
    assert!(
        known.shares_language_with(&unknown),
        "both Cyrillic: compared by script"
    );
    let romanian = TrackMeta::new(TrackMetaFields {
        title: Some("Dragostea".to_string()),
        artist: Some("Known".to_string()),
        artist_languages: Some(vec!["ro".to_string()]),
        ..TrackMetaFields::default()
    });
    assert!(romanian.shares_language_with(&TrackMeta::basic(
        Some("Cântec"),
        Some("Indie"),
        None,
        None,
        None
    )));
    assert!(
        !known.shares_language_with(&TrackMeta::basic(
            Some("Song"),
            Some("Indie"),
            None,
            None,
            None
        )),
        "Cyrillic against Latin"
    );
    let instrumental = with_languages(&meta(None), &["instrumental"]);
    assert_eq!(
        meta(None).shares_language_with(&meta(None)),
        instrumental.shares_language_with(&meta(None))
    );
}

#[test]
fn a_credit_with_no_artist_repeats_by_its_placeholder_identity() {
    let untagged = TrackMeta::new(TrackMetaFields {
        title: Some("Song".to_string()),
        album: Some("Album".to_string()),
        dedup_key: Some(("~album".to_string(), "song".to_string())),
        ..TrackMetaFields::default()
    });
    assert_eq!(
        untagged.title_artist_key(),
        Some(&("~album".to_string(), "song".to_string()))
    );
    assert!(
        untagged.artists().is_empty(),
        "a placeholder identity is never an artist"
    );
    let tagged = TrackMeta::new(TrackMetaFields {
        title: Some("Song".to_string()),
        artist: Some("Artist".to_string()),
        dedup_key: Some(("~x".to_string(), "song".to_string())),
        ..TrackMetaFields::default()
    });
    assert_eq!(
        tagged.title_artist_key(),
        Some(&("artist".to_string(), "song".to_string()))
    );
}

// Branches of the hand-written patterns (not in the Kotlin test).

#[test]
fn v1_brackets_take_ascii_spaces_only_and_need_a_closer_before_another_opener() {
    assert_eq!(
        normalize_title(Some("a\u{A0}(b)\u{A0}c"), false),
        "a\u{A0} \u{A0}c"
    );
    assert_eq!(normalize_title(Some("a (b (c) d"), false), "a (b d");
    assert_eq!(normalize_title(Some("a (b] c"), false), "a c");
    assert_eq!(normalize_title(Some("a [b c"), false), "a [b c");
    assert_eq!(normalize_title(Some("a ()b"), false), "a b");
    assert_eq!(normalize_title(Some("(x)(y)z"), false), "z");
}

#[test]
fn the_version_suffix_needs_spaced_dashes_a_bounded_word_and_no_later_dash() {
    assert_eq!(normalize_title(Some("Song -Remix"), false), "song -remix");
    assert_eq!(
        normalize_title(Some("Song - Remixed"), false),
        "song - remixed"
    );
    assert_eq!(normalize_title(Some("Song \u{2014} Mono"), false), "song");
    assert_eq!(
        normalize_title(Some("Song - Remix - Part One"), false),
        "song - remix - part one"
    );
    assert_eq!(normalize_title(Some("Song - Live - Live"), false), "song");
    assert_eq!(normalize_title(Some("Song - Écho live"), false), "song");
    assert_eq!(
        normalize_title(Some("Song - live_mix"), false),
        "song - live_mix"
    );
    assert_eq!(normalize_title(Some("Song\t-\tdemo"), false), "song");
    assert_eq!(
        normalize_title(Some("Song\u{A0}-\u{A0}demo"), false),
        "song\u{A0}-\u{A0}demo"
    );
    assert_eq!(normalize_title(Some(" - Live"), false), "- live");
    assert_eq!(normalize_title(Some("  Song  ( x )  "), false), "song");
}

#[test]
fn the_song_version_key_falls_back_to_the_id() {
    let mut track = TrackDescriptor::new("t1");
    track.title = Some("Song (Pt. 2) - Live".to_string());
    track.artist = Some("The  Band".to_string());
    assert_eq!(song_version_key(&track, None, false), "the band|song");
    assert_eq!(song_version_key(&track, None, true), "the band|song pt. 2");
    track.artists = vec!["Singer".to_string(), "Other".to_string()];
    assert_eq!(song_version_key(&track, None, false), "singer|song");
    assert_eq!(song_version_key(&track, Some("key"), false), "key|song");
    assert_eq!(song_version_key(&track, Some(""), false), "id:t1");
    track.title = Some("(Remix)".to_string());
    assert_eq!(song_version_key(&track, None, false), "id:t1");
    assert_eq!(metadata::habit_artist_key(&track), "singer");
}

#[test]
fn the_era_term_reads_the_original_year_first() {
    let a = TrackMeta::new(TrackMetaFields {
        year: Some(2020),
        original_year: Some(1970),
        ..TrackMetaFields::default()
    });
    let b = TrackMeta::basic(None, None, None, None, Some(1990));
    assert_eq!(a.era_year(), Some(1970));
    // 1 - 0.04 * 20 / 10 in f32.
    assert_eq!(adjust_multiplier(&a, &b), 1f32 - 0.04f32 * 20f32 / 10f32);
}
