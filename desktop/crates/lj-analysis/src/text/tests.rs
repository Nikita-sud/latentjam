// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Ports of TextMetadataTest.kt.

use super::*;

#[allow(clippy::too_many_arguments)]
fn ms(
    genre: Option<&str>,
    artist: Option<&str>,
    title: Option<&str>,
    year: Option<i32>,
    original_year: Option<i32>,
    language: Option<&str>,
    artist_language: Option<&str>,
    artist_decade: Option<i32>,
) -> String {
    metadata_string(
        genre,
        artist,
        title,
        year,
        original_year,
        language,
        artist_language,
        artist_decade,
        true,
    )
}

fn simple(genre: &str, artist: Option<&str>, title: Option<&str>, year: i32) -> String {
    ms(
        Some(genre),
        artist,
        title,
        Some(year),
        None,
        None,
        None,
        None,
    )
}

#[test]
fn genre_bait_in_a_title_cannot_enter_the_trusted_text_embedding() {
    let clean = simple("Soul", Some("Example Artist"), Some("Ordinary Song"), 1972);
    let bait = simple(
        "Soul",
        Some("Example Artist"),
        Some("Hard Techno Mix"),
        1972,
    );
    assert_eq!("Soul; Example Artist; 1972", clean);
    assert_eq!(clean, bait);
}

#[test]
fn the_original_year_outranks_the_edition_year_and_a_language_tag_becomes_a_word() {
    assert_eq!(
        "Pop; 5sta Family; 2017; russian",
        ms(
            Some("Pop"),
            Some("5sta Family"),
            Some("Снова вместе"),
            Some(2017),
            Some(2017),
            Some("rus"),
            None,
            None
        )
    );
    assert_eq!(
        "Rock; Band; 1987",
        ms(
            Some("Rock"),
            Some("Band"),
            Some("Song"),
            Some(2012),
            Some(1987),
            None,
            None,
            None
        )
    );
    assert_eq!(
        Some("english"),
        language_word(Some("en-US"), None, None, None)
    );
    assert_eq!(
        Some("instrumental"),
        language_word(Some("zxx"), None, None, None)
    );
    assert_eq!(
        Some("russian"),
        language_word(Some("rus; eng"), None, None, None)
    );
}

#[test]
fn without_a_tag_the_script_speaks_and_latin_stays_silent() {
    assert_eq!(
        "Pop; Кино; 1988; russian",
        simple("Pop", Some("Кино"), Some("Группа крови"), 1988)
    );
    assert_eq!(
        "Anime OST; 2009; japanese",
        simple("Anime OST", None, Some("紅蓮の弓矢"), 2009)
    );
    assert_eq!(
        "Pop; Akcent; 2006",
        simple("Pop", Some("Akcent"), Some("Buchet de trandafiri"), 2006)
    );
    assert_eq!(
        "Soul; Example Artist; 1972",
        simple(
            "Soul",
            Some("Example Artist"),
            Some("Hard Techno Mix"),
            1972
        )
    );
    assert_eq!(
        "Soul; Example Artist; 1972",
        ms(
            Some("Soul"),
            Some("Example Artist"),
            None,
            Some(1972),
            None,
            Some("not a language"),
            None,
            None
        )
    );
}

#[test]
fn the_packs_language_speaks_when_the_tag_is_silent_and_before_the_script() {
    assert_eq!(
        "Pop; Akcent; 2006; romanian",
        ms(
            Some("Pop"),
            Some("Akcent"),
            Some("Buchet de trandafiri"),
            Some(2006),
            None,
            None,
            Some("ro"),
            None
        )
    );
    assert_eq!(
        "Pop; Akcent; 2006; english",
        ms(
            Some("Pop"),
            Some("Akcent"),
            Some("That's My Name"),
            Some(2006),
            None,
            Some("eng"),
            Some("ro"),
            None
        )
    );
    assert_eq!(
        "Rock; Океан Ельзи; 2003; ukrainian",
        ms(
            Some("Rock"),
            Some("Океан Ельзи"),
            Some("Там, де нас нема"),
            Some(2003),
            None,
            None,
            Some("uk"),
            None
        )
    );
    assert_eq!(
        "Pop; Кино; 1988; russian",
        ms(
            Some("Pop"),
            Some("Кино"),
            Some("Группа крови"),
            Some(1988),
            None,
            None,
            Some("xx"),
            None
        )
    );
}

