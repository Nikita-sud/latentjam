// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

// Kotlin: ListenBrainzFixesTest.kt: the import check's findings as regression tests on a synthetic
// library: credits as artist sets (M1), double scrobbles (L1), other versions (L2), a broken JSONL
// line (L3) and future rows (L4).

use std::collections::{HashMap, HashSet};

use lj_history::{ListenEvent, ListeningHistory, MemoryHistoryStore};
use lj_smart::TrackDescriptor;

use super::matcher::id;
use super::{history, ids, input, plain, read_all, track};
use crate::forms::version_marks;
use crate::importer::{merged_copy_redirects, ImportReport, Importer};
use crate::matcher::{ListenMatcher, Match};
use crate::reader::ListenRow;

fn t(id: &str, artist: &str, title: &str) -> TrackDescriptor {
    track(id, artist, title, Some(200_000))
}

fn listed(id: &str, artist: &str, title: &str, artists: &[&str]) -> TrackDescriptor {
    TrackDescriptor {
        artists: artists.iter().map(|a| a.to_string()).collect(),
        ..t(id, artist, title)
    }
}

fn r(artist: &str, title: &str, duration_ms: Option<i64>) -> ListenRow {
    ListenRow {
        duration_ms,
        ..ListenRow::new(1_700_000_000, Some(artist), Some(title), None)
    }
}

fn names(i: usize) -> (String, String) {
    let a = format!("Singer {}{} One", char::from(b'A' + (i % 26) as u8), i / 26);
    let b = format!("Player {}{} Two", char::from(b'B' + (i % 25) as u8), i / 25);
    (a, b)
}

/// Two-artist tracks, tagged with an ARTISTS list or with the joined credit only.
fn duets() -> Vec<TrackDescriptor> {
    (0..30)
        .map(|i| {
            let (a, b) = names(i);
            let credit = format!("{a} & {b}");
            let title = format!("Duet number {}", i + 1);
            if i % 2 == 0 {
                listed(&format!("d{i}"), &credit, &title, &[&a, &b])
            } else {
                t(&format!("d{i}"), &credit, &title)
            }
        })
        .collect()
}

// ---- M1: a credit is a set of artists

#[test]
fn multi_artist_credits_match_whatever_the_separator() {
    let mut library = duets();
    library.push(t("solo", "Singer A0 One", "Alone"));
    let mut m = ListenMatcher::new(&library);
    for (i, track) in duets().iter().enumerate() {
        let (a, b) = names(i);
        let title = track.title.clone().unwrap();
        for credit in [
            format!("{a}, {b}"),
            format!("{a} & {b}"),
            format!("{a} x {b}"),
            format!("{a}; {b}"),
            format!("{a} feat. {b}"),
            format!("{a} and {b}"),
            format!("{a} with {b}"),
            format!("{a} / {b}"),
        ] {
            assert_eq!(
                Some(track.id.clone()),
                id(&mut m, &r(&credit, &title, None)),
                "[{credit}] for {:?}",
                track.artist
            );
        }
        // The other order of a listed duet: the split finds the same two artists.
        if !track.artists.is_empty() {
            assert_eq!(
                Some(track.id.clone()),
                id(&mut m, &r(&format!("{b}, {a}"), &title, None))
            );
        }
    }
}

#[test]
fn a_credit_of_other_artists_never_matches() {
    let mut m = ListenMatcher::new(&duets());
    assert_eq!(
        None,
        id(&mut m, &r("Totally Different Band", "Duet number 1", None))
    );
    assert_eq!(None, id(&mut m, &r("Someone, Else", "Duet number 1", None)));
    // A shared guest in the title is not a shared artist.
    let mut guest = ListenMatcher::new(&[t(
        "p",
        "Herr Kuchen feat. Punjizz",
        "Plastikshit II (feat. Punjizz)",
    )]);
    assert_eq!(
        None,
        id(
            &mut guest,
            &r(
                "Totally Different Band",
                "Plastikshit II (feat. Punjizz)",
                None
            )
        )
    );
}

