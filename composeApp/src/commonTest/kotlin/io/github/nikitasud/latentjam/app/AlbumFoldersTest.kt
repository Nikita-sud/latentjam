/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.FolderTree
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class AlbumFoldersTest {

    @Test
    fun aMarkNamesAFolderByItsVolumeAndItsPath() {
        // The same name the folder tree gives the folder, so the page and the library agree on it.
        assertEquals("external_primary:Music/Live 1994", AlbumFolders.keyOf(FolderTree.PRIMARY_VOLUME, "Music/Live 1994"))
        assertEquals("1a2b-3c4d:Music/Live 1994", AlbumFolders.keyOf("1a2b-3c4d", "Music/Live 1994"))
        assertEquals(
            FolderTree.build(listOf(TrackDescriptor(TrackId("a"), folderPath = "Music/Live 1994/", storageVolume = "1a2b-3c4d")))
                .root.folders.single().folders.single().key,
            AlbumFolders.keyOf("1a2b-3c4d", "Music/Live 1994/"),
        )
        // A path that still names its mount point is the same folder.
        assertEquals("external_primary:Music/Live 1994", AlbumFolders.keyOf(null, "/storage/emulated/0/Music/Live 1994"))
        // A platform with one store names no volume.
        assertEquals(":Imported/Live 1994", AlbumFolders.keyOf(null, "Imported/Live 1994"))
    }

    @Test
    fun aFolderOfTheSameNameOnAnotherVolumeOrDeeperIsAnotherFolder() {
        val marked = setOf(AlbumFolders.keyOf(FolderTree.PRIMARY_VOLUME, "Music/Live"))
        assertTrue(AlbumFolders.keyOf(FolderTree.PRIMARY_VOLUME, "Music/Live") in marked)
        assertFalse(AlbumFolders.keyOf("1a2b-3c4d", "Music/Live") in marked)
        assertFalse(AlbumFolders.keyOf(FolderTree.PRIMARY_VOLUME, "Music/Live/CD2") in marked)
        assertFalse(AlbumFolders.keyOf(FolderTree.PRIMARY_VOLUME, "Music") in marked)
        assertFalse(AlbumFolders.keyOf(FolderTree.PRIMARY_VOLUME, "Music/live") in marked)
    }

    @Test
    fun theStoredTextHoldsAnyFolderName() {
        val folders = setOf(
            "external_primary:Music/Live; 1994 = \"Unplugged\", pt. 2",
            "1a2b-3c4d:Музыка/Концерт\n1994",
            "external_primary:",
            ":Imported/🎧",
        )
        val stored = AlbumFolders.encode(folders)
        // Safe inside a backup's key list and a preference alike.
        assertTrue(stored.all { it == ',' || it in '0'..'9' || it in 'a'..'f' }, stored)
        assertEquals(folders, AlbumFolders.decode(stored))
        // The same set is the same text, whatever order it was built in.
        assertEquals(stored, AlbumFolders.encode(folders.reversed().toSet()))
    }

    @Test
    fun nothingStoredAndDamagedTextAreNoMarks() {
        assertEquals(emptySet(), AlbumFolders.decode(null))
        assertEquals(emptySet(), AlbumFolders.decode(""))
        assertEquals("", AlbumFolders.encode(emptySet()))
        // A damaged entry is dropped alone; a name with no volume separator is no folder.
        val good = AlbumFolders.encode(setOf("external_primary:Music/Live"))
        assertEquals(setOf("external_primary:Music/Live"), AlbumFolders.decode("zz,$good,,abc,${"Music".hex()}"))
    }

    @Test
    fun aSetTooLargeToStoreKeepsWhatFits() {
        // A backup field has a ceiling; a set past it must not fail the whole backup.
        val many = (0 until 200).mapTo(LinkedHashSet()) { "external_primary:Music/Album %03d".replace("%03d", it.toString().padStart(3, '0')) }
        val kept = AlbumFolders.decode(AlbumFolders.encode(many, maxChars = 1_000))
        assertTrue(kept.isNotEmpty() && kept.size < many.size)
        assertTrue(AlbumFolders.encode(many, maxChars = 1_000).length <= 1_000)
        assertTrue(many.containsAll(kept))
        // In name order, so the same set always keeps the same folders.
        assertEquals(many.sorted().take(kept.size).toSet(), kept)
    }

    @Test
    fun settingsThatStoreNothingHaveNoMarkedFolder() {
        val settings = GenreEnrichmentTest.MemorySettings()
        assertEquals(emptySet(), settings.albumFolders.value)
        settings.setAlbumFolders(setOf("external_primary:Music"))
        assertEquals(emptySet(), settings.albumFolders.value)
    }

    private fun String.hex(): String = encodeToByteArray().joinToString("") {
        (it.toInt() and 0xff).toString(16).padStart(2, '0')
    }
}
