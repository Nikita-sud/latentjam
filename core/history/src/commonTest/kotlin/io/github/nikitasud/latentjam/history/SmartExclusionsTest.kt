/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFails

class SmartExclusionsTest {
    @Test
    fun exclusionsRoundTripArbitraryUnicode() = runTest {
        val store = FakeStore()
        val first = SmartExclusions(store)
        first.excludeTrack(TrackId("folder/трек:1"))
        first.excludeArtist("КИНО")

        val restored = SmartExclusions(store).load()

        assertEquals(setOf(TrackId("folder/трек:1")), restored.trackIds)
        assertEquals(setOf("КИНО"), restored.artists)
    }

    @Test
    fun matcherAsksTheArtistTestOnceAndKeepsTrackExclusions() {
        val asked = mutableListOf<Collection<String>>()
        val state = SmartExclusionState(trackIds = setOf(TrackId("t1")), artists = setOf("Queen"))
        val hides = state.matcher { names -> asked += names; { track -> track.artist == "Queen & David Bowie" } }
        assertEquals(true, hides(TrackDescriptor(TrackId("t1"), artist = "Anyone")))
        assertEquals(true, hides(TrackDescriptor(TrackId("t2"), artist = "Queen & David Bowie")))
        assertEquals(false, hides(TrackDescriptor(TrackId("t3"), artist = "ABBA")))
        assertEquals(listOf<Collection<String>>(setOf("Queen")), asked)
    }

    @Test
    fun noExcludedArtistsNeverAsksTheArtistTest() {
        val hides = SmartExclusionState(trackIds = setOf(TrackId("t1"))).matcher { error("not asked") }
        assertEquals(false, hides(TrackDescriptor(TrackId("t2"), artist = "Queen")))
    }

    @Test
    fun failedWriteDoesNotPublishOptimisticState() = runTest {
        val store = FakeStore(failWrites = true)
        val exclusions = SmartExclusions(store)
        exclusions.load()

        assertFails { exclusions.excludeTrack(TrackId("1")) }
        assertEquals(SmartExclusionState(), exclusions.state.value)
    }

    @Test
    fun artistMatchingIsTrimmedCaseInsensitiveAndDeduplicated() = runTest {
        val exclusions = SmartExclusions(FakeStore())
        exclusions.excludeArtist("  КИНО  ")
        exclusions.excludeArtist("кино")

        val state = exclusions.state.value
        assertEquals(setOf("КИНО"), state.artists)
        assertEquals(
            true,
            state.excludes(TrackDescriptor(TrackId("song"), artist = " кино ")),
        )

        exclusions.includeArtist("  кино ")
        assertEquals(false, exclusions.state.value.excludesArtist("КИНО"))
    }

    @Test
    fun trackAndArtistExclusionsShareOneRecommendationPredicate() {
        val state = SmartExclusionState(
            trackIds = setOf(TrackId("blocked-track")),
            artists = setOf("Blocked Artist"),
        )

        assertEquals(
            true,
            state.excludes(TrackDescriptor(TrackId("blocked-track"), artist = "Allowed Artist")),
        )
        assertEquals(
            true,
            state.excludes(TrackDescriptor(TrackId("other"), artist = "blocked artist")),
        )
        assertEquals(
            false,
            state.excludes(TrackDescriptor(TrackId("allowed"), artist = "Allowed Artist")),
        )
    }

    @Test
    fun aMergeOrAReplaceKeepsOneRowForAnArtistWrittenInTwoCases() = runTest {
        val exclusions = SmartExclusions(FakeStore())
        exclusions.excludeArtist("Queen")

        exclusions.merge(SmartExclusionState(artists = setOf("queen", "ABBA")))
        // The device's own spelling stays; the backup's adds nothing for that artist.
        assertEquals(setOf("Queen", "ABBA"), exclusions.state.value.artists)

        exclusions.replace(SmartExclusionState(artists = setOf("Muse", "MUSE ", "muse")))
        assertEquals(setOf("Muse"), exclusions.state.value.artists)
    }

