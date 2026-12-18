// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: ListenBrainzImportTest.kt (ListenBrainzMatcherTest).

use lj_smart::text::artist_sets::NoKnownArtists;
use lj_smart::TrackDescriptor;

use super::{ids, row, track};
use crate::matcher::{ListenMatcher, Match};
use crate::reader::ListenRow;

fn t(id: &str, artist: &str, title: &str) -> TrackDescriptor {
    track(id, artist, title, Some(200_000))
}

fn with_album(id: &str, album: &str, duration_ms: Option<i64>) -> TrackDescriptor {
    TrackDescriptor {
        album: Some(album.to_string()),
        ..track(id, "Band", "Song", duration_ms)
    }
}

pub(crate) fn id(matcher: &mut ListenMatcher, row: &ListenRow) -> Option<String> {
    match matcher.matches(row) {
        Match::Track(index) => Some(matcher.tracks[index].id.clone()),
        _ => None,
    }
}

fn r(artist: &str, title: &str) -> ListenRow {
    row(Some(artist), Some(title), None, None)
}

fn hiding(library: &[TrackDescriptor], hidden: &[&str]) -> ListenMatcher {
    ListenMatcher::with(library, Box::new(NoKnownArtists), &ids(hidden))
}

#[test]
fn matches_case_and_whitespace_and_unicode_forms() {
    let mut m = ListenMatcher::new(&[t("1", "Sigur Rós", "Hoppípolla"), t("2", "AC/DC", "T.N.T.")]);
    // A decomposed ó and í, other case, extra spaces.
    assert_eq!(
        Some("1".into()),
        id(&mut m, &r("  sigur ro\u{301}s ", "HOPPI\u{301}POLLA"))
    );
    assert_eq!(Some("2".into()), id(&mut m, &r("ac/dc", "t.n.t.")));
}

#[test]
fn a_second_pass_drops_credits_version_suffixes_diacritics_and_punctuation() {
    let mut m = ListenMatcher::new(&[
        t("1", "The Beatles", "Here Comes the Sun"),
        t("2", "Daft Punk", "Get Lucky"),
        t("3", "Beyoncé", "Halo"),
        t("4", "Simon & Garfunkel", "The Boxer"),
    ]);
    assert_eq!(
        Some("1".into()),
        id(
            &mut m,
            &r("The Beatles", "Here Comes the Sun (Remastered 2009)")
        )
    );
    assert_eq!(
        Some("1".into()),
        id(&mut m, &r("The Beatles", "Here Comes the Sun - 2019 Mix"))
    );
    assert_eq!(
        Some("2".into()),
        id(
            &mut m,
            &r(
                "Daft Punk feat. Pharrell Williams",
                "Get Lucky (feat. Pharrell Williams)"
            )
        )
    );
    assert_eq!(
        Some("2".into()),
        id(
            &mut m,
            &r("Daft Punk ft. Pharrell", "Get Lucky [Radio Edit]")
        )
    );
    assert_eq!(Some("3".into()), id(&mut m, &r("Beyonce", "Halo")));
    assert_eq!(
        Some("4".into()),
        id(&mut m, &r("Simon and Garfunkel", "The Boxer"))
    );
    assert_eq!(Match::None, m.matches(&r("The Beatles", "Something")));
    assert_eq!(Match::None, m.matches(&row(None, Some("Halo"), None, None)));
}

#[test]
fn the_tracks_own_credited_artists_are_keys_too() {
    let solo = TrackDescriptor {
        artists: vec!["Calvin Harris".into(), "Dua Lipa".into()],
        ..track("1", "Calvin Harris & Dua Lipa", "One Kiss", None)
    };
    let mut m = ListenMatcher::new(&[solo]);
    assert_eq!(
        Some("1".into()),
        id(&mut m, &r("Calvin Harris", "One Kiss"))
    );
    assert_eq!(
        Some("1".into()),
        id(&mut m, &r("Calvin Harris & Dua Lipa", "One Kiss"))
    );
}

#[test]
fn duration_picks_the_closest_version_within_the_tolerance() {
    let mut m = ListenMatcher::new(&[
        track("a", "Band", "Song", Some(180_000)),
        track("b", "Band", "Song", Some(420_000)),
    ]);
    let timed = |d| row(Some("Band"), Some("Song"), None, Some(d));
    assert_eq!(Some("a".into()), id(&mut m, &timed(183_000)));
    assert_eq!(Some("b".into()), id(&mut m, &timed(415_000)));
    assert_eq!(Match::Ambiguous, m.matches(&timed(300_000)));
    // Without a duration two different lengths cannot be told apart.
    assert_eq!(Match::Ambiguous, m.matches(&r("Band", "Song")));
}

