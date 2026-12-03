/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.temporaryTrackId
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
internal class TemporaryTrackTest {

    private val a = TrackDescriptor(TrackId("1"), title = "A")
    private val b = TrackDescriptor(TrackId("2"), title = "B")
    private val opened = TrackDescriptor(temporaryTrackId("0123abcd"), title = "Opened", audioUri = "file:///cache/audio")

    @Test
    fun `the copies are let go only when the last temporary track leaves a player that held one`() = runTest {
        var released = 0
        val states = flowOf(
            NowPlaying(),                                                         // launch: nothing restored yet
            NowPlaying(track = a, queue = listOf(a), queueIndex = 0),             // library music
            NowPlaying(track = opened, queue = listOf(opened), queueIndex = 0),   // a file from another app
            NowPlaying(track = opened, isPlaying = true, queue = listOf(opened), queueIndex = 0),
            NowPlaying(track = a, queue = listOf(a, opened), queueIndex = 0),     // still queued
            NowPlaying(track = a, queue = listOf(a), queueIndex = 0, sourceQueue = listOf(opened)),
            NowPlaying(track = a, queue = listOf(a), queueIndex = 0),             // gone: released
            NowPlaying(track = b, queue = listOf(b), queueIndex = 0),
            NowPlaying(track = opened, queue = listOf(opened), queueIndex = 0),
            NowPlaying(),                                                         // gone again: released
        )

        releaseTemporaryCopiesWhenUnused(states) { released++ }

        // The first leaving is followed at once by a temporary track again and releases nothing; the last one
        // stays, and gets both passes.
        assertEquals(2, released)
    }

    @Test
    fun `a copy too fresh to let go is taken by a second pass unless a temporary track is back`() = runTest {
        val states = MutableStateFlow(NowPlaying(track = opened, queue = listOf(opened), queueIndex = 0))
        var released = 0
        val watching = launch {
            releaseTemporaryCopiesWhenUnused(states, settleMs = 100, againAfterMs = 1_000) { released++ }
        }
        runCurrent()

        // The player reports an empty queue for a moment while it rebuilds one: nothing is let go.
        states.value = NowPlaying()
        advanceTimeBy(50)
        states.value = NowPlaying(track = opened, queue = listOf(opened), queueIndex = 0)
        advanceTimeBy(5_000)
        assertEquals(0, released)

        states.value = NowPlaying(track = a, queue = listOf(a), queueIndex = 0)
        advanceTimeBy(99)
        assertEquals(0, released)
        advanceTimeBy(2)
        assertEquals(1, released)
        advanceTimeBy(1_000)
        assertEquals(2, released)

        states.value = NowPlaying(track = opened, queue = listOf(opened), queueIndex = 0)
        runCurrent()
        states.value = NowPlaying(track = a, queue = listOf(a), queueIndex = 0)
        advanceTimeBy(101)
        assertEquals(3, released)
        // Another file from another app arrives before the second pass: its copy is not touched.
        states.value = NowPlaying(track = opened, queue = listOf(opened), queueIndex = 0)
        advanceTimeBy(5_000)
        assertEquals(3, released)
        watching.cancel()
    }

    @Test
    fun `a player that never held a temporary track releases nothing`() = runTest {
        var released = 0
        releaseTemporaryCopiesWhenUnused(flowOf(NowPlaying(), NowPlaying(track = a, queue = listOf(a), queueIndex = 0), NowPlaying())) {
            released++
        }
        assertEquals(0, released)
    }

    @Test
    fun `the second release comes after a copy has stopped counting as fresh`() {
        assertTrue(TEMPORARY_COPY_SECOND_RELEASE_MS > TEMPORARY_COPY_FRESH_MS)
    }