    @Test
    fun aTrackLineWithNoIdExcludesNoTrack() = runTest {
        // "20" is a lone space, "7431" is "t1".
        val store = FakeStore(lines = listOf("T", "T:", "T:20", "T:7431"))
        assertEquals(setOf(TrackId("t1")), SmartExclusions(store).load().trackIds)
    }

    @Test
    fun aLineThisBuildCannotReadStaysThroughEveryChangeUntilTheExclusionsAreCleared() = runTest {
        // An album exclusion of a later version, and a line whose hex is damaged.
        val store = FakeStore(lines = listOf("B:616c62756d", "T:7431", "", "A:zz"))
        val exclusions = SmartExclusions(store)
        assertEquals(setOf(TrackId("t1")), exclusions.load().trackIds)

        exclusions.excludeArtist("ABBA")
        assertEquals(listOf("T:7431", "A:41424241", "B:616c62756d", "A:zz"), store.lines)
        exclusions.merge(SmartExclusionState(trackIds = setOf(TrackId("t2"))))
        exclusions.replace(SmartExclusionState(trackIds = setOf(TrackId("t3"))))
        assertEquals(listOf("T:7433", "B:616c62756d", "A:zz"), store.lines)
        SmartExclusions(store).includeTrack(TrackId("t3"))
        assertEquals(listOf("B:616c62756d", "A:zz"), store.lines)

        // Nothing is excluded that this build knows of, and a clear still removes the rest.
        val again = SmartExclusions(store)
        again.clear()
        assertEquals(emptyList(), store.lines)
        again.excludeTrack(TrackId("t1"))
        assertEquals(listOf("T:7431"), store.lines)
    }

    @Test
    fun aClearThatFailsKeepsTheExclusionsAndTheLinesItCouldNotRead() = runTest {
        val store = FakeStore(lines = listOf("T:7431", "B:616c62756d"))
        val exclusions = SmartExclusions(store)
        exclusions.load()
        store.failWrites = true
        assertFails { exclusions.clear() }
        assertEquals(setOf(TrackId("t1")), exclusions.state.value.trackIds)
        store.failWrites = false
        exclusions.includeTrack(TrackId("t1"))
        assertEquals(listOf("B:616c62756d"), store.lines)
    }

    private class FakeStore(
        var lines: List<String> = emptyList(),
        var failWrites: Boolean = false,
    ) : SmartExclusionStore {
        override suspend fun read(): List<String> = lines

        override suspend fun write(lines: List<String>) {
            if (failWrites) error("disk full")
            this.lines = lines
        }
    }

    @Test
    fun anArtistInEitherUnicodeFormIsOneRow() = runTest {
        val composed = "Beyonc\u00E9"
        val decomposed = "Beyonce\u0301"
        val hex = { text: String -> text.encodeToByteArray().joinToString("") { (it.toInt() and 0xff).toString(16).padStart(2, '0') } }
        val exclusions = SmartExclusions(FakeStore())
        exclusions.excludeArtist(composed)
        exclusions.excludeArtist("$decomposed ")
        exclusions.merge(SmartExclusionState(artists = setOf(decomposed)))
        assertEquals(setOf(composed), exclusions.state.value.artists)
        assertEquals(true, exclusions.state.value.excludesArtist(decomposed))
        exclusions.includeArtist(decomposed)
        assertEquals(emptySet(), exclusions.state.value.artists)

        // Both rows, as 0.9.9 could store them, are read as one, and one tap takes both back.
        val old = FakeStore(lines = listOf("A:${hex(decomposed)}", "A:${hex(composed)}"))
        val restored = SmartExclusions(old)
        assertEquals(setOf(decomposed), restored.load().artists)
        restored.includeArtist(composed)
        assertEquals(emptyList(), old.lines)
    }
}
