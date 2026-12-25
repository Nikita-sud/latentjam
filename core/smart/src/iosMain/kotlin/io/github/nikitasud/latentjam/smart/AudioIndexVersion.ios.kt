/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

/**
 * Up to 0.9.9 an iPhone analysed the left channel of a stereo song alone. Those vectors are kept under the bare model
 * version; the ones made from every channel have a version of their own.
 */
public actual val audioIndexVersion: String get() = "$AUDIO_MODEL_VERSION-allchannels"