#[test]
fn the_emulator_cases_of_the_check() {
    let mut m = ListenMatcher::new(&[
        t(
            "m",
            "Marvin Gaye & Tammi Terrell",
            "Ain't No Mountain High Enough",
        ),
        t("t", "Tom Jones & Mousse T.", "Sex Bomb"),
    ]);
    assert_eq!(
        Some("m".into()),
        id(
            &mut m,
            &r(
                "Marvin Gaye, Tammi Terrell",
                "Ain't No Mountain High Enough",
                None
            )
        )
    );
    assert_eq!(
        Some("t".into()),
        id(&mut m, &r("Tom Jones, Mousse T.", "Sex Bomb", None))
    );
}

#[test]
fn a_listen_crediting_more_artists_than_the_track_still_matches() {
    let mut m = ListenMatcher::new(&[
        t("w", "Karan Aujla", "Winning Speech"),
        t("i", "Faheem Abdullah, Rauhan Malik & Amir Ameer", "Ishq"),
    ]);
    // The guest is unknown, so the credit stays whole: its first name qualifies only with a close
    // length.
    assert_eq!(
        Some("w".into()),
        id(
            &mut m,
            &r("Karan Aujla, Seshnolan", "Winning Speech", Some(201_000))
        )
    );
    assert_eq!(
        None,
        id(&mut m, &r("Karan Aujla, Seshnolan", "Winning Speech", None))
    );
    assert_eq!(
        None,
        id(
            &mut m,
            &r("Karan Aujla, Seshnolan", "Winning Speech", Some(210_000))
        )
    );
    assert_eq!(
        Some("i".into()),
        id(
            &mut m,
            &r(
                "Faheem Abdullah, Rauhan Malik, Amir Ameer",
                "Ishq - From \"Lost;Found\"",
                None
            )
        )
    );
    // Sharing an artist is not enough under another title.
    assert_eq!(
        None,
        id(&mut m, &r("Karan Aujla, Seshnolan", "Other Speech", None))
    );
}

// ---- L7-2: only the listen's whole credit or its lead artist qualifies a track

#[test]
fn the_first_name_of_a_band_is_not_another_artists_song() {
    // A one-word artist named like a band's first word, with the same title and another length.
    let mut m = ListenMatcher::new(&[
        track("earth", "Earth", "September", Some(180_000)),
        track("tyler", "Tyler", "See You Again", Some(150_000)),
        track("simon", "Simon", "America", Some(240_000)),
        track("chase", "Chase", "Blind Faith", Some(200_000)),
    ]);
    assert_eq!(
        None,
        id(&mut m, &r("Earth, Wind & Fire", "September", Some(215_000)))
    );
    assert_eq!(
        None,
        id(
            &mut m,
            &r("Tyler, The Creator", "See You Again", Some(180_000))
        )
    );
    assert_eq!(None, id(&mut m, &r("Simon & Garfunkel", "America", None)));
    assert_eq!(
        None,
        id(&mut m, &r("Chase & Status", "Blind Faith", Some(213_000)))
    );
}

#[test]
fn a_guest_credited_with_any_whitespace_still_counts() {
    let mut m = ListenMatcher::new(&[t("c", "Calvin Harris", "Summer")]);
    assert_eq!(
        Some("c".into()),
        id(
            &mut m,
            &r(
                "Calvin Harris\u{3000}x\u{3000}Rihanna",
                "Summer",
                Some(200_500)
            )
        )
    );
}

