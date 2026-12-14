// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Port of `Equalizer.kt`: the equalizer's state types and the controller every platform
//! implements.
//!
//! The Kotlin `StateFlow`/`Flow` and the Koin `equalizerModule()` are not ported: the controller is
//! a synchronous trait whose `state()` / `processing()` are plain getters, and wiring is up to the
//! desktop app.

/// One adjustable band of the equalizer.
///
/// `level_millibels` is in millibels because that is the unit the platform effect speaks;
/// converting at the edges would only invite rounding drift.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EqualizerBand {
    pub index: i32,
    /// The band's centre, for labelling.
    pub centre_frequency_hz: i32,
    pub level_millibels: i32,
}

/// A named curve offered by the active audio effect.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct EqualizerPreset {
    pub index: i32,
    pub name: String,
    /// Stable identity for app-owned curves; platform-provided presets leave this `None`.
    pub kind: Option<EqualizerPresetKind>,
}

/// The five portable curves LatentJam owns and can therefore localize.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EqualizerPresetKind {
    Flat,
    Bass,
    Treble,
    Vocal,
    Electronic,
}

impl EqualizerPresetKind {
    /// Kotlin's `entries`, in declaration order.
    pub const ENTRIES: [EqualizerPresetKind; 5] = [
        EqualizerPresetKind::Flat,
        EqualizerPresetKind::Bass,
        EqualizerPresetKind::Treble,
        EqualizerPresetKind::Vocal,
        EqualizerPresetKind::Electronic,
    ];

    /// Kotlin's `name`: the constant as written in Kotlin.
    pub fn name(self) -> &'static str {
        match self {
            EqualizerPresetKind::Flat => "FLAT",
            EqualizerPresetKind::Bass => "BASS",
            EqualizerPresetKind::Treble => "TREBLE",
            EqualizerPresetKind::Vocal => "VOCAL",
            EqualizerPresetKind::Electronic => "ELECTRONIC",
        }
    }
}

/// Broad output category the active pre-amp gain belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EqualizerOutputKind {
    Speaker,
    Wired,
    Usb,
    Bluetooth,
    Other,
}

impl EqualizerOutputKind {
    /// Kotlin's `entries`, in declaration order.
    pub const ENTRIES: [EqualizerOutputKind; 5] = [
        EqualizerOutputKind::Speaker,
        EqualizerOutputKind::Wired,
        EqualizerOutputKind::Usb,
        EqualizerOutputKind::Bluetooth,
        EqualizerOutputKind::Other,
    ];

    /// Kotlin's `name`: the constant as written in Kotlin.
    pub fn name(self) -> &'static str {
        match self {
            EqualizerOutputKind::Speaker => "SPEAKER",
            EqualizerOutputKind::Wired => "WIRED",
            EqualizerOutputKind::Usb => "USB",
            EqualizerOutputKind::Bluetooth => "BLUETOOTH",
            EqualizerOutputKind::Other => "OTHER",
        }
    }
}

/// What the tone screen shows.
///
/// * `available`: false when there is no usable equalizer effect; the UI then explains rather
///   than showing dead sliders.
/// * `active_preset`: the preset currently applied, or `None` once a band was moved by hand.
/// * `preamp_millibels`: output gain for the active route, applied even while `enabled` is false.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EqualizerState {
    pub available: bool,
    pub enabled: bool,
    pub bands: Vec<EqualizerBand>,
    pub presets: Vec<EqualizerPreset>,
    pub active_preset: Option<i32>,
    pub min_level_millibels: i32,
    pub max_level_millibels: i32,
    pub bass_boost_strength: i32,
    pub bass_boost_supported: bool,
    /// Only true when the app can evaluate the actual filter coefficients.
    pub supports_frequency_response: bool,
    pub preamp_millibels: i32,
    pub min_preamp_millibels: i32,
    pub max_preamp_millibels: i32,
    pub preamp_supported: bool,
    pub output_route_kind: Option<EqualizerOutputKind>,
    pub output_route_name: Option<String>,
    /// The stored identity of the output `preamp_millibels` belongs to; edits name it
    /// (see [`EqualizerController::set_preamp`]).
    pub output_route_key: Option<String>,
    /// Some tracks play outside the app's audio and never get `preamp_millibels` (iOS Music
    /// library items).
    pub preamp_bypassed_for_some_tracks: bool,
}