#[test]
fn the_release_narrows_candidates_first() {
    let mut m = ListenMatcher::new(&[
        with_album("a", "Live at Home", Some(300_000)),
        with_album("b", "Studio", Some(200_000)),
    ]);
    assert_eq!(
        Some("a".into()),
        id(
            &mut m,
            &row(Some("Band"), Some("Song"), Some("live at home"), None)
        )
    );
    assert_eq!(
        Some("b".into()),
        id(
            &mut m,
            &row(Some("Band"), Some("Song"), Some("Studio"), None)
        )
    );
}

#[test]
fn copies_of_one_recording_resolve_to_the_first_id_without_a_duration() {
    let mut m = ListenMatcher::new(&[
        track("z", "Band", "Song", Some(200_500)),
        track("m", "Band", "Song", Some(200_000)),
    ]);
    assert_eq!(Some("m".into()), id(&mut m, &r("Band", "Song")));
}

#[test]
fn a_shown_copy_takes_the_listen_before_a_hidden_one() {
    // A duplicate merge that hides the other copies leaves them known to the library; the listen
    // belongs to the copy that stayed, whatever its id.
    let copies = [
        track("a", "Band", "Song", Some(200_500)),
        track("b", "Band", "Song", Some(200_000)),
    ];
    let mut m = hiding(&copies, &["a"]);
    assert_eq!(Some("b".into()), id(&mut m, &r("Band", "Song")));
    // With a length on the row too, even where the hidden copy's is the closer one.
    assert_eq!(
        Some("b".into()),
        id(
            &mut m,
            &row(Some("Band"), Some("Song"), None, Some(200_400))
        )
    );
    // A hidden track with no shown copy still takes its listens, and hidden copies among themselves
    // tie as before.
    assert_eq!(
        Some("a".into()),
        id(&mut hiding(&copies[..1], &["a"]), &r("Band", "Song"))
    );
    assert_eq!(
        Some("a".into()),
        id(&mut hiding(&copies, &["a", "b"]), &r("Band", "Song"))
    );
    // The listen's release names the hidden copy's album: the shown copy of the same recording
    // still takes it.
    let albums = [
        with_album("a", "Abbey Road", Some(200_000)),
        with_album("b", "1", Some(200_000)),
    ];
    assert_eq!(
        Some("b".into()),
        id(
            &mut hiding(&albums, &["a"]),
            &row(Some("Band"), Some("Song"), Some("Abbey Road"), None)
        )
    );
    // Another version stays another version: a shown copy too far from the listened length is not
    // taken instead.
    let versions = [
        track("a", "Band", "Song", Some(200_000)),
        track("b", "Band", "Song", Some(420_000)),
    ];
    assert_eq!(
        Some("a".into()),
        id(
            &mut hiding(&versions, &["a"]),
            &row(Some("Band"), Some("Song"), None, Some(200_000))
        )
    );
}

#[test]
fn a_lone_candidate_far_from_the_listened_length_is_another_version() {
    let mut m = ListenMatcher::new(&[track("1", "Band", "Song", Some(200_000))]);
    // An extended mix is not this track: its version marker refuses it, and the length would too.
    assert_ne!(
        Some("1".into()),
        id(
            &mut m,
            &row(
                Some("Band"),
                Some("Song (Extended Mix)"),
                None,
                Some(420_000)
            )
        )
    );
    assert!(!matches!(
        m.matches(&row(
            Some("Band"),
            Some("Song (Extended Mix)"),
            None,
            Some(420_000)
        )),
        Match::Track(_)
    ));
    assert_eq!(
        Match::Ambiguous,
        m.matches(&row(
            Some("Band"),
            Some("Song (Radio Edit)"),
            None,
            Some(420_000)
        ))
    );
    // Rounded or edition-to-edition differences still match.
    assert_eq!(
        Some("1".into()),
        id(
            &mut m,
            &row(Some("Band"), Some("Song"), None, Some(225_000))
        )
    );
    assert_eq!(Some("1".into()), id(&mut m, &r("Band", "Song")));
}

#[test]
fn mapped_names_are_tried_when_the_submitted_ones_find_nothing() {
    let mut m = ListenMatcher::new(&[t("1", "Кино", "Группа крови")]);
    let mapped = ListenRow {
        mapped_artist: Some("Кино".into()),
        mapped_title: Some("Группа крови".into()),
        ..ListenRow::new(1_700_000_000, Some("Kino"), Some("Gruppa krovi"), None)
    };
    assert_eq!(Some("1".into()), id(&mut m, &mapped));
}