#[test]
fn a_second_artist_a_guest_or_a_piece_of_a_band_name_does_not_qualify_a_track() {
    let refused = |track_artist: &str, title: &str, listen_artist: &str| {
        let mut m = ListenMatcher::new(&[t("t", track_artist, title)]);
        assert_eq!(
            None,
            id(&mut m, &r(listen_artist, title, None)),
            "[{listen_artist}] for [{track_artist}]"
        );
    };
    refused("Drake", "Intro", "Future & Drake");
    refused("Adele", "Hello", "Lionel Richie feat. Adele");
    refused("Sebastian", "Intro", "Belle and Sebastian");
    refused("Belle and Sebastian", "Intro", "Sebastian");
    refused("Earth, Wind & Fire", "September", "Fire");
    refused("Various Artists", "Intro", "Drake, Various Artists");
    refused("Unknown Artist", "Track 01", "Somebody & Unknown Artist");
    refused("X", "Hello", "Adele x X");
    // The lead artist still qualifies. Future is unknown to this library, so the credit stays whole
    // and its first name needs a close length.
    let mut m = ListenMatcher::new(&[t("j", "Drake", "Jumpman")]);
    assert_eq!(
        Some("j".into()),
        id(&mut m, &r("Drake, Future", "Jumpman", Some(199_000)))
    );
}

// ---- L7-3: misses are remembered as hashes only

#[test]
fn missing_lookups_do_not_fill_the_name_caches() {
    let mut m = ListenMatcher::new(&[t("s", "Band", "Song")]);
    assert_eq!(Some("s".into()), id(&mut m, &r("Band", "Song", None)));
    let found = m.remembered_lookups();
    for i in 0..2_000 {
        let missing = ListenRow {
            mapped_artist: Some(format!("No One {i}")),
            mapped_title: Some(format!("None {i}")),
            ..ListenRow::new(
                1_700_000_000,
                Some(&format!("Nobody {i}")),
                Some(&format!("Nothing {i}")),
                None,
            )
        };
        assert_eq!(Match::None, m.matches(&missing));
        assert_eq!(Match::None, m.matches(&missing));
    }
    assert_eq!(found, m.remembered_lookups());
    assert_eq!(Some("s".into()), id(&mut m, &r("Band", "Song", None)));
}

// ---- L7-5: only a "From" naming a film, a show or a quoted work is a suffix

#[test]
fn a_from_suffix_is_dropped_only_for_a_quoted_work_or_a_film() {
    let mut m = ListenMatcher::new(&[
        t("l", "Band", "Letters"),
        t("g", "Idina Menzel", "Let It Go"),
    ]);
    assert_eq!(None, id(&mut m, &r("Band", "Letters - From Home", None)));
    assert_eq!(
        Some("g".into()),
        id(
            &mut m,
            &r("Idina Menzel", "Let It Go - From \"Frozen\"", None)
        )
    );
    assert_eq!(
        Some("g".into()),
        id(
            &mut m,
            &r(
                "Idina Menzel",
                "Let It Go - From the Motion Picture Frozen",
                None
            )
        )
    );
}

// ---- L2: another version is not this track

#[test]
fn other_versions_at_the_same_length_are_refused() {
    let mut m = ListenMatcher::new(&[t("s", "Band", "Song"), t("x", "Band", "Other Song (Live)")]);
    for title in [
        "Song (Live)",
        "Song (Instrumental)",
        "Song (Someone Remix)",
        "Song - Acoustic",
        "Song (Sped Up Version)",
        "Song (Slowed + Reverb)",
        "Song Sped Up",
        "Song (Demo)",
        "Song (Karaoke)",
        "Song (Extended Mix)",
    ] {
        assert_eq!(
            None,
            id(&mut m, &r("Band", title, Some(200_000))),
            "{title}"
        );
    }
    // A remaster, a single edit or a mono mix is the same version.
    for title in [
        "Song (Remastered 2011)",
        "Song - 2011 Remaster",
        "Song (Single Version)",
        "Song (Mono)",
        "Song (Radio Edit)",
    ] {
        assert_eq!(
            Some("s".into()),
            id(&mut m, &r("Band", title, Some(200_000))),
            "{title}"
        );
    }
    // A live listen finds the live track; an unmarked listen does not take it.
    assert_eq!(
        Some("x".into()),
        id(&mut m, &r("Band", "Other Song (Live)", None))
    );
    assert_eq!(
        Some("x".into()),
        id(&mut m, &r("Band", "Other Song - Live", None))
    );
    assert_eq!(None, id(&mut m, &r("Band", "Other Song", None)));
}

