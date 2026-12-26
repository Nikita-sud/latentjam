/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.tags.LyricLine
import io.github.nikitasud.latentjam.library.tags.Lyrics
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.io.encoding.Base64
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.TestTimeSource

class LyricsSearchTest {
    @Test fun phraseMatchesAcrossLinesPunctuationAndCyrillicFold() {
        val document = LyricSearchDocument.build("Тихий свет,\nза окном — ещё не вечер")!!
        assertNotNull(document.snippet("СВЕТ за окном"))
        assertNotNull(document.snippet("za oknom eshche"))
        assertNotNull(document.snippet("окном еще не веч"))
        assertNull(document.snippet("окном тихий"))
        assertNull(document.snippet("за"))
    }

    @Test fun contractionsAccentsAndPartialLastWordsWork() {
        val document = LyricSearchDocument.build("Café lights—we can’t stop singing")!!
        assertNotNull(document.snippet("cafe lights we"))
        assertNotNull(document.snippet("cant stop sing"))
        assertNull(document.snippet("top sing"))
    }

    @Test fun aWordWithPhIsFoundAtEveryLetterTyped() {
        val phone = assertNotNull(LyricSearchDocument.build("Hold the telephone, Stefani"))
        for (length in 3.."telephone".length) assertNotNull(phone.snippet("telephone".take(length)), "$length letters")
        assertNotNull(phone.snippet("the telep"))
        assertNull(phone.snippet("step"))
    }

    @Test fun aWordKeepsItsVowelSigns() {
        // Devanagari vowel signs are spacing marks: read as separators, "दिल" was indexed as two bare consonants,
        // and "दाल" (lentils) found the song about the heart.
        val document = LyricSearchDocument.build("दिल से")!!
        assertNotNull(document.snippet("दिल"))
        assertNull(document.snippet("दाल"))
    }

    @Test fun japanesePhrasesCanStartInsideAnUnspacedLine() {
        val document = LyricSearchDocument.build("遠くの空に光が見える")!!
        assertNotNull(document.snippet("空に光"))
        assertNotNull(document.snippet("光が"))
        assertNull(document.snippet("月明かり"))
    }

    @Test fun snippetShowsMatchDeepInsideLongText() {
        val document = LyricSearchDocument.build("before ".repeat(200) + "a hidden silver moon " + "after ".repeat(200))!!
        val snippet = document.snippet("silver moon")!!
        assertTrue("silver moon" in snippet)
        assertTrue(snippet.startsWith("…"))
        assertTrue(snippet.endsWith("…"))
        assertTrue(snippet.length < 180)
    }

    @Test fun lyricMatchesBeatWeakMetadataAndCannotDuplicateTracks() {
        val exact = track("exact").copy(title = "Moon")
        val lyric = track("lyric").copy(title = "Honeymoon")
        val prefix = track("prefix").copy(title = "Moonlight")
        val fuzzy = track("fuzzy").copy(title = "Mood")
        val result = hybridSearch(
            listOf(fuzzy, lyric, prefix, exact), "moon", emptyList(), lyricMatches = setOf(lyric.id, exact.id),
        )
        assertEquals(listOf(exact.id, prefix.id, lyric.id, fuzzy.id), result.map { it.id })
    }

    @Test fun lyricsFindSongsWhoseMetadataDoesNotContainQuery() {
        val song = track("one")
        val snippets = searchLyrics(mapOf(song.id to LyricSearchDocument.build("distant silver moon")!!), "silver moon")
        assertEquals(listOf(song), hybridSearch(listOf(song), "silver moon", emptyList(), lyricMatches = snippets.keys))
    }

    @Test fun reopeningAndRestartingReusePositiveAndNegativeCache() = runTest {
        val songs = listOf(track("with"), track("without"))
        val storage = MemoryStorage()
        var reads = 0
        val reader: suspend (TrackDescriptor) -> Lyrics? = {
            reads++
            if (it.id.value == "with") lyrics("silver moon") else null
        }
        val cache = LyricsSearchCache()
        repeat(2) { cache.load(songs, storage, reader, sourcesRevision = "") {} }
        var restored = emptyMap<TrackId, LyricSearchDocument>()
        LyricsSearchCache().load(songs, storage, reader, sourcesRevision = "") { restored = it }
        assertEquals(2, reads)
        assertEquals(setOf(songs.first().id), restored.keys)
        assertNotNull(restored[songs.first().id]?.snippet("silver moon"))
    }

