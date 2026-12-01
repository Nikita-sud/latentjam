/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import java.nio.ByteBuffer
import kotlin.math.roundToInt

/** Encodings a capture stage placed after the equalizer may see: production writes float. */
internal fun isCapturableEncoding(encoding: Int): Boolean =
    encoding == C.ENCODING_PCM_16BIT || encoding == C.ENCODING_PCM_FLOAT

/** Copies one sample to [output] unchanged and returns it on the 16-bit scale. */
internal fun ByteBuffer.passSample(encoding: Int, output: ByteBuffer): Int = when (encoding) {
    C.ENCODING_PCM_16BIT -> short.also { output.putShort(it) }.toInt()
    C.ENCODING_PCM_FLOAT -> float.also { output.putFloat(it) }.let { (it * 32768f).roundToInt().coerceIn(-32768, 32767) }
    else -> error("Unexpected encoding $encoding")
}
