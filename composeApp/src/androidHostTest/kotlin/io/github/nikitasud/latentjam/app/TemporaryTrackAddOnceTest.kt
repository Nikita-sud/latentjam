/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackId
import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.nio.file.Files
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertTrue
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest

@OptIn(ExperimentalCoroutinesApi::class)
internal class TemporaryTrackAddOnceTest {

    private val root: File = Files.createTempDirectory("temporary-track-add").toFile()
    private val cache = TemporaryTrackCache(File(root, "external-track"))
    private val info = TemporaryTrackInfo(title = "Song", artist = "Artist", album = "Album", mimeType = "audio/flac")

    @AfterTest
    fun cleanUp() {
        root.deleteRecursively()
    }

    private fun keep(vararg bytes: Byte): TrackId {
        val staged = cache.stage(ByteArrayInputStream(bytes), bytes.size.toLong(), freeBytes = { Long.MAX_VALUE }, checkActive = {})
        return TrackId(cache.keep(staged, info, null).id).also(TemporaryTracksAdded::remove)
    }

    @Test
    fun `two taps and a restart make one library copy`() = runTest {
        val id = keep(1, 2, 3)
        var copies = 0
        val release = CompletableDeferred<Unit>()

        val first = async { addTemporaryCopyOnce(cache, id) { copies++; release.await(); true } }
        val second = async { addTemporaryCopyOnce(cache, id) { copies++; true } }
        runCurrent()
        // The action is taken away while the first copy is still being written.
        assertTrue(id in TemporaryTracksAdded.ids.value)
        release.complete(Unit)

        assertTrue(first.await())
        assertTrue(second.await())
        assertEquals(1, copies)
        assertTrue(assertNotNull(cache.entry(id.value)).info.addedToLibrary)

        // A new process: the memory of the mark is gone, the file beside the copy still says it.
        TemporaryTracksAdded.remove(id)
        val afterRestart = TemporaryTrackCache(File(root, "external-track"))
        assertTrue(addTemporaryCopyOnce(afterRestart, id) { copies++; true })
        assertEquals(1, copies)
        assertTrue(id in TemporaryTracksAdded.ids.value)
        TemporaryTracksAdded.remove(id)
    }

    @Test
    fun `a copy that failed offers the action again and may be tried again`() = runTest {
        val id = keep(4, 5, 6)
        var copies = 0

        assertFalse(addTemporaryCopyOnce(cache, id) { copies++; false })
        assertFalse(id in TemporaryTracksAdded.ids.value)
        assertFalse(assertNotNull(cache.entry(id.value)).info.addedToLibrary)

        assertFailsWith<IOException> { addTemporaryCopyOnce(cache, id) { copies++; throw IOException("no room") } }
        assertFalse(id in TemporaryTracksAdded.ids.value)

        assertTrue(addTemporaryCopyOnce(cache, id) { copies++; true })
        assertEquals(3, copies)
        assertTrue(assertNotNull(cache.entry(id.value)).info.addedToLibrary)
        TemporaryTracksAdded.remove(id)
    }

    @Test
    fun `a track whose copy is gone is not added`() = runTest {
        val gone = TrackId("ext:" + "0".repeat(32))
        assertFalse(addTemporaryCopyOnce(cache, gone) { error("there is nothing to copy") })
        assertFalse(gone in TemporaryTracksAdded.ids.value)
    }
}
