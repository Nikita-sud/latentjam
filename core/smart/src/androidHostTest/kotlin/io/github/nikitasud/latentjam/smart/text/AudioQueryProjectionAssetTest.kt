/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart.text

import java.io.File
import java.security.MessageDigest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertNotNull
import kotlin.test.assertNull

class AudioQueryProjectionAssetTest {
    private val assets = File("../../androidApp/src/main/assets/ml")
    private val linear = File(assets, "linear384.f16").readBytes()
    private val words = File(assets, "words.ljq").readBytes()

    @Test
    fun shippedWeightsMatchTheProjectionExport() {
        fun digest(bytes: ByteArray) = MessageDigest.getInstance("SHA-256")
            .digest(bytes).joinToString("") { "%02x".format(it) }
        assertEquals("c4a8c4fecc630cc3a200d5753203e394bafd49dc260d5a0a28b4e35bf5a9d2ad", digest(linear))
        assertEquals("cf13f3c79bd6a3ed4f9aff10dd77580edf477411b2ccf5429992b9e996fa8ef5", digest(words))
    }

    @Test
    fun bilingualAndLinearPredictionsMatchTheReference() {
        // The Python exporter scored the same synthetic unit vector for both phrases.
        // Only the optional word features can distinguish them.
        val input = FloatArray(384).apply { this[0] = 0.6f; this[42] = -0.8f }
        val original = input.copyOf()
        val full = AudioQueryProjection.fromBytes(linear, words)
        val base = AudioQueryProjection.fromBytes(linear)
        val indices = intArrayOf(0, 21, 42, 101, 200, 383)
        fun verify(model: AudioQueryProjection, phrase: String, vararg reference: Float) {
            val result = assertNotNull(model.project(phrase, input))
            assertEquals(384, result.size)
            assertEquals(1.0, result.sumOf { it.toDouble() * it }, 1e-5)
            indices.forEachIndexed { i, j -> assertEquals(reference[i], result[j], 1e-5f, "$phrase at $j") }
        }
        verify(full, "спокойное пианино", -0.0164796000f, -0.0850899200f, -0.0156006100f, 0.0677632000f, -0.0474770700f, 0.1023265900f)
        verify(full, "heavy metal", -0.0956521500f, -0.0072034500f, 0.0103005200f, -0.0007116400f, -0.0099305700f, 0.0384963900f)
        verify(base, "heavy metal", -0.0413431300f, -0.0959464200f, -0.0579435800f, -0.0016992600f, 0.0119420700f, 0.0257276100f)
        assertContentEquals(original, input)
    }

    @Test
    fun rejectsTruncationBadMagicAndNonFiniteWeights() {
        assertFailsWith<IllegalArgumentException> { AudioQueryProjection.fromBytes(linear.copyOf(linear.size - 1)) }
        val infinity = linear.copyOf().apply { this[0] = 0; this[1] = 0x7c }
        assertFailsWith<IllegalArgumentException> { AudioQueryProjection.fromBytes(infinity) }
        assertFailsWith<IllegalArgumentException> { AudioQueryProjection.fromBytes(linear, words.copyOf(words.size - 1)) }
        val badHeader = words.copyOf().apply { this[0] = 0 }
        assertFailsWith<IllegalArgumentException> { AudioQueryProjection.fromBytes(linear, badHeader) }
    }

    @Test
    fun invalidTextVectorsDoNotProduceHits() {
        val model = AudioQueryProjection.fromBytes(linear, words)
        assertNull(model.project("rock", FloatArray(383)))
        assertNull(model.project("rock", FloatArray(384)))
        assertNull(model.project("rock", FloatArray(384) { 1f }))
        assertNull(model.project("rock", FloatArray(384).apply { this[3] = Float.NaN }))
    }
}
