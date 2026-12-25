// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: ArtistCreditsTest.kt

use std::collections::HashSet;

use lj_tags::artist_credits;
use lj_tags::kt;

/// Stands in for the MusicBrainz artist list: the names it knows, compared case-insensitively.
fn knowing(names: &[&str]) -> impl Fn(&str) -> bool {
    let known: HashSet<String> = names.iter().map(|n| kt::lowercase(n)).collect();
    move |name: &str| known.contains(&kt::lowercase(name))
}

fn nobody() -> impl Fn(&str) -> bool {
    knowing(&[])
}

fn split(credit: &str, known: &dyn Fn(&str) -> bool) -> Vec<String> {
    artist_credits::split(credit, known)
}

#[test]
fn a_comma_list_names_every_artist() {
    assert_eq!(
        vec!["Gorillaz", "Elton John"],
        split("Gorillaz, Elton John", &nobody())
    );
}

#[test]
fn featuring_and_joiners_name_every_artist() {
    assert_eq!(
        vec!["Dr. Dre", "Snoop Dogg", "Nate Dogg"],
        split("Dr. Dre feat. Snoop Dogg & Nate Dogg", &nobody())
    );
    assert_eq!(
        vec!["Marshmello", "Anne-Marie"],
        split("Marshmello x Anne-Marie", &nobody())
    );
    assert_eq!(vec!["YOASOBI", "Ado"], split("YOASOBI × Ado", &nobody()));
    assert_eq!(
        vec!["Don Omar", "Tego Calderon"],
        split("Don Omar ft. Tego Calderon", &nobody())
    );
    assert_eq!(
        vec!["Кипелов", "Маврин"],
        split("Кипелов и Маврин", &nobody())
    );
}

#[test]
fn a_band_the_list_knows_stays_whole() {
    let list = knowing(&["Earth, Wind & Fire", "Король и Шут"]);
    assert_eq!(
        vec!["Earth, Wind & Fire"],
        split("Earth, Wind & Fire", &list)
    );
    assert_eq!(vec!["Король и Шут"], split("Король и Шут", &list));
}

#[test]
fn a_known_name_inside_a_longer_credit_stays_whole() {
    let list = knowing(&["Macklemore & Ryan Lewis", "Grover Washington, Jr."]);
    assert_eq!(
        vec!["Macklemore & Ryan Lewis", "Wanz"],
        split("Macklemore & Ryan Lewis feat. Wanz", &list)
    );
    assert_eq!(
        vec!["Grover Washington, Jr.", "Bill Withers"],
        split("Grover Washington, Jr., Bill Withers", &list)
    );
}

#[test]
fn an_ampersand_still_finds_a_band_the_list_spells_with_and() {
    assert_eq!(
        vec!["Simon & Garfunkel"],
        split("Simon & Garfunkel", &knowing(&["Simon and Garfunkel"]))
    );
    assert_eq!(
        vec!["Simon and Garfunkel"],
        split("Simon and Garfunkel", &knowing(&["Simon & Garfunkel"]))
    );
}

#[test]
fn a_backing_band_stays_with_its_leader() {
    assert_eq!(
        vec!["Freud and the Suicidal Vampires"],
        split("Freud and the Suicidal Vampires", &nobody())
    );
    assert_eq!(
        vec!["Van Alexander & His Orchestra"],
        split("Van Alexander & His Orchestra", &nobody())
    );
    assert_eq!(vec!["Чиж & Co"], split("Чиж & Co", &nobody()));
    // A rapper called I-20 is not the Italian article "i".
    assert_eq!(
        vec!["Ludacris", "Mystikal", "I-20"],
        split("Ludacris feat. Mystikal and I-20", &nobody())
    );
}

#[test]
fn separators_inside_brackets_belong_to_the_note() {
    assert_eq!(
        vec![
            "Andrew Underberg",
            "Sam Haft (performed by Darren Criss, Shoba Narayan)"
        ],
        split(
            "Andrew Underberg & Sam Haft (performed by Darren Criss, Shoba Narayan)",
            &nobody()
        )
    );
}

#[test]
fn symbols_inside_a_name_never_split_it() {
    assert_eq!(vec!["AC/DC"], split("AC/DC", &nobody()));
    assert_eq!(vec!["Malcolm X"], split("Malcolm X", &nobody()));
    assert_eq!(
        vec!["C+C Music Factory", "Freedom Williams"],
        split("C+C Music Factory featuring Freedom Williams", &nobody())
    );
}