impl Default for EqualizerState {
    fn default() -> Self {
        EqualizerState {
            available: false,
            enabled: false,
            bands: Vec::new(),
            presets: Vec::new(),
            active_preset: None,
            min_level_millibels: -1500,
            max_level_millibels: 1500,
            bass_boost_strength: 0,
            bass_boost_supported: false,
            supports_frequency_response: false,
            preamp_millibels: 0,
            min_preamp_millibels: -3000,
            max_preamp_millibels: 0,
            preamp_supported: false,
            output_route_kind: None,
            output_route_name: None,
            output_route_key: None,
            preamp_bypassed_for_some_tracks: false,
        }
    }
}

/// Sample rate of the configured PCM stream and recent peak attenuation, in positive dB.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EqualizerProcessingState {
    pub sample_rate_hz: Option<i32>,
    /// `None` means this output cannot report its limiter; zero means no recent attenuation.
    pub limiter_reduction_db: Option<f32>,
}

/// The equalizer and pre-amp attached to the app's audio output.
///
/// Settings persist and are re-applied whenever the audio session is rebuilt; the pre-amp is
/// remembered per output route so sensitive IEMs on a USB DAC keep their attenuation without
/// silencing the speaker. Synchronous: the Kotlin `suspend` functions are plain calls here.
pub trait EqualizerController {
    /// The current state (Kotlin `state.value`).
    fn state(&self) -> EqualizerState;

    /// Read only while the tone screen is visible; meter updates must not drive settings.
    fn processing(&self) -> EqualizerProcessingState {
        EqualizerProcessingState::default()
    }

    /// Turns the tone curve on or off without discarding the curve or the route's pre-amp.
    fn set_enabled(&mut self, enabled: bool);

    /// `level_millibels` is clamped to the platform's range.
    fn set_band_level(&mut self, band_index: i32, level_millibels: i32);

    fn apply_preset(&mut self, preset_index: i32);

    /// Turns the equalizer on with a whole curve in one edit (a preset the listener saved).
    /// `levels_millibels`: one level per band, each clamped; missing bands are flat.
    /// `bass_boost_strength`: 0..1000, as [`set_bass_boost`](Self::set_bass_boost).
    fn apply_curve(&mut self, levels_millibels: &[i32], bass_boost_strength: i32) {
        self.set_enabled(true);
        let bands = self.state().bands;
        for band in bands {
            let level = usize::try_from(band.index)
                .ok()
                .and_then(|i| levels_millibels.get(i).copied())
                .unwrap_or(0);
            self.set_band_level(band.index, level);
        }
        self.set_bass_boost(bass_boost_strength);
    }

    /// `strength`: 0..1000, the platform's scale.
    fn set_bass_boost(&mut self, strength: i32);

    /// Sets the pre-amp for the active output route, applied even while the tone is off.
    /// `route_key`: the [`EqualizerState::output_route_key`] the value was chosen for. When the
    /// output changed since, the edit is dropped: a value chosen against one device's level must
    /// never land on another, more sensitive one. `None` applies to whatever output is in use.
    fn set_preamp(&mut self, level_millibels: i32, route_key: Option<&str>) {
        let _ = (level_millibels, route_key);
    }

    /// Re-queries the active audio output so UI surfaces show and edit the live route.
    fn refresh_route(&mut self) {}

    /// The listener is about to move the music to another output from inside the app: until the
    /// new output is known, nothing plays above the quietest level of the outputs it could be.
    fn output_change_requested(&mut self) {}

    /// The output levels set by hand, as one line for a backup (hex digits, colons, commas and
    /// minus signs only). `None` when none is set, or where levels are not kept per output.
    fn export_output_levels(&self) -> Option<String> {
        None
    }

    /// Folds a backup's levels into the stored ones: per output the lower of the two, so a
    /// restore can make an output quieter but never louder.
    fn restore_output_levels(&mut self, encoded: &str) {
        let _ = encoded;
    }

    /// Returns every band to flat, clears bass boost and selects the Flat preset; keeps pre-amp.
    fn reset(&mut self);
}
