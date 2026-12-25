/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.LibrarySource
import io.github.nikitasud.latentjam.library.MusicLibrary
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class AudioImporterTest {
    private val temporary = "/var/mobile/Containers/Data/Application/0A1B/tmp/"

    @Test
    fun `a picked copy in the temporary directory is the importers to remove`() {
        assertTrue(isInsideDirectory("/var/mobile/Containers/Data/Application/0A1B/tmp/app-Inbox/Song.mp3", temporary))
        assertTrue(isInsideDirectory("/var/mobile/Containers/Data/Application/0A1B/tmp/Song.mp3", temporary.trimEnd('/')))
    }

    @Test
    fun `a file anywhere else is never the importers to remove`() {
        // The user's own music, a neighbour whose name only begins the same, the directory itself.
        assertFalse(isInsideDirectory("/var/mobile/Containers/Data/Application/0A1B/Documents/Imported/Song.mp3", temporary))
        assertFalse(isInsideDirectory("/var/mobile/Containers/Data/Application/0A1B/tmp-old/Song.mp3", temporary))
        assertFalse(isInsideDirectory("/var/mobile/Containers/Data/Application/0A1B/tmp", temporary))
        assertFalse(isInsideDirectory("/var/mobile/Containers/Data/Application/0A1B/tmp/", temporary))
        assertFalse(isInsideDirectory("/var/mobile/Containers/Data/Application/0A1B/tmp/../Documents/Song.mp3", temporary))
    }

    @Test
    fun `an unknown path or directory is a no`() {
        assertFalse(isInsideDirectory(null, temporary))
        assertFalse(isInsideDirectory("/tmp/Song.mp3", null))
        assertFalse(isInsideDirectory("/tmp/Song.mp3", ""))
        assertFalse(isInsideDirectory("/tmp/Song.mp3", "/"))
        assertFalse(isInsideDirectory("tmp/Song.mp3", "tmp"))
    }

    private class HiddenSongs(vararg ids: String, private val writable: Boolean = true) : MusicLibrary {
        val hidden = ids.toMutableSet()
        override suspend fun tracks(): List<TrackDescriptor> = emptyList()
        override suspend fun hide(trackId: TrackId) { hidden += trackId.value }
        override suspend fun unhide(trackId: TrackId) {
            check(writable) { "no room" }
            hidden -= trackId.value
        }
        override suspend fun hiddenTracks(): List<TrackDescriptor> = emptyList()
        override suspend fun hiddenTrackIds(): Set<TrackId> = hidden.mapTo(linkedSetOf()) { TrackId(it) }
        override suspend fun hasHiddenTracks(): Boolean = hidden.isNotEmpty()
        override suspend fun unhideAll() { hidden.clear() }
        override suspend fun sources(): List<LibrarySource> = emptyList()
        override suspend fun setSourceEnabled(sourceId: String, enabled: Boolean) = Unit
    }

    private fun AudioImportResult.counts() = Triple(imported, skipped, failed)

    @Test
    fun `a song imported under the name of a hidden one is shown`() = runTest {
        val library = HiddenSongs("Imported/Track 01.mp3", "Imported/Other.mp3")
        val result = AudioImportResult(1, 0, 1, importedIds = setOf("Imported/Track 01.mp3"))
        // The other hidden song stays hidden, whether it failed to import just now or was not picked at all.
        assertEquals(Triple(1, 0, 1), library.showImported(result).counts())
        assertEquals(setOf("Imported/Other.mp3"), library.hidden)
    }

    @Test
    fun `a hidden song that is there already comes back and counts as imported`() = runTest {
        val library = HiddenSongs("Imported/Hidden.mp3")
        val result = AudioImportResult(0, 2, 0, presentIds = setOf("Imported/Hidden.mp3", "Imported/Shown.mp3"))
        assertEquals(Triple(1, 1, 0), library.showImported(result).counts())
        assertEquals(emptySet(), library.hidden)
    }

    @Test
    fun `a file picked twice at once is one imported song`() = runTest {
        val ids = setOf("Imported/Track 01.mp3")
        val library = HiddenSongs("Imported/Track 01.mp3")
        val result = AudioImportResult(1, 1, 0, importedIds = ids, presentIds = ids)
        assertEquals(Triple(1, 1, 0), library.showImported(result).counts())
        assertEquals(emptySet(), library.hidden)
    }

    @Test
    fun `a name is found in either spelling of its letters`() = runTest {
        val library = HiddenSongs("Imported/Cafe\u0301.mp3")
        val result = AudioImportResult(1, 0, 0, importedIds = setOf("Imported/Caf\u00e9.mp3"))
        assertEquals(Triple(1, 0, 0), library.showImported(result).counts())
        assertEquals(emptySet(), library.hidden)
    }

    @Test
    fun `a song that could not be shown is not reported as imported`() = runTest {
        val library = HiddenSongs("Imported/A.mp3", "Imported/B.mp3", writable = false)
        val result = AudioImportResult(2, 1, 0, importedIds = setOf("Imported/A.mp3", "Imported/C.mp3"), presentIds = setOf("Imported/B.mp3"))
        assertEquals(Triple(1, 0, 2), library.showImported(result).counts())
        assertEquals(setOf("Imported/A.mp3", "Imported/B.mp3"), library.hidden)
    }

    /** A library whose rows have their ids from an earlier file with the same bytes, as Android's registry gives them. */
    private class Rows(
        private val rows: List<TrackDescriptor>,
        private val paths: Map<TrackId, String> = emptyMap(),
        vararg hidden: String,
    ) : MusicLibrary by HiddenSongs(*hidden) {
        val hidden = hidden.toMutableSet()
        override suspend fun allKnownTracks(): List<TrackDescriptor> = rows
        override suspend fun filePaths(ids: List<TrackId>): Map<TrackId, String> = paths.filterKeys { it in ids }
        override suspend fun hiddenTrackIds(): Set<TrackId> = hidden.mapTo(linkedSetOf()) { TrackId(it) }
        override suspend fun unhide(trackId: TrackId) { hidden -= trackId.value }
    }

    private fun row(id: String, number: String = id) =
        TrackDescriptor(id = TrackId(id), audioUri = "content://media/external/audio/media/$number")

    @Test
    fun `a song added again under the id of the hidden one it was is shown`() = runTest {
        // Row 57 has the bytes of the deleted, hidden track 10. Track 11 is hidden and still there.
        val library = Rows(listOf(row("10", number = "57"), row("11"), row("12")), hidden = arrayOf("10", "11"))
        library.showAdded("content://media/external_primary/audio/media/57")
        assertEquals(setOf("11"), library.hidden)
    }

    @Test
    fun `a song added under an id of its own shows no other`() = runTest {
        // The hidden id 57 is an older track's, which has row 60 now; the added file is row 57 and has a new id.
        val library = Rows(listOf(row("57", number = "60"), row("57-1", number = "57")), hidden = arrayOf("57"))
        library.showAdded("content://media/external_primary/audio/media/57")
        assertEquals(setOf("57"), library.hidden)
        library.showAdded("")
        assertEquals(setOf("57"), library.hidden)
    }

    @Test
    fun `a song added by its path is found by its path`() = runTest {
        val path = "/storage/emulated/0/Android/media/app/LatentJam/Song.mp3"
        val library = Rows(
            listOf(row("10", number = "57"), row("11")),
            paths = mapOf(TrackId("10") to path, TrackId("11") to "/storage/emulated/0/Music/Song.mp3"),
            hidden = arrayOf("10", "11"),
        )
        library.showAdded(path)
        assertEquals(setOf("11"), library.hidden)
    }
}
