// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0
package io.github.nikitasud.latentjam.smart.cluster

import io.github.nikitasud.latentjam.smart.AUDIO_EMBEDDING_DIM
import io.github.nikitasud.latentjam.smart.AUDIO_MODEL_VERSION
import io.github.nikitasud.latentjam.smart.FileIndexStore
import io.github.nikitasud.latentjam.smart.HalfRowStore
import io.github.nikitasud.latentjam.smart.InMemoryVectorIndex
import io.github.nikitasud.latentjam.smart.IndexStore
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.text.TextEncoder
import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlinx.coroutines.runBlocking

/** Local replay only. LJ_MAP_COMPARE points to a private directory with the preview's map and text snapshots.
 * LJ_MAP_COMPARE_AUDIO optionally names the audio segment. Output TSVs contain private track IDs.
 */
class MapWeightsReplay {
    @Test
    fun compareLayoutWeights() {
        val dir = System.getenv("LJ_MAP_COMPARE")?.let(::File) ?: return
        val audioFile = System.getenv("LJ_MAP_COMPARE_AUDIO")?.let(::File) ?: File(dir, "../../names/local/index.bin")
        runBlocking {
            val snapshot = checkNotNull(RegionIdentityCodec.decode(File(dir, "map_region_identity.bin").readBytes()))
            val ids = snapshot.ids
            require(ids.size in 3..LibraryLayout.EXACT_MAX_TRACKS && !LibraryLayout.experimentalBackend)
            val text = InMemoryVectorIndex(TextEncoder.TEXT_DIM)
            val audio = InMemoryVectorIndex(AUDIO_EMBEDDING_DIM, HalfRowStore(AUDIO_EMBEDDING_DIM))
            checkNotNull(FileIndexStore(dir, "smart_text_index.bin").loadRows("student-s256x3m-emb4-int8-trusted-v1") { id, vector, _ ->
                text.adopt(id, vector)
            })
            checkNotNull(FileIndexStore(checkNotNull(audioFile.absoluteFile.parentFile), audioFile.name, half = true).loadRows(AUDIO_MODEL_VERSION) { id, vector, _ ->
                audio.adopt(id, vector)
            })
            // Only this offline comparison is allowed to reuse pre-migration coordinates.
            val file = FileIndexStore(dir, "map_layout.bin")
            val baseline = object : IndexStore by file {
                override suspend fun load(modelVersion: String): Map<TrackId, FloatArray>? =
                    file.load("tsne-p20-pca50-v2")
            }
            val stored = baseline.loadStoredLayout()
            val previous = stored.positions
            val coverage = checkNotNull(LibraryVectorFusion.coverageFromIndexes(ids, audio, text, AUDIO_EMBEDDING_DIM, TextEncoder.TEXT_DIM))
            fun rows(weight: Int): LibraryVectorRows {
                val writer = LibraryVectorFusion.rowWriter(coverage, AUDIO_EMBEDDING_DIM, TextEncoder.TEXT_DIM, weight / 100f)
                return LibraryVectorRows(
                    coverage.trackIds, writer.dim, coverage.source, coverage.fingerprint,
                    readChunk = { start, count, out ->
                        repeat(count) { writer.write(coverage.trackIds[start + it], audio, text, out, it * writer.dim) }
                    },
                    verify = { true },
                )
            }
            val hashes = RegionIdentity.hashes(rows(75))
            val matched = hashes.indices.count { hashes[it] == snapshot.hashes[it] }
            println("Fingerprint ${coverage.fingerprint} stored=${stored.fingerprint} matching regions=$matched/${ids.size}")
            assertEquals(ids.size, matched)
            assertEquals(stored.fingerprint, coverage.fingerprint)
            assertTrue(LibraryLayout.covers(previous, ids))
            println("Weights replay: ${ids.size} tracks, ${audio.size} audio, ${text.size} text, ${previous.size} stored")
            for ((weight, warm) in listOf(75 to false, 25 to false, 40 to false, 50 to false, 55 to false, 60 to false, 65 to false,
                40 to true, 50 to true, 55 to true, 25 to true)) {
                val name = "layout$weight" + if (warm) "warm" else ""
                val start = System.nanoTime()
                val space = rows(weight)
                assertEquals(LibraryVectorSource.AUDIO_AND_METADATA, space.source)
                assertEquals(ids, space.trackIds)
                val points = checkNotNull(LibraryLayout.compute(space, if (warm) previous else emptyMap()))
                if (weight == 75) {
                    val differences = points.map { p ->
                        val row = previous.getValue(p.trackId)
                        kotlin.math.hypot(row[0] - p.x, row[1] - p.y)
                    }
                    println("75% positions identical=${differences.count { it == 0f }} mean=${differences.average()} max=${differences.max()}")
                }
                val ms = (System.nanoTime() - start) / 1_000_000
                assertEquals(ids, points.map { it.trackId })
                assertTrue(points.all { it.x in 0f..1f && it.y in 0f..1f })
                File(dir, "$name.tsv").bufferedWriter().use { writer ->
                    for (p in points) writer.write("${p.trackId.value}\t${p.x}\t${p.y}\n")
                }
                println("$name ${points.size} rows ${ms}ms")
            }
        }
    }
}
