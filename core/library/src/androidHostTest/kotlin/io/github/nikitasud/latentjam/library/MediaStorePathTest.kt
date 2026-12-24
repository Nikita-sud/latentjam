/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.library

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class MediaStorePathTest {

    @Test
    fun `legacy primary and removable paths return folders without the filename`() {
        assertEquals(
            "Music/Album",
            mediaStoreFolderPath("/storage/emulated/0/Music/Album/song.flac", relativePath = false),
        )
        assertEquals(
            "Music/Album",
            mediaStoreFolderPath("/storage/1234-ABCD/Music/Album/song.flac", relativePath = false),
        )
        assertEquals(
            "mnt/media_rw/1234-ABCD/Music",
            mediaStoreFolderPath("/mnt/media_rw/1234-ABCD/Music/song.flac", relativePath = false),
        )
    }

    @Test
    fun `modern relative path is normalized but not treated as a filename`() {
        assertEquals("Music/Album", mediaStoreFolderPath("Music/Album/", relativePath = true))
    }

    @Test
    fun `media revision changes for size mtime or provider generation`() {
        val original = androidMediaSourceRevision(10, 20, 30)
        assertEquals(original, androidMediaSourceRevision(10, 20, 30))
        kotlin.test.assertNotEquals(original, androidMediaSourceRevision(11, 20, 30))
        kotlin.test.assertNotEquals(original, androidMediaSourceRevision(10, 21, 30))
        kotlin.test.assertNotEquals(original, androidMediaSourceRevision(10, 20, 31))
    }

    @Test
    fun `null MediaStore cursor is an incomplete empty scan`() {
        val scan = mediaStoreLibraryScan { null }

        assertEquals(emptyList(), scan.tracks)
        assertFalse(scan.complete)
        assertFalse(scan.answered)
    }

    @Test
    fun `MediaStore security failure is an incomplete empty scan`() {
        val scan = mediaStoreLibraryScan { throw SecurityException("permission changed") }

        assertEquals(emptyList(), scan.tracks)
        assertFalse(scan.complete)
        assertFalse(scan.answered)
    }

    @Test
    fun `rows given without music access are shown but are not the whole library`() {
        // From Android 10 such a query answers with the files the app itself made, and only those.
        val own = TrackDescriptor(TrackId("7"), title = "Sound of a video")
        val scan = mediaStoreLibraryScan(granted = false) { listOf(own) }

        assertEquals(listOf(own), scan.tracks)
        assertFalse(scan.complete)
        assertTrue(scan.answered)
        assertTrue(mediaStoreLibraryScan(granted = true) { listOf(own) }.complete)
    }

    @Test
    fun `a scan says whether it was made with music access apart from whether it is complete`() {
        val song = TrackDescriptor(TrackId("7"), title = "Song")
        assertFalse(mediaStoreLibraryScan(granted = false) { listOf(song) }.audioAccess)

        val notDurable = mediaStoreLibraryScan(granted = true, durable = { false }) { listOf(song) }
        assertFalse(notDurable.complete)
        assertTrue(notDurable.audioAccess)
    }

    @Test
    fun `music access is the audio permission from Android 13 and shared storage before`() {
        for (sdk in 24..32) assertEquals("android.permission.READ_EXTERNAL_STORAGE", audioReadPermission(sdk))
        for (sdk in 33..36) assertEquals("android.permission.READ_MEDIA_AUDIO", audioReadPermission(sdk))
    }

    @Test
    fun `the volume comes from VOLUME_NAME and else from the legacy path`() {
        assertEquals("external_primary", mediaStoreStorageVolume("external_primary", null))
        assertEquals("1a2b-3c4d", mediaStoreStorageVolume("1a2b-3c4d", null))
        assertEquals("1a2b-3c4d", mediaStoreStorageVolume(" 1A2B-3C4D ", null))
        assertEquals("external_primary", mediaStoreStorageVolume(null, "/storage/emulated/0/Music/song.mp3"))
        assertEquals("external_primary", mediaStoreStorageVolume(null, "/sdcard/song.mp3"))
        assertEquals("1a2b-3c4d", mediaStoreStorageVolume(null, "/storage/1A2B-3C4D/Music/Album/song.flac"))
        assertEquals("1a2b-3c4d", mediaStoreStorageVolume(null, "/storage/1A2B-3C4D/song.flac"))
        assertEquals("1a2b-3c4d", mediaStoreStorageVolume("", "/mnt/media_rw/1A2B-3C4D/Music/song.flac"))
        // Nothing to read a volume from: the device's own storage.
        assertEquals("external_primary", mediaStoreStorageVolume(null, "/data/media/song.mp3"))
        assertEquals("external_primary", mediaStoreStorageVolume(null, null))
    }

    @Test
    fun `successful empty MediaStore cursor is a complete scan`() {
        val scan = mediaStoreLibraryScan { emptyList() }

        assertEquals(emptyList(), scan.tracks)
        assertTrue(scan.complete)
        assertTrue(scan.answered)
    }

    @Test
    fun anotherUsersStorageIsTheDevicesOwnStorageNotAFolderNamedAfterItsNumber() {
        // A second user, a work profile or a "second space" on Android 9 and below: /storage/emulated/<user>.
        assertEquals("Music/Album", mediaStoreFolderPath("/storage/emulated/10/Music/Album/song.mp3", relativePath = false))
        assertEquals("Music", mediaStoreFolderPath("/storage/emulated/999/Music/song.mp3", relativePath = false))
        // At that storage's root the file is in no folder, as for user 0.
        assertNull(mediaStoreFolderPath("/storage/emulated/10/song.mp3", relativePath = false))
        assertNull(mediaStoreFolderPath("/storage/emulated/0/song.mp3", relativePath = false))
        // A folder that only looks like one stays a folder.
        assertEquals("emulated", mediaStoreFolderPath("/storage/1234-ABCD/emulated/song.mp3", relativePath = false))
    }
}
