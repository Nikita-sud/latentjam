/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

/** Must change whenever audio vectors become incompatible. Asset parity is checked in host tests. */
public const val AUDIO_MODEL_VERSION: String = "s384-c62500-qat-b32-v2"

/** Width of a waveform fingerprint, independent of the text encoder and its index. */
public const val AUDIO_EMBEDDING_DIM: Int = 384

/** The semantic bundle is paired with the encoder. The 27-score head still has the original PTQ weights. */
internal const val SEMANTIC_MODEL_VERSION: String = "semantic-27-s384c-qat-b32-effects-pilot-v2"

/** Snapshot key for scores produced by the shipped head on the shipped audio vectors. */
public const val AUDIO_ENERGY_VERSION: String = "$SEMANTIC_MODEL_VERSION-$AUDIO_MODEL_VERSION"