#[test]
fn a_credit_naming_one_artist_is_returned_as_written() {
    assert_eq!(vec!["Gorillaz"], split("Gorillaz", &nobody()));
}

#[test]
fn a_name_that_ends_in_a_separator_word_keeps_it_and_the_next_separator_splits() {
    // "X" and "Feat" are words of these names, not separators.
    let known = |_: &str| false;
    assert_eq!(
        vec!["Lil Nas X", "Jack Harlow"],
        split("Lil Nas X & Jack Harlow", &known)
    );
    assert_eq!(
        vec!["Lil Nas X", "Billy Ray Cyrus"],
        split("Lil Nas X feat. Billy Ray Cyrus", &known)
    );
    assert_eq!(
        vec!["Jack Harlow", "Lil Nas X", "Billy Ray Cyrus"],
        split("Jack Harlow feat. Lil Nas X & Billy Ray Cyrus", &known)
    );
    assert_eq!(
        vec!["Little Feat", "Bonnie Raitt"],
        split("Little Feat & Bonnie Raitt", &known)
    );
    assert_eq!(
        vec!["Lil Nas X", "Jack Harlow"],
        split("Lil Nas X, Jack Harlow", &known)
    );
    // Between two names the same words still separate.
    assert_eq!(vec!["Skrillex", "Diplo"], split("Skrillex x Diplo", &known));
    assert_eq!(vec!["Jay", "Kanye"], split("Jay feat. Kanye", &known));
    assert_eq!(
        vec!["Billy Ray Cyrus", "Lil Nas X"],
        split("Billy Ray Cyrus & Lil Nas X", &known)
    );
}

#[test]
fn a_name_that_starts_with_a_separator_word_keeps_it_and_the_separator_before_it_splits() {
    // Two separator words in a row: the one that reads like a word of a name is one.
    let known = |_: &str| false;
    assert_eq!(
        vec!["Eminem", "X Ambassadors"],
        split("Eminem feat. X Ambassadors", &known)
    );
    assert_eq!(
        vec!["Diplo", "X Ambassadors"],
        split("Diplo x X Ambassadors", &known)
    );
    assert_eq!(vec!["hide", "X Japan"], split("hide with X Japan", &known));
    assert_eq!(vec!["A", "And One"], split("A feat. And One", &known));
    assert_eq!(vec!["A", "X", "B"], split("A feat. X & B", &known));
    assert_eq!(
        vec!["Kygo", "X Ambassadors"],
        split("Kygo & X Ambassadors", &known)
    );
    assert_eq!(
        vec!["EMINEM", "X AMBASSADORS"],
        split("EMINEM FEAT. X AMBASSADORS", &known)
    );
    // And the name that ends in one, before another separator word.
    assert_eq!(
        vec!["Lil Nas X", "Diplo"],
        split("Lil Nas X x Diplo", &known)
    );
    assert_eq!(
        vec!["Lil Nas X", "Jack Harlow"],
        split("Lil Nas X and Jack Harlow", &known)
    );
    assert_eq!(
        vec!["Little Feat", "Bonnie Raitt"],
        split("Little Feat with Bonnie Raitt", &known)
    );
    assert_eq!(
        vec!["LIL NAS X", "BILLY RAY CYRUS"],
        split("LIL NAS X FEAT. BILLY RAY CYRUS", &known)
    );
}

#[test]
fn a_credit_of_very_many_names_asks_the_list_a_bounded_number_of_times() {
    let names: Vec<String> = (0..400).map(|i| format!("Name {i}")).collect();
    let whole = names.join(", ");
    let asked = std::cell::Cell::new(0usize);
    let counting = |_: &str| {
        asked.set(asked.get() + 1);
        false
    };
    assert_eq!(names, split(&whole, &counting));
    assert!(asked.get() < 400 * 40, "asked {} times", asked.get());
    // Names of several parts stay whole there, and so does the credit the list knows whole.
    let band = "Earth, Wind & Fire";
    let found = split(&format!("{whole}, {band}"), &knowing(&[band]));
    assert_eq!(401, found.len());
    assert_eq!(band, found[400]);
    assert_eq!(vec![whole.clone()], split(&whole, &knowing(&[&whole])));
}

#[test]
fn guests_are_told_apart_by_any_space() {
    assert_eq!(
        vec!["歌手A", "歌手B"],
        split("歌手A\u{3000}feat.\u{3000}歌手B", &nobody())
    );
    assert_eq!(
        vec!["Jay", "Kanye"],
        split("Jay\u{A0}feat. Kanye", &nobody())
    );
}
