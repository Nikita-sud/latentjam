/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import io.github.nikitasud.latentjam.smart.chain.LyricMoodHead
import io.github.nikitasud.latentjam.smart.text.BertWordPieceTokenizer
import io.github.nikitasud.latentjam.smart.text.TextEncoder
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

internal class LyricMoodEngineTest {

    private class LocalMemoryStore : IndexStore {
        var storedVersion: String? = null
        var storedSnapshot: StoredIndexSnapshot? = null
        override suspend fun load(modelVersion: String): Map<TrackId, FloatArray>? =
            loadSnapshot(modelVersion)?.entries
        override suspend fun loadSnapshot(modelVersion: String): StoredIndexSnapshot? =
            if (storedVersion == modelVersion) storedSnapshot else null
        override suspend fun save(modelVersion: String, entries: Map<TrackId, FloatArray>) {
            saveSnapshot(modelVersion, StoredIndexSnapshot(entries))
        }
        override suspend fun saveSnapshot(modelVersion: String, snapshot: StoredIndexSnapshot) {
            storedVersion = modelVersion
            storedSnapshot = snapshot.copy(
                entries = snapshot.entries.mapValues { (_, v) -> v.copyOf() },
                identities = snapshot.identities.toMap(),
                failedIdentities = snapshot.failedIdentities.toMap(),
            )
        }
        override suspend fun clear() {
            storedVersion = null
            storedSnapshot = null
        }
    }

    private class StubBackend : EmbeddingBackend {
        override suspend fun loadModel(): Result<Unit> = Result.success(Unit)
        override suspend fun embed(descriptor: TrackDescriptor): Result<FloatArray> =
            Result.success(FloatArray(3) { if (it == 0) 1f else 0f })
        override fun close() = Unit
    }

    private class CountingTextEncoder : TextEncoder {
        var docCalls = 0
        override suspend fun load(): Result<Unit> = Result.success(Unit)
        override fun encode(metadata: String): FloatArray? = FloatArray(TextEncoder.TEXT_DIM) { if (it == 0) 1f else 0f }
        override fun encodeDocument(text: String, maxChunks: Int): FloatArray? {
            docCalls++
            return FloatArray(TextEncoder.TEXT_DIM) { if (it == 0) 1f else 0f }
        }
        override fun close() = Unit
    }

    @Test
    fun `BertWordPieceTokenizer encodeChunks splits long text up to maxChunks windows`() {
        val vocab = mapOf("[UNK]" to 0, "[CLS]" to 1, "[SEP]" to 2, "cry" to 3, "party" to 4)
        val tok = BertWordPieceTokenizer(vocab, maxLen = 6) // 4 body tokens per chunk
        assertTrue(tok.encodeChunks("   ").isEmpty())
        val chunks = tok.encodeChunks("cry ".repeat(11).trim(), maxChunkTokens = 6, maxChunks = 2)
        assertEquals(2, chunks.size)
        assertEquals(listOf(1, 3, 3, 3, 3, 2), chunks[0].toList())
        assertEquals(listOf(1, 3, 3, 3, 3, 2), chunks[1].toList())
    }

    @Test
    fun `stageLyricMoods persists scores skips unchanged empty tracks and invalidates on revision change`() = runTest {
        val audioStore = LocalMemoryStore()
        val moodStore = LocalMemoryStore()
        val encoder = CountingTextEncoder()
        val tracks = listOf(
            TrackDescriptor(id = TrackId("has_lyrics"), audioUri = "file:///a.mp3", sourceRevision = "rev1"),
            TrackDescriptor(id = TrackId("instrumental"), audioUri = "file:///b.mp3", sourceRevision = "rev1"),
        )
        val engine1 = DefaultSimilarityEngine(
            backend = StubBackend(),
            index = InMemoryVectorIndex(dim = 3),
            store = audioStore,
            config = SmartEngineConfig(embeddingDim = 3, modelVersion = "m1"),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "lyric-test-1"),
            textEncoder = encoder,
            lyricMoodStore = moodStore,
        )
        engine1.initialize().getOrThrow()
        engine1.synchronizeLibrary(tracks)

        var reads = 0
        val staged1 = engine1.stageLyricMoods(tracks) { t ->
            reads++
            if (t.id.value == "has_lyrics") {
                "I am crying alone tonight with tears and pain and broken heart goodbye forever sorrow."
            } else {
                null
            }
        }
        assertEquals(1, staged1)
        assertEquals(2, reads)
        assertEquals(1, encoder.docCalls)
        engine1.persistPendingAnalysis()

        val persisted = moodStore.storedSnapshot!!
        assertEquals(1, persisted.entries.size)
        assertEquals(LyricMoodHead.AXES, persisted.entries[TrackId("has_lyrics")]!!.size)
        assertTrue(TrackId("instrumental") in persisted.failedIdentities)

        // Restart: restored snapshot must prevent reopening EITHER file while revisions stay unchanged.
        val engine2 = DefaultSimilarityEngine(
            backend = StubBackend(),
            index = InMemoryVectorIndex(dim = 3),
            store = audioStore,
            config = SmartEngineConfig(embeddingDim = 3, modelVersion = "m1"),
            dispatcher = Dispatchers.Default.limitedParallelism(1, "lyric-test-2"),
            textEncoder = encoder,
            lyricMoodStore = moodStore,
        )
        engine2.initialize().getOrThrow()
        engine2.synchronizeLibrary(tracks)

        var readsAfterRestart = 0
        val staged2 = engine2.stageLyricMoods(tracks) { _ -> readsAfterRestart++; null }
        assertEquals(0, staged2)
        assertEquals(0, readsAfterRestart, "unchanged files (including empty-lyrics tracks) must not be reopened")

        // File edit (new sourceRevision on instrumental): only the edited track is re-checked.
        val updatedTracks = listOf(
            tracks[0],
            TrackDescriptor(id = TrackId("instrumental"), audioUri = "file:///b.mp3", sourceRevision = "rev2"),
        )
        engine2.synchronizeLibrary(updatedTracks)
        var reopenedIds = mutableListOf<String>()
        val staged3 = engine2.stageLyricMoods(updatedTracks) { t ->
            reopenedIds += t.id.value
            "Party club dancing tonight celebrate drinks hands up fun groove weekend music time right now!"
        }
        assertEquals(1, staged3)
        assertEquals(listOf("instrumental"), reopenedIds)
    }
}