#[test]
fn a_mapped_title_keeps_the_submitted_version() {
    let mapped = |artist: &str, title: &str, mapped_title: &str| ListenRow {
        mapped_artist: Some(artist.into()),
        mapped_title: Some(mapped_title.into()),
        ..ListenRow::new(1_700_000_000, Some(artist), Some(title), None)
    };
    let mut studio =
        ListenMatcher::new(&[t("q", "Queen", "Somebody to Love"), t("s", "Band", "Song")]);
    assert_eq!(
        None,
        id(
            &mut studio,
            &mapped("Queen", "Somebody to Love - Live", "Somebody to Love")
        )
    );
    assert_eq!(
        None,
        id(&mut studio, &mapped("Band", "Song (DJ Remix)", "Song"))
    );
    assert_eq!(
        Some("s".into()),
        id(&mut studio, &mapped("Band", "Song", "Song"))
    );
    let mut live = ListenMatcher::new(&[t("l", "Band", "Song (Live)")]);
    assert_eq!(
        Some("l".into()),
        id(&mut live, &mapped("Band", "Song - Live", "Song"))
    );
}

#[test]
fn the_wrong_version_cases_of_the_check() {
    let mut m = ListenMatcher::new(&[t("g", "TWICE", "Me gustas tu (Sped Up version)")]);
    assert_eq!(None, id(&mut m, &r("TWICE", "Me Gustas Tu", None)));
    assert_eq!(
        Some("g".into()),
        id(&mut m, &r("TWICE", "Me gustas tu (sped up version)", None))
    );
    assert_eq!(
        vec!["", "live", "instrumental,live", "remix", "slowed"],
        [
            "Song (Remastered)",
            "Song (Live at Wembley)",
            "Song (Live) [Instrumental]",
            "Song (DJ Someone Rmx)",
            "Song slowed",
        ]
        .iter()
        .map(|title| version_marks(Some(title)))
        .collect::<Vec<_>>()
    );
    // A title that merely contains a marker word is no version.
    assert_eq!("", version_marks(Some("Live and Let Die")));
}

// ---- L1, L4: the importer

const NOW: i64 = 1_800_000_000_000;

fn library() -> Vec<TrackDescriptor> {
    vec![
        track("long", "Artist", "Long", Some(200_000)),
        track("short", "Artist", "Short", Some(90_000)),
        track("unknown", "Artist", "Unknown length", None),
    ]
}

fn import(lines: &[String]) -> (ImportReport, ListeningHistory<MemoryHistoryStore>) {
    let history = history();
    let library = library();
    let hidden = HashSet::new();
    let report = Importer::new(&library, &hidden, NOW)
        .import(&history, input(lines.join("\n").into_bytes(), 4096), |_| {
            Ok(())
        })
        .unwrap();
    (report, history)
}

