// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `CrossfadeTest.kt`.

use super::*;
use crate::model::TrackId;

/// Kotlin's `crossfadeFactor` with its default edges.
fn factor(position_ms: i64, duration_ms: i64, fade_ms: i64) -> f32 {
    crossfade_factor(position_ms, duration_ms, fade_ms, true, true)
}

/// Kotlin's `deckEnvelope` with its defaults for the sound-edge arguments.
fn envelope(
    position_ms: i64,
    duration_ms: i64,
    fade_ms: i64,
    edges: FadeEdges,
    rise_ms: i64,
    joined_by_overlap: bool,
    curve_ms: i64,
) -> f32 {
    deck_envelope(
        position_ms,
        duration_ms,
        fade_ms,
        edges,
        rise_ms,
        joined_by_overlap,
        curve_ms,
        0,
        duration_ms,
        false,
    )
}

#[test]
fn fades_rise_at_the_start_and_fall_at_the_end() {
    let duration = 180_000;
    let fade = 4_000;
    assert_eq!(0.0, factor(0, duration, fade));
    assert_eq!(0.5, factor(2_000, duration, fade));
    assert_eq!(1.0, factor(4_000, duration, fade));
    assert_eq!(1.0, factor(90_000, duration, fade));
    assert_eq!(0.5, factor(178_000, duration, fade));
    assert_eq!(0.0, factor(180_000, duration, fade));
}

#[test]
fn zero_fade_means_full_volume_everywhere() {
    assert_eq!(1.0, factor(0, 180_000, 0));
    assert_eq!(1.0, factor(179_999, 180_000, 0));
}

#[test]
fn a_short_track_still_gets_both_slopes() {
    // 6 s track with a 12 s fade: each slope shrinks to 3 s.
    assert_eq!(0.0, factor(0, 6_000, 12_000));
    assert_eq!(1.0, factor(3_000, 6_000, 12_000));
    assert_eq!(0.0, factor(6_000, 6_000, 12_000));
}

#[test]
fn unknown_duration_fades_in_but_never_mutes_mid_play() {
    assert_eq!(0.5, factor(2_000, 0, 4_000));
    assert_eq!(1.0, factor(3_600_000, 0, 4_000));
}

#[test]
fn sanitizer_clamps_to_the_slider_range() {
    assert_eq!(0, sanitize_crossfade_seconds(-3));
    assert_eq!(7, sanitize_crossfade_seconds(7));
    assert_eq!(MAX_CROSSFADE_SECONDS, sanitize_crossfade_seconds(99));
}

#[test]
fn normalization_gain_moves_smoothly_in_db_and_ends_exactly_at_target() {
    assert_eq!(
        1.0,
        normalization_ramp_volume(1.0, 0.25, 0, NORMALIZATION_RAMP_MS)
    );
    assert_eq!(
        0.5,
        normalization_ramp_volume(1.0, 0.25, 200, NORMALIZATION_RAMP_MS)
    );
    assert_eq!(
        0.25,
        normalization_ramp_volume(1.0, 0.25, 400, NORMALIZATION_RAMP_MS)
    );
    assert_eq!(
        1.0,
        normalization_ramp_volume(0.25, 1.0, 400, NORMALIZATION_RAMP_MS)
    );
}

struct Track<'a> {
    id: &'a str,
    number: Option<i32>,
    disc: Option<i32>,
    album: Option<&'a str>,
    artist: Option<&'a str>,
    album_artist: Option<&'a str>,
}