    @Test
    fun `the copies a launch keeps are those the saved session and the player name`() {
        val other = TrackDescriptor(temporaryTrackId("ffff0000"), title = "Other")
        val saved = ResumePlayback(
            trackId = "1", shuffleMode = "OFF", positionMs = 0, queueTrackIds = listOf("1", opened.id.value),
            sourceQueueTrackIds = listOf("2"),
        )
        val now = NowPlaying(track = a, queue = listOf(a), queueIndex = 0, sourceQueue = listOf(other))

        assertEquals(setOf(opened.id.value, other.id.value), namedTemporaryTracks(saved, now))
        assertEquals(setOf(other.id.value), namedTemporaryTracks(null, now))
        assertEquals(emptySet(), namedTemporaryTracks(null, NowPlaying(track = a, queue = listOf(a, b), queueIndex = 0)))
    }

    @Test
    fun `only a track with the temporary id is temporary`() {
        assertTrue(isTemporaryTrack(opened))
        assertFalse(isTemporaryTrack(a))
        assertFalse(isTemporaryTrack(null))
    }

    @Test
    fun `history sees nothing playing while a temporary track plays`() {
        val now = NowPlaying(
            track = opened, isPlaying = true, positionMs = 30_000, durationMs = 90_000,
            queue = listOf(opened, a), queueIndex = 0, sourceQueue = listOf(opened),
        )

        val seen = withoutTemporaryTracks(now)

        assertNull(seen.track)
        assertFalse(seen.isPlaying)
        assertEquals(listOf(a), seen.queue)
        assertEquals(-1, seen.queueIndex)
        assertEquals(emptyList(), seen.sourceQueue)
    }

    @Test
    fun `a library track after a temporary row keeps its place in the history view`() {
        val now = NowPlaying(track = b, isPlaying = true, queue = listOf(a, opened, b), queueIndex = 2)

        val seen = withoutTemporaryTracks(now)

        assertEquals(b, seen.track)
        assertTrue(seen.isPlaying)
        assertEquals(listOf(a, b), seen.queue)
        assertEquals(1, seen.queueIndex)
    }

    @Test
    fun `a state with no temporary track is handed back unchanged`() {
        val now = NowPlaying(track = a, isPlaying = true, queue = listOf(a, b), queueIndex = 0)
        assertSame(now, withoutTemporaryTracks(now))
    }

    @Test
    fun `restore rebuilds the saved temporary track from its copy`() = runTest {
        val saved = ResumePlayback(
            trackId = opened.id.value, shuffleMode = "SMART", positionMs = 12_000,
            queueTrackIds = listOf(opened.id.value), queueIndex = 0,
        )
        val asked = mutableListOf<String>()

        val library = withSavedTemporaryTrack(listOf(a, b), saved) { id -> asked += id; opened.takeIf { it.id.value == id } }

        assertEquals(listOf(a, b, opened), library)
        assertEquals(listOf(opened.id.value), asked)
    }

    @Test
    fun `restore falls back to the plain library when the copy is gone`() = runTest {
        val saved = ResumePlayback(trackId = opened.id.value, shuffleMode = "OFF", positionMs = 0)
        val library = listOf(a, b)

        assertSame(library, withSavedTemporaryTrack(library, saved) { null })
    }

    @Test
    fun `a copy of another file does not stand in for the saved one`() = runTest {
        val saved = ResumePlayback(trackId = opened.id.value, shuffleMode = "OFF", positionMs = 0)
        val other = TrackDescriptor(temporaryTrackId("ffff"), title = "Other")

        assertEquals(listOf(a), withSavedTemporaryTrack(listOf(a), saved) { other })
    }

    @Test
    fun `a session of library tracks never reads the copy`() = runTest {
        val saved = ResumePlayback(trackId = a.id.value, shuffleMode = "OFF", positionMs = 0, queueTrackIds = listOf("1", "2"))
        var asked = false
        val library = listOf(a, b)

        assertSame(library, withSavedTemporaryTrack(library, saved) { asked = true; opened })
        assertFalse(asked)
    }
}