    @Test fun aLibraryThatHasNotArrivedYetDoesNotEmptyTheIndex() = runTest {
        val storage = MemoryStorage()
        val songs = listOf(track("one"), track("two"))
        var reads = 0
        val reader: suspend (TrackDescriptor) -> Lyrics? = { reads++; lyrics("silver moon") }
        val cache = LyricsSearchCache()
        cache.load(songs, storage, reader, sourcesRevision = "") {}
        assertEquals(2, reads)

        // Search composed before the library is there (it came back open after the process had gone): no songs.
        var shown: Map<TrackId, LyricSearchDocument>? = null
        cache.load(emptyList(), storage, reader, sourcesRevision = "") { shown = it }
        assertEquals(emptyMap(), shown)

        // The library arrives: nothing is read again, in this process or the next.
        var result = emptyMap<TrackId, LyricSearchDocument>()
        cache.load(songs, storage, reader, sourcesRevision = "") { result = it }
        LyricsSearchCache().load(songs, storage, reader, sourcesRevision = "") {}
        assertEquals(2, reads)
        assertEquals(songs.map { it.id }.toSet(), result.keys)
    }

    @Test fun aSongThatIsOnlyOutOfSightKeepsItsLyricsInTheIndex() = runTest {
        val storage = MemoryStorage()
        val shown = track("shown")
        val card = track("card")
        var reads = 0
        val reader: suspend (TrackDescriptor) -> Lyrics? = { reads++; lyrics("silver moon") }
        val cache = LyricsSearchCache()
        cache.load(listOf(shown, card, track("deleted")), storage, reader, sourcesRevision = "") {}
        assertEquals(3, reads)

        // The card is out, one song was deleted, and Search is opened.
        val scan = AutomaticIndexingRequest(listOf(shown), librarySnapshotAuthoritative = true, notShown = setOf(card.id))
        var result = emptyMap<TrackId, LyricSearchDocument>()
        cache.load(listOf(shown), storage, reader, sourcesRevision = "", mayBeOutOfSight = { scan.mayBeOutOfSight(it) }) { result = it }
        assertEquals(setOf(shown.id), result.keys, "what is out of sight is not found")

        // The card is back, in the next process: its song is not read again, one under the deleted id is.
        LyricsSearchCache().load(listOf(shown, card), storage, reader, sourcesRevision = "") {}
        assertEquals(3, reads)
        cache.load(listOf(shown, card, track("deleted")), storage, reader, sourcesRevision = "") {}
        assertEquals(4, reads)
    }

    @Test fun aCardTakenOutWhileSearchIsOpenIsJudgedByTheScanThatMissesIt() = runTest {
        val shown = track("shown")
        val card = track("card")
        val before = AutomaticIndexingRequest(listOf(shown, card), librarySnapshotAuthoritative = true)
        val now = AutomaticIndexingRequest(listOf(shown), librarySnapshotAuthoritative = true, notShown = setOf(card.id))
        var reads = 0
        val reader: suspend (TrackDescriptor) -> Lyrics? = { reads++; lyrics("silver moon") }
        val storage = MemoryStorage()
        val cache = LyricsSearchCache()
        cache.load(listOf(shown, card), storage, reader, sourcesRevision = "", mayBeOutOfSight = before.unlistedSongsToKeep()) {}
        assertEquals(2, reads)

        // The card goes out, and comes back: nothing is read again.
        cache.load(listOf(shown), storage, reader, sourcesRevision = "", mayBeOutOfSight = now.unlistedSongsToKeep()) {}
        // The library lists it again a moment before the list Search shows is built.
        cache.load(listOf(shown), storage, reader, sourcesRevision = "", mayBeOutOfSight = before.unlistedSongsToKeep()) {}
        cache.load(listOf(shown, card), storage, reader, sourcesRevision = "", mayBeOutOfSight = before.unlistedSongsToKeep()) {}
        assertEquals(2, reads)
        // A song that neither lists nor names is gone.
        assertFalse(now.unlistedSongsToKeep()(TrackId("deleted")))
    }

    @Test fun onlyAScanThatCanVouchSaysThatASongIsNotOutOfSight() {
        val gone = TrackId("gone")
        val none: AutomaticIndexingRequest? = null
        assertTrue(none.mayBeOutOfSight(gone))
        assertTrue(AutomaticIndexingRequest(emptyList(), librarySnapshotAuthoritative = false).mayBeOutOfSight(gone))
        assertFalse(AutomaticIndexingRequest(emptyList(), librarySnapshotAuthoritative = true).mayBeOutOfSight(gone))
    }