impl<'a> Track<'a> {
    fn new(id: &'a str, number: Option<i32>) -> Track<'a> {
        Track {
            id,
            number,
            disc: None,
            album: Some("Live at the Paradiso"),
            artist: Some("Band"),
            album_artist: None,
        }
    }

    fn disc(mut self, disc: i32) -> Self {
        self.disc = Some(disc);
        self
    }

    fn album(mut self, album: Option<&'a str>) -> Self {
        self.album = album;
        self
    }

    fn artist(mut self, artist: &'a str) -> Self {
        self.artist = Some(artist);
        self
    }

    fn album_artist(mut self, album_artist: &'a str) -> Self {
        self.album_artist = Some(album_artist);
        self
    }

    fn build(self) -> TrackDescriptor {
        TrackDescriptor {
            album: self.album.map(str::to_string),
            artist: self.artist.map(str::to_string),
            album_artist: self.album_artist.map(str::to_string),
            track_number: self.number,
            disc_number: self.disc,
            ..TrackDescriptor::new(TrackId(self.id.into()))
        }
    }
}

fn track(id: &str, number: i32) -> TrackDescriptor {
    Track::new(id, Some(number)).build()
}

fn continues(previous: TrackDescriptor, next: TrackDescriptor) -> bool {
    continues_album(Some(&previous), Some(&next))
}

#[test]
fn the_next_track_of_the_same_album_is_a_continuation() {
    assert!(continues(track("a", 3), track("b", 4)));
    assert!(continues(
        Track::new("a", Some(12)).disc(1).build(),
        Track::new("b", Some(1)).disc(2).build()
    ));
    assert!(continues(
        Track::new("a", Some(1))
            .artist("X feat. Y")
            .album_artist("VA")
            .build(),
        Track::new("b", Some(2))
            .artist("Z")
            .album_artist("va")
            .build()
    ));
    assert!(continues(
        Track::new("a", Some(1))
            .album(Some(" live at the paradiso"))
            .build(),
        track("b", 2)
    ));
}

#[test]
fn anything_else_keeps_the_fade() {
    assert!(!continues(track("a", 3), track("b", 5)), "a skipped track");
    assert!(!continues(track("a", 4), track("b", 3)), "backwards");
    assert!(
        !continues(
            track("a", 3),
            Track::new("b", Some(4)).album(Some("Other")).build()
        ),
        "another album"
    );
    assert!(
        !continues(
            track("a", 3),
            Track::new("b", Some(4)).artist("Other Band").build()
        ),
        "same title, another artist"
    );
    assert!(
        !continues(Track::new("a", None).build(), track("b", 4)),
        "unnumbered"
    );
    assert!(
        !continues(
            Track::new("a", Some(3)).album(None).build(),
            Track::new("b", Some(4)).album(None).build()
        ),
        "no album"
    );
    assert!(!continues(track("a", 3), track("a", 3)), "repeat one");
    assert!(!continues_album(None, Some(&track("b", 1))));
    assert!(
        !continues(
            Track::new("a", Some(5)).disc(1).build(),
            Track::new("b", Some(1)).disc(3).build()
        ),
        "a skipped disc"
    );
}

#[test]
fn a_continued_edge_stays_at_full_volume() {
    let duration = 180_000;
    let fade = 4_000;
    assert_eq!(1.0, crossfade_factor(0, duration, fade, false, true));
    assert_eq!(0.5, crossfade_factor(178_000, duration, fade, false, true));
    assert_eq!(1.0, crossfade_factor(178_000, duration, fade, true, false));
    assert_eq!(0.0, crossfade_factor(0, duration, fade, true, false));
    assert_eq!(1.0, crossfade_factor(1_000, 0, fade, false, true));
}

#[test]
fn an_overlap_is_the_setting_but_never_more_than_a_third_of_either_track() {
    assert_eq!(8_000, overlap_length_ms(8_000, 180_000, 200_000));
    assert_eq!(2_000, overlap_length_ms(8_000, 6_000, 200_000));
    assert_eq!(1_666, overlap_length_ms(8_000, 180_000, 5_000));
    // A 20 s track between two 12 s overlaps still has a third of itself alone.
    let each = overlap_length_ms(12_000, 180_000, 20_000);
    assert!(
        20_000 - 2 * each >= 20_000 / 3,
        "solo time {} ms",
        20_000 - 2 * each
    );
    assert_eq!(
        0,
        overlap_length_ms(8_000, 0, 200_000),
        "the outgoing end is unknown"
    );
    assert_eq!(0, overlap_length_ms(0, 180_000, 200_000));
}

#[test]
fn overlap_curves_keep_the_combined_power_steady() {
    assert_eq!(1.0, overlap_out_gain(0.0));
    assert_eq!(0.0, overlap_in_gain(0.0));
    for step in 0..=10 {
        let progress = step as f32 / 10.0;
        let out = overlap_out_gain(progress);
        let into = overlap_in_gain(progress);
        let power = out * out + into * into;
        assert!(
            (power - 1.0).abs() < 1e-5,
            "power at {progress} was {power}"
        );
    }
    assert!((overlap_out_gain(2.0) - 0.0).abs() <= 1e-6);
    assert!((overlap_in_gain(2.0) - 1.0).abs() <= 1e-6);
}

#[test]
fn the_next_opening_is_decoded_ahead_of_the_overlap() {
    assert!(!prerolls_now(100_000, 180_000, 8_000));
    assert!(prerolls_now(162_000, 180_000, 8_000));
    assert!(!prerolls_now(179_000, 0, 8_000), "unknown end");
    assert!(!prerolls_now(179_000, 180_000, 0));
}

#[test]
fn soft_clip_leaves_ordinary_levels_alone_and_never_reaches_full_scale_hard() {
    assert_eq!(0.5, soft_clip(0.5, SOFT_CLIP_KNEE));
    assert_eq!(-0.8, soft_clip(-0.8, SOFT_CLIP_KNEE));
    assert!(soft_clip(1.4, SOFT_CLIP_KNEE) < 1.0 && soft_clip(1.4, SOFT_CLIP_KNEE) > 0.95);
    assert!(soft_clip(-1.4, SOFT_CLIP_KNEE) > -1.0);
    assert!(
        soft_clip(0.9, SOFT_CLIP_KNEE) < 0.9
            && soft_clip(0.9, SOFT_CLIP_KNEE) > soft_clip(0.85, SOFT_CLIP_KNEE)
    );
}

#[test]
fn album_seams_in_the_queue_keep_their_edges_and_other_seams_fade() {
    let edges = queue_fade_edges(
        &[
            Some(track("a", 3)),
            Some(track("b", 4)),
            Some(Track::new("x", Some(7)).album(Some("Other")).build()),
        ],
        &[0, 1, 2],
        false,
    );
    assert_eq!(
        Some(&FadeEdges {
            fade_in: true,
            fade_out: false
        }),
        edges.get(&0)
    );
    assert_eq!(
        Some(&FadeEdges {
            fade_in: false,
            fade_out: true
        }),
        edges.get(&1)
    );
    assert_eq!(None, edges.get(&2), "a plain seam is not stored");
    assert_eq!(
        None,
        queue_fade_edges(&[Some(track("a", 3))], &[0], true).get(&0)
    );
}

#[test]
fn an_album_track_queued_again_elsewhere_keeps_the_albums_seams() {
    // Album rows 2, 3, 4 at player indices 0..2; row 3 queued again at the end (index 3).
    let rows = [
        Some(track("t2", 2)),
        Some(track("t3", 3)),
        Some(track("t4", 4)),
        Some(track("t3", 3)),
    ];
    let edges = queue_fade_edges(&rows, &[0, 1, 2, 3], false);
    assert_eq!(
        Some(&FadeEdges {
            fade_in: false,
            fade_out: false
        }),
        edges.get(&1),
        "the album's own row 3"
    );
    assert_eq!(None, edges.get(&3), "the copy fades at both ends");
}

#[test]
fn edges_are_keyed_by_the_players_index_not_the_playing_order() {
    // Shuffled: the album pair plays in order but sits at player indices 7 and 2.
    let edges = queue_fade_edges(&[Some(track("a", 3)), Some(track("b", 4))], &[7, 2], false);
    assert_eq!(
        Some(&FadeEdges {
            fade_in: true,
            fade_out: false
        }),
        edges.get(&7)
    );
    assert_eq!(
        Some(&FadeEdges {
            fade_in: false,
            fade_out: true
        }),
        edges.get(&2)
    );
}

#[test]
fn a_short_overlap_cued_for_the_end_keeps_the_track_full_until_it_begins() {
    // Slider 12 s, a 3-minute song before a 9 s interlude: the overlap is 3 s.
    let end = |position_ms: i64| {
        envelope(
            position_ms,
            180_000,
            12_000,
            FadeEdges::BOTH,
            0,
            false,
            3_000,
        )
    };
    assert_eq!(1.0, end(170_000), "no plain fade before the overlap");
    assert_eq!(1.0, end(177_000));
    assert!((end(178_500) - overlap_out_gain(0.5)).abs() <= 1e-5);
    assert_eq!(0.0, end(180_000));
    // Without an overlap the plain fade runs as before.
    assert_eq!(
        0.5,
        envelope(174_000, 180_000, 12_000, FadeEdges::BOTH, 0, false, 0)
    );
}

#[test]
fn a_track_that_came_in_through_an_overlap_never_fades_in_again() {
    let start = |position_ms: i64| {
        envelope(
            position_ms,
            180_000,
            12_000,
            FadeEdges::BOTH,
            3_000,
            true,
            0,
        )
    };
    assert!((start(2_000) - overlap_in_gain(2.0 / 3.0)).abs() <= 1e-5);
    assert_eq!(1.0, start(3_000));
    // Its rise is over: not the 5/12 of a plain 12 s fade-in.
    assert_eq!(
        1.0,
        envelope(5_000, 180_000, 12_000, FadeEdges::BOTH, 0, true, 0)
    );
    assert_eq!(
        5.0 / 12.0,
        envelope(5_000, 180_000, 12_000, FadeEdges::BOTH, 0, false, 0)
    );
}

#[test]
fn the_overlap_knee_leaves_a_lone_track_untouched_and_limits_two() {
    assert_eq!(1.0, overlap_knee(0.0));
    assert_eq!(
        0.95,
        soft_clip(0.95, overlap_knee(0.0)),
        "one track alone: no limiting"
    );
    assert!((overlap_knee(1.0) - 0.8).abs() <= 1e-6);
    assert!(
        soft_clip(1.28, overlap_knee(1.0)) < 1.0,
        "two loud tracks stay off the rail"
    );
    assert!((0.8..=1.0).contains(&overlap_knee(0.5)));
}

#[test]
fn an_overlap_begun_on_time_plays_the_cued_opening_and_a_late_one_joins_where_it_has_got() {
    // 40 s outgoing, 12 s overlap from 28 s.
    assert_eq!(0, late_overlap_start_ms(28_000, 40_000, 12_000));
    assert_eq!(
        0,
        late_overlap_start_ms(28_015, 40_000, 12_000),
        "a tick late is on time"
    );
    assert_eq!(0, late_overlap_start_ms(28_100, 40_000, 12_000));
    assert_eq!(101, late_overlap_start_ms(28_101, 40_000, 12_000));
    assert_eq!(
        6_978,
        late_overlap_start_ms(34_978, 40_000, 12_000),
        "a scrub to 35 s"
    );
}

#[test]
fn the_opening_decoded_ahead_outlasts_the_decoder_at_three_times_real_time() {
    // A 12 s overlap: 18 s decoded, 6 s to play on from while the decoder drops all 18.
    assert_eq!(18_000, intro_capture_ms(12_000));
    // Heard 19.5 s (leading silence, overlap, trailing silence): 29.25 s.
    assert_eq!(29_250, intro_capture_ms(19_500));
    // Never under the margin a late end needs.
    assert_eq!(3_000, intro_capture_ms(1_000));
    for heard in [1_000i64, 6_000, 12_000, 19_500, 40_000] {
        let total = intro_capture_ms(heard);
        let rest = total - heard;
        assert!(
            total as f64 / rest as f64 <= 3.0 + 1e-9,
            "heard {heard}: {total} to decode in {rest}"
        );
    }
}

// Extra: the Kotlin string rules continues_album leans on.

#[test]
fn album_titles_trim_and_compare_as_kotlin_does() {
    assert_eq!("x", kt_trim("\u{1F}\u{A0} x\u{3000}"));
    assert_eq!(
        "\u{85}x",
        kt_trim("\u{85}x"),
        "NEL is not Kotlin whitespace"
    );
    assert!(!equals_ignore_case("Straße", "STRASSE"));
    assert!(equals_ignore_case("ÉTÉ", "été"));
    assert!(!equals_ignore_case("ab", "abc"));
}
