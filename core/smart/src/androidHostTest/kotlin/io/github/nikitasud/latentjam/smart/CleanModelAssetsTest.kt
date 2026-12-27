/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import java.io.File
import java.security.MessageDigest
import kotlin.test.*

class CleanModelAssetsTest {
    @Test
    fun versionAndGraphsMatchAcrossPlatforms() {
        val android = File("../../androidApp/src/main/assets/ml")
        val ios = File("../../iosApp/iosApp/ml")
        assertEquals(AUDIO_MODEL_VERSION, File(android, "embedding_version.txt").readText().trim())
        val names = android.listFiles()!!.filter { it.isFile }.map { it.name }.sorted()
        assertFalse(names.any { it.startsWith("predictor_") })
        for (name in names) assertContentEquals(File(android, name).readBytes(), File(ios, name).readBytes(), name)
        val metadata = File(android, "semantic_version.txt").readLines()
        assertEquals(SEMANTIC_MODEL_VERSION, metadata.first())
        val hash = MessageDigest.getInstance("SHA-256").digest(File(android, "universal_semantic_head.onnx").readBytes())
            .joinToString("") { "%02x".format(it) }
        assertEquals(384, AUDIO_EMBEDDING_DIM)
        assertEquals(AUDIO_EMBEDDING_DIM, SmartEngineConfig().embeddingDim)
        assertEquals("encoder=$AUDIO_MODEL_VERSION", metadata.single { it.startsWith("encoder=") })
        assertTrue("fitted_encoder=s384-c62500-b32-v1" in metadata)
        val audioHash = MessageDigest.getInstance("SHA-256").digest(File(android, "mnv4_audio.onnx").readBytes())
            .joinToString("") { "%02x".format(it) }
        assertEquals("594d858796a435dc4101859f57be62db2b7c13e77143dc84cdf4be14b5cd5810", audioHash)
        assertTrue("labels=27" in metadata)
        assertTrue("sha256=$hash" in metadata)
        assertEquals("5dd50b6514a2467fd7bf22bb1942267dadeef04ca2b2f5a1bc87b5cd5a3fe069", hash)
        assertEquals(42072L, File(android, "universal_semantic_head.onnx").length())
        assertEquals(2994310L, File(android, "mnv4_audio.onnx").length())
    }
}