    @Test fun revisionAndUriChangesInvalidateLyricsAndRemovedTracksArePruned() = runTest {
        val cache = LyricsSearchCache()
        val storage = MemoryStorage()
        val first = track("one")
        var reads = 0
        val reader: suspend (TrackDescriptor) -> Lyrics? = { reads++; lyrics("version $reads") }
        cache.load(listOf(first, track("removed")), storage, reader, sourcesRevision = "") {}
        val changed = first.copy(sourceRevision = "2")
        var result = emptyMap<TrackId, LyricSearchDocument>()
        val snapshots = mutableListOf<Map<TrackId, LyricSearchDocument>>()
        cache.load(listOf(changed), storage, reader, sourcesRevision = "") { snapshots += it; result = it }
        assertTrue(snapshots.first().isEmpty())
        assertEquals(setOf(first.id), result.keys)
        assertNotNull(result[first.id]?.snippet("version 3"))
        cache.load(listOf(changed.copy(audioUri = "file:///new.mp3")), storage, reader, sourcesRevision = "") {}
        assertEquals(4, reads)
    }

    @Test fun changedLyricsSourcesRereadSongsCachedWithoutLyrics() = runTest {
        val storage = MemoryStorage()
        val song = track("one")
        var sidecarVisible = false
        var reads = 0
        val reader: suspend (TrackDescriptor) -> Lyrics? = {
            reads++
            if (sidecarVisible) lyrics("silver moon") else null
        }
        LyricsSearchCache().load(listOf(song), storage, reader, sourcesRevision = "lrc1") {}
        // A folder is granted: the .lrc beside the song becomes readable, even after a restart.
        sidecarVisible = true
        var result = emptyMap<TrackId, LyricSearchDocument>()
        LyricsSearchCache().load(listOf(song), storage, reader, sourcesRevision = "lrc1\ntree") { result = it }
        assertNotNull(result[song.id]?.snippet("silver moon"))
        LyricsSearchCache().load(listOf(song), storage, reader, sourcesRevision = "lrc1\ntree") {}
        assertEquals(2, reads)
    }

    @Test fun anEntryCachedByTheOldLyricsReaderIsReadAgain() = runTest {
        val song = track("one")
        // 0.6.0 could not read M4A lyrics and garbled some MP3 ones; its index keyed each entry by
        // the URI and revision alone and stored this song as having no lyrics.
        fun b64(text: String) = Base64.encode(text.encodeToByteArray())
        val oldPayload = "lyrics-v1\n${b64(song.id.value)}\t${b64("${song.audioUri}\u0000${song.sourceRevision}")}\t\n"
        for (sourcesRevision in listOf("", "lrc1")) {
            var reads = 0
            var result = emptyMap<TrackId, LyricSearchDocument>()
            val storage = MemoryStorage().apply { payload = oldPayload }
            LyricsSearchCache().load(listOf(song), storage, { reads++; lyrics("silver moon") }, sourcesRevision) {
                result = it
            }
            assertEquals(1, reads, "sources '$sourcesRevision'")
            assertNotNull(result[song.id]?.snippet("silver moon"), "sources '$sourcesRevision'")
        }
    }

    @Test fun anOggFileCachedBeforeItsWholeHeaderWasReadIsReadAgainOnceAndNoOtherFileIs() = runTest {
        // 0.9.9 read the first half megabyte of an Ogg file: lyrics behind a big cover were cached as none.
        fun b64(text: String) = Base64.encode(text.encodeToByteArray())
        fun file(name: String) = TrackDescriptor(TrackId(name), fileName = name, audioUri = "content://$name", sourceRevision = "1")
        val songs = listOf("a.opus", "b.OGG", "c.oga", "d.mp3", "e.flac", "f.m4a").map(::file)
        val storage = MemoryStorage().apply {
            payload = "lyrics-v2\n" + songs.joinToString("") {
                "${b64(it.id.value)}\t${b64("${it.audioUri}\u0000${it.sourceRevision}\u0000read2")}\t\t\n"
            }
        }
        val read = ArrayList<String>()
        val reader: suspend (TrackDescriptor) -> Lyrics? = { read += it.id.value; lyrics("silver moon") }
        var result = emptyMap<TrackId, LyricSearchDocument>()
        LyricsSearchCache().load(songs, storage, reader, sourcesRevision = "") { result = it }
        assertEquals(listOf("a.opus", "b.OGG", "c.oga"), read)
        assertNotNull(result[TrackId("a.opus")]?.snippet("silver moon"))
        LyricsSearchCache().load(songs, storage, reader, sourcesRevision = "") {}
        assertEquals(3, read.size, "once")
    }

