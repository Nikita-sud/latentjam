// Copyright (c) 2026 LatentJam Project. SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.smart

import android.content.Context
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest
import kotlin.random.Random
import kotlin.math.abs
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.assertThrows
import org.junit.Assume.assumeTrue
import org.junit.Test

/** Check the app's three actual graphs and session boundaries through the packaged JNI bridge. */
class InferenceDeviceTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val assets by lazy { context.createPackageContext(deviceAppPackage(), Context.CONTEXT_IGNORE_SECURITY).assets }
    private fun model(name: String) = assets.open("ml/$name.onnx").use { it.readBytes() }

    @Test
    fun audioMatchesFpWindowReferenceInBothThreadModes() {
        val bytes = model("mnv4_audio")
        for (parallel in listOf(false, true)) {
            val random = Random(8246)
            val raw = ByteBuffer.allocate(4 * 384 * 4).order(ByteOrder.LITTLE_ENDIAN)
            val session = InferenceSession(bytes, InferenceSession.Graph.Audio, parallel)
            session.use {
                repeat(4) {
                    val window = FloatArray(320_000) { (random.nextFloat() - 0.5f) * 0.35f }
                    val result = checkNotNull(session.audio(window))
                    for (v in result) raw.putFloat(v)
                    if (parallel) {
                        assertTrue(result.contentEquals(checkNotNull(session.audio(window, callerOnly = true))))
                        assertTrue(result.contentEquals(checkNotNull(session.audio(window))))
                    }
                }
                assertThrows(IllegalArgumentException::class.java) { session.audio(FloatArray(1)) }
            }
            session.close()
            assertThrows(IllegalStateException::class.java) { session.audio(FloatArray(320_000)) }
            // SHA-256 of four little-endian fp_window outputs from the verified host lj-infer build.
            assertEquals(
                "3dc2c5c5e1804f755a543c97af13d9cc2106ace514132a5d8ff1e6d83193506b",
                MessageDigest.getInstance("SHA-256").digest(raw.array()).toHexString(),
            )
        }
    }

    @Test
    fun textLengthChangesAndSemanticBatchingKeepSessionStateIndependent() {
        val bytes = model("text_encoder")
        assertThrows(IllegalStateException::class.java) { InferenceSession(bytes, InferenceSession.Graph.Audio).close() }
        InferenceSession(bytes, InferenceSession.Graph.Text).use { session ->
            val ids = intArrayOf(2, 47, 77, 3)
            val first = session.tokens(ids)
            for (n in listOf(48, 2, 7, 32, 11, 1)) {
                val tokens = session.tokens(IntArray(n) { 3 + it })
                assertEquals(n * 384, tokens.size)
                assertTrue(tokens.all(Float::isFinite))
            }
            assertTrue(first.contentEquals(session.tokens(ids)))
            assertThrows(IllegalArgumentException::class.java) { session.tokens(IntArray(49)) }
        }
        InferenceSession(model("universal_semantic_head"), InferenceSession.Graph.Semantic).use { session ->
            val x = FloatArray(384 * 3) { ((it % 31) - 15) / 32f }
            val scores = session.semantic(x, 3)
            assertEquals(81, scores.size)
            repeat(3) { row ->
                val one = session.semantic(x.copyOfRange(row * 384, (row + 1) * 384), 1)
                assertTrue(one.indices.all { abs(one[it] - scores[27 * row + it]) < 0.00001f })
            }
        }
    }

    /** Optional local analysis test. Supply 60-second clips under files/inference-fixture. */
    @Test
    fun parallelAnalysisIncludesDecodeAndPooling() = runBlocking {
        val dir = File(context.filesDir, "inference-fixture")
        val files = dir.listFiles()?.filter { it.extension in setOf("mp3", "m4a") }?.sortedBy { it.name }.orEmpty()
        assumeTrue("Supply local ten-second-window fixtures", files.size >= 4)
        val tracks = files.mapIndexed { i, f ->
            TrackDescriptor(id = TrackId("probe-$i"), audioUri = android.net.Uri.fromFile(f).toString(), durationMs = 60_000)
        }
        val wrapped = object : android.content.ContextWrapper(context) {
            override fun getAssets() = this@InferenceDeviceTest.assets
        }
        val expected = mutableListOf<FloatArray>()
        for (parallel in listOf(false, true, true, false, true, false, false, true)) {
            val backend = OnnxEmbeddingBackend(wrapped, SmartEngineConfig(), parallelAudio = parallel)
            try {
                backend.loadModel().getOrThrow()
                backend.embed(tracks.first()).getOrThrow()
                val start = System.nanoTime()
                var n = 0
                backend.embedEach(tracks) { track, result ->
                    assertEquals(tracks[n].id, track.id)
                    val x = result.getOrThrow()
                    if (expected.size == n) expected.add(x) else assertTrue(expected[n].contentEquals(x))
                    n++
                }
                val duration = System.nanoTime() - start
                assertEquals(tracks.size, n)
                println("LJ_NATIVE parallel=$parallel tracks=$n ns=$duration")
            } finally {
                backend.close()
            }
        }
    }
}
