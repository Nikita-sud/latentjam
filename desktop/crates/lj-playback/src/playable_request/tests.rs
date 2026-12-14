// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Tests ported from `PlayableRequestTest.kt`.

use super::*;
use crate::model::TrackId;

fn a() -> TrackId {
    TrackId("a".into())
}
fn b() -> TrackId {
    TrackId("b".into())
}
fn c() -> TrackId {
    TrackId("c".into())
}

fn request(items: Vec<TrackId>, start: Option<i32>, pos: Option<i64>) -> PlayableRequest<TrackId> {
    PlayableRequest {
        items,
        start_index: start,
        start_position_ms: pos,
    }
}

fn row(media_id: &str, search_query: Option<&str>) -> RequestedRow {
    RequestedRow {
        media_id: media_id.into(),
        search_query: search_query.map(str::to_string),
        carries_audio: false,
    }
}

#[test]
fn a_request_that_can_play_in_full_is_passed_on_as_it_came() {
    assert_eq!(
        Some(request(vec![a(), b(), c()], Some(1), Some(5_000))),
        playable_request(&[Some(a()), Some(b()), Some(c())], Some(1), Some(5_000))
    );
}

#[test]
fn a_request_with_nothing_that_can_play_is_refused() {
    // Play from search with no match, an unknown id, or no library to look in yet.
    assert_eq!(None, playable_request::<TrackId>(&[None], None, None));
    assert_eq!(
        None,
        playable_request::<TrackId>(&[None, None], Some(1), Some(0))
    );
}

#[test]
fn a_request_for_no_rows_at_all_still_asks_for_an_empty_queue() {
    assert_eq!(
        Some(request(vec![], None, None)),
        playable_request::<TrackId>(&[], None, None)
    );
}

#[test]
fn the_start_follows_its_row_past_the_rows_left_out() {
    // Row 3 is b. The two rows before it that cannot play leave b at row 1.
    assert_eq!(
        Some(request(vec![a(), b(), c()], Some(1), Some(5_000))),
        playable_request(
            &[None, Some(a()), None, Some(b()), Some(c())],
            Some(3),
            Some(5_000)
        )
    );
}

#[test]
fn a_start_that_cannot_play_moves_on_to_the_next_row_that_can_and_starts_it_from_the_beginning() {
    // Row 2 cannot play, so b, the next row that can, starts instead.
    assert_eq!(
        Some(request(vec![a(), b(), c()], Some(1), None)),
        playable_request(
            &[Some(a()), None, None, Some(b()), Some(c())],
            Some(2),
            Some(5_000)
        )
    );
}

#[test]
fn a_start_with_nothing_playable_after_it_moves_back_to_the_last_row_that_can_play() {
    assert_eq!(
        Some(request(vec![a(), b()], Some(1), None)),
        playable_request(
            &[Some(a()), None, Some(b()), None, None],
            Some(3),
            Some(5_000)
        )
    );
}

#[test]
fn a_start_past_the_end_of_the_request_lands_on_its_last_row() {
    // A controller that keeps its position can be handed a row number past the end of the list
    // it sends.
    assert_eq!(
        Some(request(vec![a()], Some(0), None)),
        playable_request(&[Some(a())], Some(4), Some(5_000))
    );
}

#[test]
fn a_request_that_leaves_the_start_to_the_player_still_does() {
    assert_eq!(
        Some(request(vec![a(), b()], None, None)),
        playable_request(&[Some(a()), None, Some(b())], None, None)
    );
}

#[test]
fn a_search_with_no_words_asks_for_anything() {
    // How a voice assistant sends "play music on LatentJam".
    assert!(asks_for_anything(&[row("", Some(""))]));
}

#[test]
fn a_search_of_nothing_but_spaces_asks_for_anything_too() {
    assert!(asks_for_anything(&[row("", Some(" \t "))]));
}

#[test]
fn a_search_with_words_asks_for_what_they_find() {
    assert!(!asks_for_anything(&[row("", Some("holy diver"))]));
}

#[test]
fn a_row_that_names_a_track_asks_for_that_track_whatever_it_searches_for() {
    assert!(!asks_for_anything(&[row("22", Some(""))]));
}

#[test]
fn a_row_that_does_not_search_asks_for_the_track_it_names_even_when_it_names_none() {
    assert!(!asks_for_anything(&[row("", None)]));
}

#[test]
fn a_row_that_carries_its_own_audio_plays_that_audio() {
    let complete = RequestedRow {
        carries_audio: true,
        ..row("", Some(""))
    };
    assert!(!asks_for_anything(&[complete]));
}

#[test]
fn a_request_for_no_rows_asks_for_an_empty_queue_and_not_for_anything() {
    assert!(!asks_for_anything(&[]));
}

#[test]
fn a_request_asks_for_anything_only_when_every_row_does() {
    let anything = row("", Some(""));
    let track = row("22", None);
    let blank = row(" ", Some(" "));
    assert!(!asks_for_anything(&[anything.clone(), track]));
    assert!(asks_for_anything(&[anything, blank]));
}

// Extra: Kotlin's isBlank, not Rust's is_whitespace.

#[test]
fn blank_follows_the_jvm_whitespace_set() {
    assert!(is_blank("\u{001C}\u{001F}\u{00A0}\u{2007}\u{202F}\u{3000}"));
    assert!(!is_blank("\u{0085}"));
    assert!(!is_blank("\u{200B}"));
    assert!(is_blank(""));
}