    @Test fun failedReadIsRetriedInsteadOfCachedAsMissing() = runTest {
        val cache = LyricsSearchCache()
        val storage = MemoryStorage()
        val song = track("one")
        cache.load(listOf(song), storage, { error("temporarily unreadable") }, sourcesRevision = "") {}
        var result = emptyMap<TrackId, LyricSearchDocument>()
        cache.load(listOf(song), storage, { lyrics("silver moon") }, sourcesRevision = "") { result = it }
        assertNotNull(result[song.id]?.snippet("silver moon"))
    }

    @Test fun aSongWhoseTagDoesNotFitInMemoryDoesNotEndTheIndexAndIsRetried() = runTest {
        val cache = LyricsSearchCache()
        val storage = MemoryStorage()
        val songs = listOf(track("huge"), track("fine"))
        var result = emptyMap<TrackId, LyricSearchDocument>()
        val read = mutableListOf<TrackId>()
        val reader: suspend (TrackDescriptor) -> Lyrics? = {
            read += it.id
            if (it.id.value == "huge") throw HeapExhausted()
            lyrics("silver moon")
        }
        cache.load(songs, storage, reader, sourcesRevision = "") { result = it }
        assertEquals(setOf(TrackId("fine")), result.keys)
        read.clear()
        cache.load(songs, storage, reader, sourcesRevision = "") { result = it }
        assertEquals(listOf(TrackId("huge")), read)
    }

    @Test fun cancellationPreservesCompletedWorkWithoutCachingTheInterruptedRead() = runTest {
        val cache = LyricsSearchCache()
        val storage = MemoryStorage()
        val songs = listOf(track("first"), track("second"))
        try {
            cache.load(songs, storage, {
                if (it.id == songs.last().id) throw CancellationException()
                lyrics("first words")
            }, sourcesRevision = "") {}
            error("Expected cancellation")
        } catch (_: CancellationException) { }
        val read = mutableListOf<TrackId>()
        cache.load(songs, storage, { read += it.id; lyrics("second words") }, sourcesRevision = "") {}
        assertEquals(listOf(songs.last().id), read)
    }

    @Test fun failedCacheWriteIsRetriedWithoutRereadingAudio() = runTest {
        val cache = LyricsSearchCache()
        val storage = MemoryStorage().apply { failWrite = true }
        var reads = 0
        val reader: suspend (TrackDescriptor) -> Lyrics? = { reads++; lyrics("silver moon") }
        cache.load(listOf(track("one")), storage, reader, sourcesRevision = "") {}
        assertNull(storage.payload)
        storage.failWrite = false
        cache.load(listOf(track("one")), storage, reader, sourcesRevision = "") {}
        assertNotNull(storage.payload)
        assertEquals(1, reads)
    }

    @Test fun aCacheWriteThatRunsOutOfMemoryKeepsSearchAndIsNotTriedAgain() = runTest {
        val cache = LyricsSearchCache()
        // Thrown where encoding the whole cache into one string would run out of memory.
        val storage = MemoryStorage().apply { writeFailure = HeapExhausted() }
        var result = emptyMap<TrackId, LyricSearchDocument>()
        cache.load(listOf(track("one")), storage, { lyrics("silver moon") }, sourcesRevision = "") { result = it }
        assertNotNull(result[TrackId("one")]?.snippet("silver moon"))
        assertEquals(1, storage.writeAttempts)

        // A new song leaves the cache unsaved again; this process does not try that write again.
        storage.writeFailure = null
        cache.load(listOf(track("one"), track("two")), storage, { lyrics("silver moon") }, sourcesRevision = "") { result = it }
        assertEquals(setOf(TrackId("one"), TrackId("two")), result.keys)
        assertEquals(1, storage.writeAttempts)
        assertNull(storage.payload)
    }

    @Test fun aCacheThatDoesNotFitInMemoryWhenReadBackIsRebuiltNotFatal() = runTest {
        // Thrown where reading the whole cache file into one string would run out of memory.
        val storage = MemoryStorage().apply { payload = "lyrics-v2\n"; readFailure = HeapExhausted() }
        var result = emptyMap<TrackId, LyricSearchDocument>()
        val cache = LyricsSearchCache()
        cache.load(listOf(track("one")), storage, { lyrics("silver moon") }, sourcesRevision = "") { result = it }
        assertNotNull(result[TrackId("one")]?.snippet("silver moon"))
        // Not asked for again in this process, and what was read is kept.
        var reads = 0
        cache.load(listOf(track("one")), storage, { reads++; lyrics("silver moon") }, sourcesRevision = "") { result = it }
        assertEquals(0, reads)
        assertEquals(1, storage.readAttempts)
    }

