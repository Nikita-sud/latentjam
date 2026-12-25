/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

/** Must change whenever audio vectors become incompatible. Asset parity is checked in host tests. */
public const val AUDIO_MODEL_VERSION: String = "mnv4-960-clean-a0-fma-v1-p50q4aq"

/**
 * What the stored audio vectors of this platform are kept under: the model, and how the platform's decoder feeds it
 * where that has changed. A library analysed under another version is analysed again.
 */
public expect val audioIndexVersion: String

/**
 * The energy store's version key: the semantic head's output on this encoder's vectors. Keyed by the encoder that
 * produced the vectors as well as the head that read them.
 */
internal fun energyVersion(encoder: String): String = "semantic-energy-v1-$encoder"
