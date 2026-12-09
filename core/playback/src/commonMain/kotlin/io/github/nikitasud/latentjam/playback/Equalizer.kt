/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.flowOf
import org.koin.core.module.Module

/**
 * One adjustable band of the equalizer.
 *
 * @param centreFrequencyHz the band's centre, for labelling
 * @param levelMillibels current gain; millibels because that is the unit the platform effect speaks,
 *   and converting at the edges would only invite rounding drift
 */
public data class EqualizerBand(
    public val index: Int,
    public val centreFrequencyHz: Int,
    public val levelMillibels: Int,
)

/**
 * A named curve offered by the active platform audio effect.
 */
public data class EqualizerPreset(
    public val index: Int,
    public val name: String,
    /** Stable identity for app-owned curves; platform-provided presets leave this null. */
    public val kind: EqualizerPresetKind? = null,
)

/** The five portable curves LatentJam owns and can therefore localize. */
public enum class EqualizerPresetKind { FLAT, BASS, TREBLE, VOCAL, ELECTRONIC }

/** Broad output category the active pre-amp gain belongs to. */
public enum class EqualizerOutputKind { SPEAKER, WIRED, USB, BLUETOOTH, OTHER }

/**
 * @param available false when the device has no usable equalizer effect, or the platform refused to
 *   attach one. The UI shows an explanation rather than dead sliders.
 * @param minLevelMillibels lower bound of a band's gain, from the platform
 * @param activePreset index of the preset currently applied, or null once a band has been moved by
 *   hand (the curve is then no longer any named preset)
 * @param preampMillibels output gain Trim/Pre-amp for the active route, applied even while [enabled] is false
 */
public data class EqualizerState(
    public val available: Boolean = false,
    public val enabled: Boolean = false,
    public val bands: List<EqualizerBand> = emptyList(),
    public val presets: List<EqualizerPreset> = emptyList(),
    public val activePreset: Int? = null,
    public val minLevelMillibels: Int = -1500,
    public val maxLevelMillibels: Int = 1500,
    public val bassBoostStrength: Int = 0,
    public val bassBoostSupported: Boolean = false,
    /** Only true when the app can evaluate the actual filter coefficients. */
    public val supportsFrequencyResponse: Boolean = false,
    public val preampMillibels: Int = 0,
    public val minPreampMillibels: Int = -3000,
    public val maxPreampMillibels: Int = 0,
    public val preampSupported: Boolean = false,
    public val outputRouteKind: EqualizerOutputKind? = null,
    public val outputRouteName: String? = null,
    /** The stored identity of the output [preampMillibels] belongs to; edits name it (see [EqualizerController.setPreamp]). */
    public val outputRouteKey: String? = null,
    /** Some tracks play outside the app's audio and never get [preampMillibels] (iOS Music library items). */
    public val preampBypassedForSomeTracks: Boolean = false,
)

/** Sample rate of the configured PCM stream and recent peak attenuation, in positive dB. */
public data class EqualizerProcessingState(
    public val sampleRateHz: Int? = null,
    /** Null means this output cannot report its limiter; zero means no recent attenuation. */
    public val limiterReductionDb: Float? = null,
)

/**
 * The equalizer and pre-amp attached to this app's audio output.
 *
 * The state describes the app-owned effect graph: Android processes PCM inside Media3, and iOS
 * uses the same C++ DSP in an Audio Unit inside LatentJam's AVAudioEngine graph. Settings persist
 * and are re-applied whenever the audio session is rebuilt; pre-amp is remembered per output route
 * so sensitive IEMs on a USB DAC keep their attenuation without silencing the phone speaker.
 */
public interface EqualizerController {

    public val state: StateFlow<EqualizerState>

    /** Collected only while the tone screen is visible; meter updates must not drive settings. */
    public val processing: Flow<EqualizerProcessingState>
        get() = flowOf(EqualizerProcessingState())

    /** Turns the tone curve on or off without discarding the curve or the route's pre-amp. */
    public suspend fun setEnabled(enabled: Boolean)

    /** @param levelMillibels clamped to the platform's range. */
    public suspend fun setBandLevel(bandIndex: Int, levelMillibels: Int)

    public suspend fun applyPreset(presetIndex: Int)

    /**
     * Turns the equalizer on with a whole curve in one edit: a preset the listener saved. One edit, so the audio
     * never plays a half-applied curve and the curve is stored at once.
     *
     * @param levelsMillibels one level per band of [EqualizerState.bands], each clamped to the band range; missing
     *   bands are flat
     * @param bassBoostStrength 0..1000, as [setBassBoost]
     */
    public suspend fun applyCurve(levelsMillibels: List<Int>, bassBoostStrength: Int) {
        setEnabled(true)
        state.value.bands.forEach { band -> setBandLevel(band.index, levelsMillibels.getOrElse(band.index) { 0 }) }
        setBassBoost(bassBoostStrength)
    }

    /** @param strength 0..1000, the platform's scale. */
    public suspend fun setBassBoost(strength: Int)

    /**
     * Sets pre-amp gain for the active output route, applied even while [EqualizerState.enabled] is false.
     *
     * @param levelMillibels clamped to [EqualizerState.minPreampMillibels]..[EqualizerState.maxPreampMillibels]
     * @param routeKey the [EqualizerState.outputRouteKey] the value was chosen for. When the output changed since,
     *   the edit is dropped: a value chosen against one device's level must never land on another, far more
     *   sensitive one. Null applies to whatever output is in use.
     */
    public suspend fun setPreamp(levelMillibels: Int, routeKey: String? = null) {}

    /** Re-queries the platform's active audio output so UI surfaces show and edit the live route. */
    public fun refreshRoute() {}

    /**
     * The listener is about to move the music to another output from inside the app. Called before the system is
     * asked: until the new output is known, nothing plays above the quietest level of the outputs it could be.
     */
    public fun outputChangeRequested() {}

    /**
     * The output levels the listener set by hand, as one line for a backup: hex digits, colons, commas and minus
     * signs only. Null when none is set, or where levels are not kept per output.
     */
    public fun exportOutputLevels(): String? = null

    /**
     * Folds the levels of a backup ([exportOutputLevels]) into the stored ones: per output the lower of the two,
     * so a restore can make an output quieter but never louder. An output in use takes a lower level at once.
     */
    public suspend fun restoreOutputLevels(encoded: String) {}

    /** Returns every band to flat, clears bass boost and selects the Flat preset; keeps pre-amp. */
    public suspend fun reset()
}

public expect fun equalizerModule(): Module