    @Test fun aLargeLibraryReadForTheFirstTimeRewritesItsCacheFewTimesAndLosesLittleWhenKilled() = runTest {
        val songs = List(30_000) { track("$it") }
        val storage = MemoryStorage()
        var reads = 0
        var mostUnsaved = 0
        LyricsSearchCache(TestTimeSource()).load(songs, storage, {
            // What a process that dies here has read and not kept.
            val unsaved = reads - storage.savedEntries
            if (unsaved > maxOf(320, reads / 4)) mostUnsaved = maxOf(mostUnsaved, unsaved)
            reads++
            null
        }, sourcesRevision = "") {}
        assertTrue(storage.writeAttempts < 40, "${storage.writeAttempts} writes of the whole cache")
        assertEquals(0, mostUnsaved, "songs a kill would lose")
        assertEquals(songs.size, storage.savedEntries)
    }

    @Test fun aSlowReadIsSavedByTheMinuteHoweverLargeTheCacheAlreadyIs() = runTest {
        val clock = TestTimeSource()
        val known = List(20_000) { track("$it") }
        val storage = MemoryStorage()
        LyricsSearchCache(clock).load(known, storage, { null }, sourcesRevision = "") {}
        val writesBefore = storage.writeAttempts

        // 3,000 songs were added, far from a quarter of the cache, and each takes a tenth of a second.
        val added = List(3_000) { track("new $it") }
        LyricsSearchCache(clock).load(known + added, storage, { clock += 100.milliseconds; null }, sourcesRevision = "") {}
        val writes = storage.writeAttempts - writesBefore
        assertTrue(writes in 4..6, "$writes writes in five minutes")
        assertEquals(23_000, storage.savedEntries)
    }

    @Test fun workLeftUnsavedByACancelledPassCountsTowardTheNextSave() = runTest {
        val cache = LyricsSearchCache(TestTimeSource())
        val storage = MemoryStorage()
        val songs = List(600) { track("$it") }
        var reads = 0
        try {
            cache.load(songs, storage, { if (reads == 250) throw CancellationException(); reads++; null }, sourcesRevision = "") {}
            error("Expected cancellation")
        } catch (_: CancellationException) { }
        assertEquals(0, storage.writeAttempts)
        // 64 songs into the next pass 314 are unsaved.
        try {
            cache.load(songs, storage, { if (reads == 320) throw CancellationException(); reads++; null }, sourcesRevision = "") {}
            error("Expected cancellation")
        } catch (_: CancellationException) { }
        assertEquals(314, storage.savedEntries)
    }

    @Test fun corruptedCacheIsRebuilt() = runTest {
        val storage = MemoryStorage().apply { payload = "lyrics-v1\ninvalid\t!!!\tbroken\n" }
        var result = emptyMap<TrackId, LyricSearchDocument>()
        LyricsSearchCache().load(listOf(track("one")), storage, { lyrics("silver moon") }, sourcesRevision = "") { result = it }
        assertEquals(1, result.size)
        assertFalse(storage.payload!!.contains("!!!"))
    }

    private fun track(id: String) = TrackDescriptor(TrackId(id), title = "Song $id", audioUri = "file:///$id.mp3", sourceRevision = "1")
    private fun lyrics(text: String) = Lyrics(listOf(LyricLine(null, text)))
    private class MemoryStorage : LyricsSearchStorage {
        var payload: String? = null
        var failWrite = false
        var writeFailure: Throwable? = null
        var writeAttempts = 0
        var readFailure: Throwable? = null
        var readAttempts = 0
        var savedEntries = 0
        override suspend fun read(): String? {
            readAttempts++
            readFailure?.let { throw it }
            return payload
        }
        override suspend fun write(payload: String) {
            writeAttempts++
            writeFailure?.let { throw it }
            check(!failWrite)
            this.payload = payload
            savedEntries = payload.count { it == '\n' } - 1
        }
    }

    /** What OutOfMemoryError is to common code, which cannot name it: an [Error]. */
    private class HeapExhausted : Error("test heap exhausted")
}
