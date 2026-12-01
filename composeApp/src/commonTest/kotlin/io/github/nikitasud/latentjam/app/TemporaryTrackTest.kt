/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.playback.NowPlaying
import io.github.nikitasud.latentjam.playback.temporaryTrackId
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

internal class TemporaryTrackTest {

    private val a = TrackDescriptor(TrackId("1"), title = "A")
    private val b = TrackDescriptor(TrackId("2"), title = "B")
    private val opened = TrackDescriptor(temporaryTrackId("0123abcd"), title = "Opened", audioUri = "file:///cache/audio")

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