#[test]
fn a_double_scrobble_is_one_listen_and_a_repeat_is_two() {
    let (report, history) = import(&[
        // Two scrobblers, 5 s and 60 s after the first: one listen.
        plain(1_700_000_000, "Artist", "Long"),
        plain(1_700_000_005, "Artist", "Long"),
        plain(1_700_000_060, "Artist", "Long"),
        // Back to back: the whole track apart, two listens.
        plain(1_700_000_200, "Artist", "Long"),
        // A 90-second track repeated 100 s later: two listens (more than its length apart).
        plain(1_700_001_000, "Artist", "Short"),
        plain(1_700_001_100, "Artist", "Short"),
        // No length known: 120 s.
        plain(1_700_002_000, "Artist", "Unknown length"),
        plain(1_700_002_100, "Artist", "Unknown length"),
        plain(1_700_002_300, "Artist", "Unknown length"),
    ]);
    assert_eq!(6, report.imported);
    assert_eq!(3, report.already_present);
    assert_eq!(
        vec![
            1_700_000_000,
            1_700_000_200,
            1_700_001_000,
            1_700_001_100,
            1_700_002_000,
            1_700_002_300
        ],
        history
            .all_events()
            .unwrap()
            .iter()
            .map(|e| e.started_at_ms / 1000)
            .collect::<Vec<i64>>()
    );
    // A second export from the other scrobbler, seconds off: nothing new.
    let library = library();
    let hidden = HashSet::new();
    let again = Importer::new(&library, &hidden, NOW)
        .import(
            &history,
            input(
                plain(1_700_000_003, "Artist", "Long").into_bytes(),
                usize::MAX,
            ),
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(0, again.imported);
}

fn merged_copies() -> Vec<TrackDescriptor> {
    vec![
        track("mp3", "Band", "Song", Some(200_000)),
        track("flac", "Band", "Song (Album Version)", Some(200_000)),
    ]
}

fn into_flac(id: &str, _shown: &dyn Fn(&str) -> bool) -> String {
    if id == "mp3" {
        "flac".into()
    } else {
        id.into()
    }
}

fn merging_import(
    history: &ListeningHistory<MemoryHistoryStore>,
    copies: &[TrackDescriptor],
    export: &str,
) -> ImportReport {
    let hidden = ids(&["mp3"]);
    Importer {
        merged_into: &into_flac,
        ..Importer::new(copies, &hidden, NOW)
    }
    .import(history, input(export.as_bytes().to_vec(), 4096), |_| Ok(()))
    .unwrap()
}

#[test]
fn a_listen_that_fits_only_a_merged_away_copy_is_written_to_the_track_that_was_kept() {
    // Two copies the duplicate finder joined though their titles differ; the listener kept the
    // second.
    let history = history();
    // Its earlier listens were moved to the kept copy by the merge.
    history
        .record(ListenEvent::new(
            "flac",
            1_700_000_000_000,
            200_000,
            Some(200_000),
            true,
            false,
        ))
        .unwrap();
    let export = [
        plain(1_700_000_000, "Band", "Song"),
        plain(1_700_050_000, "Band", "Song"),
    ]
    .join("\n");
    let report = merging_import(&history, &merged_copies(), &export);
    // The row names the merged-away copy alone; no page shows that copy, and its listens live
    // under the kept one.
    assert_eq!(1, report.imported);
    assert_eq!(1, report.already_present);
    assert_eq!(
        vec!["flac", "flac"],
        history
            .all_events()
            .unwrap()
            .iter()
            .map(|e| e.track_id.as_str().to_string())
            .collect::<Vec<_>>()
    );
    // The same file again adds nothing.
    assert_eq!(
        0,
        merging_import(&history, &merged_copies(), &export).imported
    );
}

#[test]
fn a_listen_an_earlier_build_wrote_under_the_merged_away_copy_is_not_added_again_under_the_kept_track(
) {
    let history = history();
    // An import made after the merge by a build that still wrote to the hidden copy.
    history
        .record(ListenEvent::new(
            "mp3",
            1_700_050_000_000,
            200_000,
            Some(200_000),
            true,
            false,
        ))
        .unwrap();
    let report = merging_import(
        &history,
        &merged_copies(),
        &plain(1_700_050_000, "Band", "Song"),
    );
    assert_eq!(0, report.imported);
    assert_eq!(1, report.already_present);
    assert_eq!(1, history.all_events().unwrap().len());
}

#[test]
fn a_merged_copy_is_written_as_the_track_that_was_kept_also_when_that_one_is_hidden_and_only_when_it_is_hidden_itself(
) {
    let tracks = [
        t("a", "Band", "Song"),
        t("b", "Band", "Song 2"),
        t("c", "Band", "Song 3"),
    ];
    let into = |id: &str, _: &dyn Fn(&str) -> bool| {
        if id == "a" {
            "b".to_string()
        } else {
            id.to_string()
        }
    };
    // A hidden copy goes to the kept track, hidden or not.
    assert_eq!(
        Some(vec![1, 1, 2]),
        merged_copy_redirects(&tracks, &ids(&["a"]), &into)
    );
    assert_eq!(
        Some(vec![1, 1, 2]),
        merged_copy_redirects(&tracks, &ids(&["a", "b"]), &into)
    );
    // A copy that is shown again is itself; a kept track that is not in the library takes nothing.
    assert_eq!(None, merged_copy_redirects(&tracks, &ids(&["c"]), &into));
    assert_eq!(
        None,
        merged_copy_redirects(&tracks, &ids(&["a"]), &|_, _| "gone".to_string())
    );
    // A chain a → gone → c where "gone" was deleted by the later merge and never hidden: it is not
    // shown, so the chain runs on to c.
    let chain: HashMap<&str, &str> = [("a", "gone"), ("gone", "c")].into_iter().collect();
    let follow = |start: &str, shown: &dyn Fn(&str) -> bool| {
        let mut at = start.to_string();
        while let Some(next) = chain.get(at.as_str()) {
            at = next.to_string();
            if shown(&at) {
                break;
            }
        }
        at
    };
    assert_eq!(
        Some(vec![2, 1, 2]),
        merged_copy_redirects(&tracks, &ids(&["a"]), &follow)
    );
}

#[test]
fn a_stored_listen_of_a_merged_away_copy_still_stands_beside_a_shown_track_of_its_own_name() {
    // The hidden mp3 went into the flac; a third, shown track carries the mp3's own name.
    let mut copies = merged_copies();
    copies.push(track("x", "Band", "Song", Some(200_000)));
    let history = history();
    // Written under the mp3 by an earlier build's import.
    history
        .record(ListenEvent::new(
            "mp3",
            1_700_050_000_000,
            200_000,
            Some(200_000),
            true,
            false,
        ))
        .unwrap();
    let report = merging_import(&history, &copies, &plain(1_700_050_000, "Band", "Song"));
    // The row now fits the shown track of that name, in the mp3's own group: the stored listen is
    // found there.
    assert_eq!(0, report.imported);
    assert_eq!(1, history.all_events().unwrap().len());
}

#[test]
fn rows_ahead_of_now_beyond_ten_minutes_are_refused() {
    let now_seconds = NOW / 1000;
    let (report, _) = import(&[
        plain(now_seconds + 5 * 60, "Artist", "Long"),
        plain(now_seconds + 60 * 60, "Artist", "Short"),
    ]);
    assert_eq!(1, report.imported);
    assert_eq!(1, report.unreadable);
}

// ---- L3: the reader

#[test]
fn a_record_broken_by_a_raw_line_feed_does_not_take_the_next_line() {
    let text = [
        plain(1_700_000_000, "A", "One"),
        plain(1_700_000_100, "A", "Two"),
        plain(1_700_000_200, "A", "Three"),
        "{\"listened_at\": 1700000300, \"track_metadata\": {\"artist_name\": \"A\", \"track_name\": \"bro".to_string(),
        "ken\"}}".to_string(),
        plain(1_700_000_400, "A", "Five"),
    ]
    .join("\n");
    let (rows, summary) = read_all(input(text.into_bytes(), 7)).unwrap();
    assert_eq!(
        vec!["One", "Two", "Three", "Five"],
        rows.iter()
            .map(|r| r.title.as_deref().unwrap())
            .collect::<Vec<_>>()
    );
    assert_eq!(2, summary.unreadable);
}
