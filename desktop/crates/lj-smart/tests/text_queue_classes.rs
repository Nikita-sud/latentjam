// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of QueueClassesTest.kt (core/smart commonTest, `smart.chain`). The Kotlin builds a
//! snapshot of one-hot tracks; only the rows' metadata matter to the classes, so the rows here
//! are the metadata in the snapshot's row order.

use lj_smart::text::{QueueClasses, TrackMeta};

const GENRES: [&str; 7] = [
    "Russian Pop",
    "Children's Music",
    "Internet Meme",
    "Russian Chanson",
    "Soundtrack; Video Game Music",
    "Ambient; Drone",
    "Eurodance; Dance-Pop",
];

fn paying(seed: usize) -> Vec<&'static str> {
    let metas: Vec<TrackMeta> = GENRES
        .iter()
        .enumerate()
        .map(|(row, genre)| {
            TrackMeta::basic(
                Some(&format!("t{row}")),
                Some(&format!("a{row}")),
                None,
                Some(genre),
                None,
            )
        })
        .collect();
    let refs: Vec<&TrackMeta> = metas.iter().collect();
    let rows = QueueClasses::new(1f32).penalised(&refs, seed);
    let mut out: Vec<&str> = (0..rows.len())
        .filter(|&i| rows[i])
        .map(|i| GENRES[i])
        .collect();
    out.sort_unstable();
    out
}

fn set(v: &[&'static str]) -> Vec<&'static str> {
    let mut s = v.to_vec();
    s.sort_unstable();
    s
}

#[test]
fn a_pop_seed_holds_back_children_songs_and_memes_and_chanson_but_not_dance_music() {
    assert_eq!(
        paying(0),
        set(&["Children's Music", "Internet Meme", "Russian Chanson"])
    );
}

#[test]
fn memes_stay_welcome_after_a_soundtrack_seed() {
    assert_eq!(paying(4), set(&["Children's Music", "Russian Chanson"]));
}

#[test]
fn dance_music_pays_after_a_calm_seed_and_memes_do_not() {
    assert_eq!(
        paying(5),
        set(&[
            "Children's Music",
            "Russian Chanson",
            "Eurodance; Dance-Pop"
        ])
    );
}

#[test]
fn the_seed_kind_never_pays() {
    assert_eq!(paying(3), set(&["Children's Music", "Internet Meme"]));
}

#[test]
fn short_class_words_match_whole_words_only() {
    let metas = [
        TrackMeta::basic(Some("Seed"), Some("Seed"), None, Some("Synth-pop"), None),
        TrackMeta::basic(
            Some("Ghosts Again"),
            Some("Depeche Mode"),
            Some("Memento Mori"),
            Some("Synth-pop"),
            None,
        ),
        TrackMeta::basic(Some("Song"), Some("Band"), None, Some("Post-Rock"), None),
        TrackMeta::basic(
            Some("Song (Radio Edit)"),
            Some("Band"),
            None,
            Some("Pop"),
            None,
        ),
        TrackMeta::basic(Some("Doge Meme"), Some("Someone"), None, Some("Pop"), None),
        TrackMeta::basic(
            Some("Blue"),
            Some("The Birthday Massacre"),
            None,
            Some("Gothic Rock"),
            None,
        ),
    ];
    let refs: Vec<&TrackMeta> = metas.iter().collect();
    let paying = QueueClasses::new(1f32).penalised(&refs, 0);
    let hit: Vec<usize> = (1..=5).filter(|&i| paying[i]).collect();
    assert_eq!(hit, vec![4], "only the real meme pays");
}

// Branches of the hand-written whole-word matcher (`WHOLE_WORDS`).

fn kinds(title: &str, genre: &str) -> Vec<&'static str> {
    lj_smart::text::queue_classes::kinds_of(&TrackMeta::basic(
        Some(title),
        Some("x"),
        None,
        Some(genre),
        None,
    ))
}

#[test]
fn radio_is_a_whole_word_unless_an_edit_mix_or_version_follows() {
    use lj_smart::text::queue_classes::whole_word;
    assert!(whole_word("talk radio", "radio"));
    assert!(whole_word("radio art", "radio"));
    assert!(!whole_word("radiohead", "radio"));
    assert!(!whole_word("song (radio  edit)", "radio"));
    assert!(!whole_word("radio\tmix", "radio"));
    assert!(!whole_word("radio version", "radio"));
    assert!(!whole_word("radio versions", "radio"));
    assert!(whole_word("radio mixtape x radio", "radio"));
    assert!(whole_word("radio-edit", "radio"));
    assert!(whole_word("radio\u{A0}edit", "radio"));
    // A kind lists "radio" only as a whole genre token.
    assert!(kinds("x", "Pop; Radio ").contains(&"spoken"));
    assert!(!kinds("x", "Talk Radio").contains(&"spoken"));
}

#[test]
fn whole_words_look_behind_one_utf16_unit_and_ahead_one_code_point() {
    // A supplementary letter before the word is a low surrogate to the look-behind: no letter.
    assert!(kinds("\u{20000}meme", "pop").contains(&"meme"));
    // After the word the look-ahead reads the whole supplementary letter.
    assert!(!kinds("meme\u{20000}", "pop").contains(&"meme"));
    assert!(!kinds("mémé", "pop").contains(&"meme"));
    assert!(kinds("meme_", "pop").contains(&"meme"));
    assert!(!kinds("ameme", "pop").contains(&"meme"));
    assert!(!kinds("meme2", "pop").contains(&"meme"));
    assert!(kinds("Happy Birthday!", "pop").contains(&"kids"));
    assert!(kinds("x", "anime ost").contains(&"soundMood"));
    assert!(!kinds("x", "ghost").contains(&"soundMood"));
}

#[test]
fn kept_kind_masks_penalise_as_the_metadata_does() {
    // Every kind the stand knows, alone and mixed, and every row as the seed.
    let genres = [
        "Russian Pop",
        "Children's Music",
        "Internet Meme",
        "Russian Chanson",
        "Soundtrack; Video Game Music",
        "Ambient; Drone",
        "Eurodance; Dance-Pop",
        "Lo-Fi; House",
        "Spoken Word",
        "Karaoke",
        "Political",
        "Chill; Meme",
        "",
    ];
    let titles = [
        "t",
        "Happy Birthday",
        "Interview",
        "Radio Edit",
        "OST theme",
    ];
    let metas: Vec<TrackMeta> = genres
        .iter()
        .flat_map(|g| titles.iter().map(move |t| (g, t)))
        .map(|(g, t)| TrackMeta::basic(Some(t), Some("a"), None, Some(g), None))
        .collect();
    let refs: Vec<&TrackMeta> = metas.iter().collect();
    let masks: Vec<u16> = metas
        .iter()
        .map(lj_smart::text::queue_classes::kind_mask)
        .collect();
    let q = QueueClasses::new(1f32);
    for seed in 0..=metas.len() {
        assert_eq!(
            q.penalised(&refs, seed),
            q.penalised_by_masks(&masks, seed),
            "seed {seed}"
        );
    }
}
