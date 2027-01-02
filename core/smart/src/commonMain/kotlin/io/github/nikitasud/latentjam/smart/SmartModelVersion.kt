/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

/** Must change whenever audio vectors become incompatible. Asset parity is checked in host tests. */
public const val AUDIO_MODEL_VERSION: String = "fp-window48000-bn-qat-b32-51495f03-v1"

/** Width of a waveform fingerprint, independent of the text encoder and its index. */
public const val AUDIO_EMBEDDING_DIM: Int = 384

/** The semantic bundle is paired with the encoder. The 27-score head still has the original PTQ weights. */
internal const val SEMANTIC_MODEL_VERSION: String = "semantic-27-s384c-b32-on-fpwindow-51495f03-v1"

/** Snapshot key for scores produced by the shipped head on the shipped audio vectors. */
public const val AUDIO_ENERGY_VERSION: String = "$SEMANTIC_MODEL_VERSION-$AUDIO_MODEL_VERSION"

/** The energy store's version key for [encoder]'s vectors: keyed by them as well as by the head that read them. */
internal fun energyVersion(encoder: String): String =
    if (encoder == AUDIO_MODEL_VERSION) AUDIO_ENERGY_VERSION else "$SEMANTIC_MODEL_VERSION-$encoder"

/**
 * The encoders of 0.9.x (an iPhone kept its vectors under a suffix) and of the S384 previews: no build reads their
 * vectors once this one has saved its own.
 */
internal val REPLACED_AUDIO_VERSIONS: List<String> = listOf(
    "mnv4-960-clean-a0-fma-v1-p50q4aq",
    "mnv4-960-clean-a0-fma-v1-p50q4aq-allchannels",
    "s384-c62500-b32-v1",
    "s384-c62500-qat-b32-v2",
)

/** What the energies of [REPLACED_AUDIO_VERSIONS] were kept under. */
internal val REPLACED_ENERGY_VERSIONS: List<String> = listOf(
    "semantic-energy-v1-mnv4-960-clean-a0-fma-v1-p50q4aq",
    "semantic-energy-v1-mnv4-960-clean-a0-fma-v1-p50q4aq-allchannels",
    "semantic-27-s384c-b32-effects-pilot-v1-s384-c62500-b32-v1",
    "semantic-27-s384c-qat-b32-effects-pilot-v2-s384-c62500-qat-b32-v2",
)
