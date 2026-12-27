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
        assertEquals("4d4c783eebbdd840bf442003fa4e1342254589d5b4ed50d8ba0c0f2ddf2f29ef", digest(linear))
        assertEquals("5acd60bb06c6d7a56cf20f9c5e1ffde33213d3dba6ceec34b27a3f2e1469c374", digest(words))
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
        verify(full, "спокойное пианино", -0.03607454f, -0.08585820f, -0.01550681f, 0.08646065f, -0.02790513f, 0.11588857f)
        verify(full, "heavy metal", -0.07270667f, -0.01810039f, 0.00097448f, -0.01780188f, -0.01937282f, 0.02145815f)
        verify(base, "heavy metal", -0.03978382f, -0.08893262f, -0.06358530f, 0.01843613f, 0.02515979f, 0.03812388f)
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