#[test]
fn a_track_without_any_year_ends_in_the_artists_decade() {
    assert_eq!(
        "Disco; ABBA; english; 1980s",
        ms(
            Some("Disco"),
            Some("ABBA"),
            Some("Song"),
            None,
            None,
            None,
            Some("en"),
            Some(1980)
        )
    );
    assert_eq!(
        "Disco; ABBA; 1976; english",
        ms(
            Some("Disco"),
            Some("ABBA"),
            Some("Song"),
            Some(1976),
            None,
            None,
            Some("en"),
            Some(1980)
        )
    );
    assert_eq!(
        "Disco; ABBA; 1976; english",
        ms(
            Some("Disco"),
            Some("ABBA"),
            Some("Song"),
            None,
            Some(1976),
            None,
            Some("en"),
            Some(1980)
        )
    );
    assert_eq!(
        "1980s",
        ms(None, None, None, None, None, None, None, Some(1980))
    );
}

#[test]
fn every_language_the_pack_can_name_has_a_word() {
    for code in knowledge::LANGUAGES {
        assert!(
            language_word(None, None, None, Some(code)).is_some(),
            "{code}"
        );
    }
}

#[test]
fn semantic_text_drops_only_the_artist_and_blank_fields_are_kotlin_blank() {
    assert_eq!(
        "Pop; 1988; russian",
        metadata_string(
            Some("Pop"),
            Some("Кино"),
            Some("Группа крови"),
            Some(1988),
            None,
            None,
            None,
            None,
            false
        )
    );
    // A genre of Kotlin whitespace only is blank; a field is otherwise kept as it is, untrimmed.
    assert_eq!(
        " Rock ; 1999",
        ms(
            Some(" Rock "),
            Some("\u{1C}"),
            None,
            Some(1999),
            None,
            None,
            None,
            None
        )
    );
    // Zero and negative years are unknown.
    assert_eq!(
        "Rock",
        ms(
            Some("Rock"),
            None,
            None,
            Some(0),
            Some(-1),
            None,
            None,
            None
        )
    );
}

#[test]
fn pooling_is_the_phones_float_arithmetic() {
    // Two tokens: the mean is (1, 3, 0…)/1 after the float reciprocal, then unit length.
    let mut tokens = vec![0f32; 2 * TEXT_DIM];
    tokens[0] = 0.5;
    tokens[1] = 2.0;
    tokens[TEXT_DIM] = 1.5;
    tokens[TEXT_DIM + 1] = 4.0;
    let v = mean_pool_normalize(&tokens, 2);
    let norm = (1.0f64 * 1.0 + 3.0 * 3.0).sqrt() as f32;
    assert_eq!(v[0], 1.0f32 / norm);
    assert_eq!(v[1], 3.0f32 / norm);
    assert!(v[2..].iter().all(|&x| x == 0.0));
    // An all-zero mean stays zero instead of dividing by zero.
    assert!(mean_pool_normalize(&[0f32; TEXT_DIM], 1)
        .iter()
        .all(|&x| x == 0.0));
}

// BertWordPieceTokenizerTest: the reference tokenizer's ids for the fixture strings, with the
// shipped vocabulary and the class's default length of 512.
fn shipped_vocab() -> Option<std::collections::HashMap<String, i32>> {
    let path = crate::assets::models_dir().join(crate::assets::TEXT_VOCAB);
    match std::fs::read_to_string(&path) {
        Ok(text) => Some(Tokenizer::parse_vocab(&text)),
        Err(_) => {
            eprintln!("note: {} not found; skipped", path.display());
            None
        }
    }
}

