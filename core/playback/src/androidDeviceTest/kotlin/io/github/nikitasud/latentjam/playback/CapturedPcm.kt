/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import androidx.media3.common.C
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.runBlocking
import org.junit.rules.ExternalResource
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

/**
 * Runs a test at the 0 dB output level and puts the level stored for the phone's current output back afterwards:
 * the equalizer's reset keeps the level, so a developer's own −18 dB would otherwise change what the tests measure.
 */
class UnityOutputLevel : ExternalResource() {
    private var saved = 0

    override fun before() {
        AndroidFloatOutput.resetForTest()
        val controller = AndroidEqualizerController.get(InstrumentationRegistry.getInstrumentation().targetContext)
        saved = controller.state.value.preampMillibels
        runBlocking { controller.setPreamp(0) }
    }

    override fun after() {
        AndroidFloatOutput.resetForTest()
        val controller = AndroidEqualizerController.get(InstrumentationRegistry.getInstrumentation().targetContext)
        runBlocking { controller.setPreamp(saved) }
    }
}
