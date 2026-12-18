// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `AdaptiveCrossfadeTest.kt`, plus tests of the synchronous `SeamCrossfades`.

use super::*;

fn fit(closeness: f32, energy_gap: Option<f32>) -> Option<TransitionFit> {
    Some(TransitionFit {
        closeness,
        energy_gap,
    })
}

#[test]
fn a_track_that_belongs_gets_the_whole_slider() {
    assert_eq!(8_000, fitted_crossfade_ms(8_000, fit(0.98, Some(0.0))));
    assert_eq!(8_000, fitted_crossfade_ms(8_000, fit(0.95, None)));
}

#[test]
fn a_change_of_sound_gets_the_shortest_blend() {
    assert_eq!(2_400, fitted_crossfade_ms(8_000, fit(0.3, Some(0.0))));
    // Halfway between a typical track and the closest: halfway between the shortest and the slider.
    let mid = fitted_crossfade_ms(8_000, fit(0.725, None));
    assert_eq!(5_200, mid);
}

#[test]
fn a_change_of_pace_shortens_even_a_close_track() {
    let calm = fitted_crossfade_ms(10_000, fit(0.97, Some(0.0)));
    let loud = fitted_crossfade_ms(10_000, fit(0.97, Some(1.0)));
    assert_eq!(10_000, calm);
    assert_eq!(6_500, loud);
}

#[test]
fn an_unknown_fit_or_an_off_slider_keeps_the_slider() {
    assert_eq!(6_000, fitted_crossfade_ms(6_000, None));
    assert_eq!(0, fitted_crossfade_ms(0, fit(0.1, Some(1.0))));
}

#[test]
fn a_short_slider_is_never_cut_below_a_second() {
    let fitted = fitted_crossfade_ms(2_000, fit(0.0, Some(1.0)));
    assert_eq!(1_000, fitted);
    assert!(fitted_crossfade_ms(800, fit(0.0, Some(1.0))) == 800);
}

// Extra: the synchronous seam cache.

struct Counting {
    reads: Vec<(TrackId, TrackId)>,
    answer: Option<TransitionFit>,
}

impl TransitionFitSource for Counting {
    fn fit(&mut self, from: &TrackId, to: &TrackId) -> Option<TransitionFit> {
        self.reads.push((from.clone(), to.clone()));
        self.answer
    }
}

fn id(s: &str) -> TrackId {
    TrackId(s.into())
}

#[test]
fn seam_lengths_read_each_pair_once_and_only_while_enabled() {
    let mut seams = SeamCrossfades::new(Counting {
        reads: Vec::new(),
        answer: fit(0.3, Some(0.0)),
    });
    // Off: the slider, and nothing is read.
    assert_eq!(8_000, seams.length_for(&id("a"), &id("b"), 8_000));
    assert!(seams.source_mut().reads.is_empty());

    seams.set_enabled(true);
    assert!(seams.enabled());
    assert_eq!(2_400, seams.length_for(&id("a"), &id("b"), 8_000));
    assert_eq!(2_400, seams.length_for(&id("a"), &id("b"), 8_000));
    assert_eq!(1, seams.source_mut().reads.len(), "the pair is read once");
    // A new slider reuses the cached fit.
    assert_eq!(3_000, seams.length_for(&id("a"), &id("b"), 10_000));
    assert_eq!(1, seams.source_mut().reads.len());
    // An off slider is the slider, without a read.
    assert_eq!(0, seams.length_for(&id("x"), &id("y"), 0));
    assert_eq!(1, seams.source_mut().reads.len());

    // A new pair replaces the old one.
    seams.source_mut().answer = None;
    assert_eq!(8_000, seams.length_for(&id("b"), &id("c"), 8_000));
    assert_eq!(2, seams.source_mut().reads.len());

    // Switching off and on forgets the pair.
    seams.set_enabled(false);
    seams.set_enabled(true);
    assert_eq!(8_000, seams.length_for(&id("b"), &id("c"), 8_000));
    assert_eq!(3, seams.source_mut().reads.len());
}

/// A source that only starts a read, as the player's does (the SMART thread answers later).
struct Asks(Vec<(TrackId, TrackId)>);

impl TransitionFitSource for Asks {
    fn fit(&mut self, from: &TrackId, to: &TrackId) -> Option<TransitionFit> {
        self.0.push((from.clone(), to.clone()));
        None
    }
}

#[test]
fn a_fit_that_arrives_later_sizes_its_own_pair_only() {
    let mut seams = SeamCrossfades::new(Asks(Vec::new()));
    // Off: an answer changes nothing.
    assert!(!seams.arrived(&id("a"), &id("b"), fit(0.3, Some(0.0))));
    seams.set_enabled(true);
    // The slider until the answer lands, as on the phone; the pair is asked once.
    assert_eq!(8_000, seams.length_for(&id("a"), &id("b"), 8_000));
    assert_eq!(8_000, seams.length_for(&id("a"), &id("b"), 8_000));
    assert_eq!(1, seams.source_mut().0.len());
    // An answer for another pair is dropped.
    assert!(!seams.arrived(&id("a"), &id("c"), fit(0.3, Some(0.0))));
    assert_eq!(8_000, seams.length_for(&id("a"), &id("b"), 8_000));
    // The pair's own answer: the seam is planned again with it.
    assert!(seams.arrived(&id("a"), &id("b"), fit(0.3, Some(0.0))));
    assert_eq!(2_400, seams.length_for(&id("a"), &id("b"), 8_000));
    // The same answer again changes nothing; an unknown fit is no change either.
    assert!(!seams.arrived(&id("a"), &id("b"), fit(0.3, Some(0.0))));
    let mut fresh = SeamCrossfades::new(Asks(Vec::new()));
    fresh.set_enabled(true);
    assert_eq!(8_000, fresh.length_for(&id("a"), &id("b"), 8_000));
    assert!(!fresh.arrived(&id("a"), &id("b"), None));
}

#[test]
fn a_boxed_source_is_a_source() {
    let source: Box<dyn TransitionFitSource + Send> = Box::new(NoTransitionFits);
    let mut seams = SeamCrossfades::new(source);
    seams.set_enabled(true);
    assert_eq!(5_000, seams.length_for(&id("a"), &id("b"), 5_000));
}