#[test]
fn matches_the_reference_tokenizer_on_every_fixture() {
    let Some(vocab) = shipped_vocab() else { return };
    let path = crate::testutil::repo_root()
        .join("core/smart/src/androidHostTest/resources/tokenizer_fixtures.tsv");
    let Ok(fixtures) = std::fs::read_to_string(&path) else {
        eprintln!("note: {} not found; skipped", path.display());
        return;
    };
    let tokenizer = Tokenizer::new(vocab, 512).unwrap();
    // Java's readLines: \n, \r\n and \r end a line.
    let lines: Vec<&str> = fixtures
        .split(['\n', '\r'])
        .filter(|l| !l.is_empty())
        .collect();
    assert!(
        lines.len() > 100,
        "expected the full library in the fixture, got {}",
        lines.len()
    );
    let mut mismatches = Vec::new();
    for line in &lines {
        let tab = line.rfind('\t').unwrap();
        let expected: Vec<i32> = line[tab + 1..]
            .split(',')
            .map(|n| n.parse().unwrap())
            .collect();
        let actual = tokenizer.encode(&line[..tab]);
        if actual != expected {
            mismatches.push(format!(
                "{}\n  expected={expected:?}\n    actual={actual:?}",
                &line[..tab]
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{}/{} strings tokenize differently:\n{}",
        mismatches.len(),
        lines.len(),
        mismatches[..mismatches.len().min(5)].join("\n")
    );
}

#[test]
fn blank_input_is_still_wrapped_in_cls_and_sep() {
    let Some(vocab) = shipped_vocab() else { return };
    let (cls, sep) = (vocab["[CLS]"], vocab["[SEP]"]);
    assert_eq!(Tokenizer::new(vocab, 512).unwrap().encode(""), [cls, sep]);
}

#[test]
fn an_over_long_word_collapses_to_a_single_unk() {
    let Some(vocab) = shipped_vocab() else { return };
    let (cls, unk, sep) = (vocab["[CLS]"], vocab["[UNK]"], vocab["[SEP]"]);
    assert_eq!(
        Tokenizer::new(vocab, 512).unwrap().encode(&"a".repeat(150)),
        [cls, unk, sep]
    );
}

// CleanModelAssetsTest, the checks that concern this crate (the iOS copy and the SHA-256 line are
// the phone build's; std has no SHA-256).
#[test]
fn the_shipped_assets_are_the_versions_this_crate_stores() {
    let dir = crate::assets::models_dir();
    let Ok(version) = std::fs::read_to_string(dir.join(crate::assets::EMBEDDING_VERSION)) else {
        eprintln!("note: no assets in {}; skipped", dir.display());
        return;
    };
    assert_eq!(version.trim(), crate::audio::AUDIO_MODEL_VERSION);
    let text = std::fs::read_to_string(dir.join(crate::assets::TEXT_ENCODER_VERSION)).unwrap();
    assert_eq!(text.trim(), TEXT_INDEX_VERSION);
    let semantic = std::fs::read_to_string(dir.join(crate::assets::SEMANTIC_VERSION)).unwrap();
    assert!(semantic.lines().any(|l| l == "labels=27"));
    assert_eq!(
        crate::semantic::trained_encoder(&semantic),
        Some(crate::audio::AUDIO_MODEL_VERSION)
    );
    let len = |name: &str| std::fs::metadata(dir.join(name)).unwrap().len();
    assert_eq!(len(crate::assets::SEMANTIC_HEAD), 104_146);
    assert_eq!(len(crate::assets::AUDIO_MODEL), 3_323_667);
    // Every model loads, and the scheduler's loader accepts the set.
    let models = crate::scheduler::Models::load(&dir).unwrap();
    assert!(models.text.is_some() && models.head.is_some() && models.knowledge.is_some());
}
