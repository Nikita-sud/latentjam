/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.DefaultListeningHistory
import io.github.nikitasud.latentjam.history.HistoryStore
import io.github.nikitasud.latentjam.history.ListenEvent
import io.github.nikitasud.latentjam.history.ListenOrigin
import io.github.nikitasud.latentjam.history.ListenStart
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull

class PersonalModelCacheTest {
    @Test
    fun aBuildThatDoesNotFitPlansWithoutThePersonalTermAndWaitsForMoreHistory() = runTest {
        val history = DefaultListeningHistory(MemoryHistoryStore())
        val library = listOf("a", "b").map { TrackDescriptor(id = TrackId(it), artist = "Artist", title = it, durationMs = 200_000L) }
        suspend fun listen(at: Long) = history.record(ListenEvent(TrackId("a"), at, 200_000L, 200_000L, completed = true, skipped = false))
        repeat(8) { listen(it * 1_000_000L) }
        var fits = false
        var builds = 0
        val cache = PersonalModelCache(history, artistKeysOf = {
            builds++
            if (!fits) throw OutOfMemoryError()
            listOf("artist")
        })

        assertNull(cache.model(library), "a heap too small: CORE, not a dead app")
        val tried = builds
        listen(9_000_000L)
        assertNull(cache.model(library), "an eighth more history is not tried again")
        assertEquals(tried, builds)

        fits = true
        listen(10_000_000L)
        assertNotNull(cache.model(library), "a quarter more history is tried again")
    }

    @Test
    fun aClearedHistoryIsTriedAgainAfterAFailure() = runTest {
        val history = DefaultListeningHistory(MemoryHistoryStore())
        val library = listOf("a", "b").map { TrackDescriptor(id = TrackId(it), artist = "Artist", title = it, durationMs = 200_000L) }
        suspend fun listen(at: Long) = history.record(ListenEvent(TrackId("a"), at, 200_000L, 200_000L, completed = true, skipped = false))
        repeat(8) { listen(it * 1_000_000L) }
        var fits = false
        val cache = PersonalModelCache(history, artistKeysOf = {
            if (!fits) throw OutOfMemoryError()
            listOf("artist")
        })
        assertNull(cache.model(library))

        fits = true
        history.clear()
        listen(1L)
        assertNotNull(cache.model(library), "a smaller history is not the one that failed")
    }

    @Test
    fun aCorrectedTagIsReadBeforeTheNextListen() = runTest {
        val history = DefaultListeningHistory(MemoryHistoryStore())
        history.record(ListenEvent(TrackId("a"), 1_000L, 200_000L, 200_000L, completed = true, skipped = false))
        val library = listOf("a", "b").map { TrackDescriptor(id = TrackId(it), artist = "Artsit", title = it, durationMs = 200_000L) }
        val read = ArrayList<String?>()
        val cache = PersonalModelCache(history, artistKeysOf = { read += it.artist; listOfNotNull(it.artist) }, clock = { 2_000L })
        cache.model(library)
        cache.model(library.map { it.copy() })
        assertEquals(listOf<String?>("Artsit", "Artsit"), read, "an unchanged library is not read again")

        read.clear()
        cache.model(library.map { if (it.id.value == "a") it.copy(artist = "Artist") else it })
        assertEquals(listOf<String?>("Artist", "Artsit"), read)
    }

    @Test
    fun listensGivenToAnotherTrackAreReadBeforeTheNextListen() = runTest {
        val history = DefaultListeningHistory(MemoryHistoryStore())
        history.record(ListenEvent(TrackId("a"), 1_000L, 200_000L, 200_000L, completed = true, skipped = false))
        val library = listOf("a", "b").map { TrackDescriptor(id = TrackId(it), artist = "Artist", title = it, durationMs = 200_000L) }
        var read = 0
        val cache = PersonalModelCache(history, artistKeysOf = { read++; listOf("artist") }, clock = { 2_000L })
        cache.model(library)
        assertEquals(2, read)

        assertEquals(1, history.moveListens(mapOf(TrackId("a") to TrackId("b"))))
        cache.model(library)
        assertEquals(4, read, "the model is built again")
    }

    @Test
    fun anImportedLogInReverseSessionOrderKeepsStableTiesAndAgesToItsNewestListen() = runTest {
        val library = listOf("a", "b").map { TrackDescriptor(id = TrackId(it), artist = "Artist", title = it, durationMs = 200_000L) }
        fun session(at: Long) = library.map {
            ListenEvent(it.id, at, 200_000L, 200_000L, completed = true, skipped = false, origin = ListenOrigin(ListenStart.USER_PICK))
        }
        val first = session(1_000L)
        val second = session(86_401_000L)
        suspend fun evidence(events: List<ListenEvent>): Pair<Int, Float> {
            val history = DefaultListeningHistory(MemoryHistoryStore())
            history.replace(events)
            val cache = PersonalModelCache(history, artistKeysOf = { listOf("artist") }, localDay = { it / 86_400_000L }, clock = { 0L })
            val model = assertNotNull(cache.model(library))
            val a = model.songOf(TrackId("a"))
            val b = model.songOf(TrackId("b"))
            return model.sessions(a, b) to model.positive(a, b)
        }
        val chronological = evidence(first + second)
        assertEquals(2, chronological.first)
        assertEquals(chronological, evidence(second + first))
    }

    private class MemoryHistoryStore : HistoryStore {
        private val lines = mutableListOf<String>()
        override suspend fun append(line: String) { lines += line }
        override suspend fun readAll(): List<String> = lines.toList()
        override suspend fun replaceAll(lines: List<String>) {
            this.lines.clear()
            this.lines += lines
        }
        override suspend fun clear() { lines.clear() }
    }

    /** Named as the JVM's, which common Kotlin cannot name: the cache recognises it by its name. */
    private class OutOfMemoryError : Error("out of memory")

    @Test
    fun anErrorThatIsNotMemoryIsNotHidden() = runTest {
        val history = DefaultListeningHistory(MemoryHistoryStore())
        history.record(ListenEvent(TrackId("a"), 1L, 200_000L, 200_000L, completed = true, skipped = false))
        val cache = PersonalModelCache(history, artistKeysOf = { throw AssertionError("a bug") })
        kotlin.test.assertFailsWith<AssertionError> {
            cache.model(listOf(TrackDescriptor(id = TrackId("a"), artist = "Artist", title = "a", durationMs = 200_000L)))
        }
    }
}
