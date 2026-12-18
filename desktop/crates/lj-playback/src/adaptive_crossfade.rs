// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `AdaptiveCrossfade.kt` (and of the `TransitionFit` data class of the SMART engine's
//! `TransitionFit.kt`): the crossfade length a seam gets when SMART adapts it to how well the two
//! tracks belong together.

use crate::kt::{coerce_in_f32, round_f32_to_i64};
use crate::model::TrackId;

/// How well an incoming track follows an outgoing one. Both measures are relative to the
/// listener's own library, so they mean the same whatever the encoder's raw cosine scale is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransitionFit {
    /// The share of the library that sounds further from the outgoing track than the incoming one
    /// does: near 1 for one of its closest tracks, about 0.5 for a typical one, near 0 for an
    /// outlier.
    pub closeness: f32,
    /// How far apart the two tracks' energies are against the library's own spread: 0 alike, 1 at
    /// the engine's full gap or more. `None` when either energy is unknown.
    pub energy_gap: Option<f32>,
}

/// Where a seam's [`TransitionFit`] comes from (the SMART engine's `transitionFit` on the phone,
/// a suspending call there). `None` when the pair cannot be read; a failed read is also `None`.
///
/// A source may also only start the read and answer `None`; the fit then reaches the seam through
/// [`SeamCrossfades::arrived`] when it lands.
pub trait TransitionFitSource {
    fn fit(&mut self, from: &TrackId, to: &TrackId) -> Option<TransitionFit>;
}

impl<T: TransitionFitSource + ?Sized> TransitionFitSource for Box<T> {
    fn fit(&mut self, from: &TrackId, to: &TrackId) -> Option<TransitionFit> {
        (**self).fit(from, to)
    }
}

/// A source that knows no fit: every seam keeps the slider.
pub struct NoTransitionFits;

impl TransitionFitSource for NoTransitionFits {
    fn fit(&mut self, _from: &TrackId, _to: &TrackId) -> Option<TransitionFit> {
        None
    }
}

/// Below a typical library track's closeness, the seam is treated as a full change.
const ADAPTIVE_TYPICAL: f32 = 0.5;

/// One of the closest tracks: from here the seam gets the whole slider.
const ADAPTIVE_CLOSEST: f32 = 0.95;

/// The shortest blend, as a share of the slider.
pub const ADAPTIVE_SHORTEST_SHARE: f32 = 0.3;

/// How much of the closeness a full energy gap takes back.
const ADAPTIVE_ENERGY_WEIGHT: f32 = 0.5;

/// Never shorter than this, unless the slider itself is.
pub const ADAPTIVE_FLOOR_MS: i64 = 1_000;

/// Lengths are whole tenths of a second, so a seam does not re-plan over a few milliseconds.
const ADAPTIVE_STEP_MS: i64 = 100;

/// The crossfade a seam gets when SMART adapts its length: the slider is the longest blend, given
/// to a next track that belongs with the current one; a change of sound or pace gets a shorter
/// one, down to [`ADAPTIVE_SHORTEST_SHARE`] of the slider. An unknown fit keeps the slider.
///
/// Closeness counts from a typical library track (0.5, no blend gained) to one of the closest
/// (0.95, the full slider). An energy gap takes up to half of what closeness gave: a calm song into
/// a loud one is a change even when the two are otherwise alike.
pub fn fitted_crossfade_ms(slider_ms: i64, fit: Option<TransitionFit>) -> i64 {
    let Some(fit) = fit.filter(|_| slider_ms > 0) else {
        return slider_ms.max(0);
    };
    let near = coerce_in_f32(
        (fit.closeness - ADAPTIVE_TYPICAL) / (ADAPTIVE_CLOSEST - ADAPTIVE_TYPICAL),
        0.0,
        1.0,
    );
    let smooth = near * (1.0 - ADAPTIVE_ENERGY_WEIGHT * fit.energy_gap.unwrap_or(0.0));
    let share = ADAPTIVE_SHORTEST_SHARE + (1.0 - ADAPTIVE_SHORTEST_SHARE) * smooth;
    let shortest = slider_ms.min(ADAPTIVE_FLOOR_MS);
    let fitted = round_f32_to_i64(slider_ms as f32 * share / ADAPTIVE_STEP_MS as f32)
        .wrapping_mul(ADAPTIVE_STEP_MS);
    fitted.clamp(shortest, slider_ms)
}

/// Per-seam crossfade lengths for the player, looked up while it plans a seam.
///
/// The phone reads the pair's fit in the background on first sight of the pair (the start of the
/// outgoing track) and answers the slider until that read lands. Here the
/// [`TransitionFitSource`] is asked once per pair, on first sight: a source that answers at once
/// gives the fitted length from the first answer; one that only starts the read answers `None`
/// (the slider), and its fit lands later through [`SeamCrossfades::arrived`]. One pair is
/// remembered: a new pair replaces it. Call it off the audio thread.
pub struct SeamCrossfades<S: TransitionFitSource> {
    source: S,
    enabled: bool,
    pair: Option<(TrackId, TrackId)>,
    fit: Option<TransitionFit>,
}

impl<S: TransitionFitSource> SeamCrossfades<S> {
    /// Off, as on the phone, until [`SeamCrossfades::set_enabled`].
    pub fn new(source: S) -> SeamCrossfades<S> {
        SeamCrossfades {
            source,
            enabled: false,
            pair: None,
            fit: None,
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Switching on or off forgets the remembered pair and its fit.
    pub fn set_enabled(&mut self, value: bool) {
        if self.enabled == value {
            return;
        }
        self.enabled = value;
        self.pair = None;
        self.fit = None;
    }

    /// The source, for a caller that has to reach it (a test, a library change).
    pub fn source_mut(&mut self) -> &mut S {
        &mut self.source
    }

    /// The crossfade for the seam `outgoing` → `incoming` under a slider of `slider_ms`: the slider
    /// itself when adaptation is off or the slider is.
    pub fn length_for(&mut self, outgoing: &TrackId, incoming: &TrackId, slider_ms: i64) -> i64 {
        if !self.enabled || slider_ms <= 0 {
            return slider_ms;
        }
        let known = matches!(&self.pair, Some((o, i)) if o == outgoing && i == incoming);
        if !known {
            self.pair = Some((outgoing.clone(), incoming.clone()));
            self.fit = self.source.fit(outgoing, incoming);
        }
        fitted_crossfade_ms(slider_ms, self.fit)
    }

    /// A fit read in the background has landed for `outgoing` → `incoming`. True when it is the
    /// remembered pair's and changes its length: the seam is to be planned again. An answer for
    /// a pair no longer asked about, or while off, is dropped.
    pub fn arrived(
        &mut self,
        outgoing: &TrackId,
        incoming: &TrackId,
        fit: Option<TransitionFit>,
    ) -> bool {
        let ours = matches!(&self.pair, Some((o, i)) if o == outgoing && i == incoming);
        if !self.enabled || !ours || self.fit == fit {
            return false;
        }
        self.fit = fit;
        true
    }
}

#[cfg(test)]
mod tests;
