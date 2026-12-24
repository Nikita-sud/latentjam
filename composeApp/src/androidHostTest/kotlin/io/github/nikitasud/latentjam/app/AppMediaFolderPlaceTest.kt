/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import java.io.File
import java.io.IOException
import kotlin.io.path.createTempDirectory
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertTrue

/** The folder imported tracks go to before Android 10, where the app writes files itself. */
class AppMediaFolderPlaceTest {

    private val root: File = createTempDirectory("video-audio-place").toFile()
    private val folder = File(root, "LatentJam")
    private val indexed = ArrayList<File>()
    private val place = AppMediaFolderPlace(folder) { indexed += it }

    @AfterTest
    fun removeRoot() {
        root.deleteRecursively()
    }

    private fun names() = folder.list().orEmpty().sorted()

    private fun write(pending: PendingAudio, bytes: ByteArray) = pending.output().use { it.write(bytes) }

    @Test
    fun `a track is in the folder only once it is published`() {
        val pending = place.begin("Talk.m4a")
        write(pending, byteArrayOf(1, 2, 3))

        // Nothing a media scanner would take for audio yet.
        assertTrue(names().none { it.endsWith(".m4a") }, names().toString())
        assertEquals(emptyList(), indexed)

        pending.publish()

        assertEquals(listOf("Talk.m4a"), names())
        assertContentEquals(byteArrayOf(1, 2, 3), File(folder, "Talk.m4a").readBytes())
        assertEquals(listOf(File(folder, "Talk.m4a")), indexed)
    }

    @Test
    fun `a taken name gets a numbered one and the file that had it stays`() {
        folder.mkdirs()
        File(folder, "Talk.m4a").writeBytes(byteArrayOf(9))
        File(folder, "Talk (2).m4a").writeBytes(byteArrayOf(8))

        val pending = place.begin("Talk.m4a")
        write(pending, byteArrayOf(1))
        pending.publish()

        assertEquals(listOf("Talk (2).m4a", "Talk (3).m4a", "Talk.m4a"), names())
        assertContentEquals(byteArrayOf(9), File(folder, "Talk.m4a").readBytes())
        assertContentEquals(byteArrayOf(8), File(folder, "Talk (2).m4a").readBytes())
        assertContentEquals(byteArrayOf(1), File(folder, "Talk (3).m4a").readBytes())
        assertEquals(listOf(File(folder, "Talk (3).m4a")), indexed)
        // Where it went, not where it was meant to go.
        assertEquals(File(folder, "Talk (3).m4a").path, pending.publishedAt)
    }

    @Test
    fun `a name taken while the track was written is not written over`() {
        val pending = place.begin("Talk.m4a")
        write(pending, byteArrayOf(1))
        File(folder, "Talk.m4a").writeBytes(byteArrayOf(9))

        pending.publish()

        assertContentEquals(byteArrayOf(9), File(folder, "Talk.m4a").readBytes())
        assertContentEquals(byteArrayOf(1), File(folder, "Talk (2).m4a").readBytes())
    }

    @Test
    fun `a discarded track leaves the folder as it was`() {
        folder.mkdirs()
        File(folder, "Other.m4a").writeBytes(byteArrayOf(9))

        val pending = place.begin("Talk.m4a")
        write(pending, byteArrayOf(1, 2, 3))
        pending.discard()
        pending.discard()

        assertEquals(listOf("Other.m4a"), names())
        assertEquals(emptyList(), indexed)
    }

    @Test
    fun `an unfinished track of an import the app did not survive is removed by the next one`() {
        val first = place.begin("Talk.m4a")
        write(first, byteArrayOf(1, 2, 3))
        folder.mkdirs()
        File(folder, "Other.m4a").writeBytes(byteArrayOf(9))
        // The process ends here: neither publish nor discard. The next import comes a good while later.
        folder.listFiles()!!.single { it.name.endsWith(".partial") }.setLastModified(System.currentTimeMillis() - 3_600_000)

        val second = AppMediaFolderPlace(folder) { indexed += it }.begin("Walk.m4a")
        write(second, byteArrayOf(4))
        second.publish()

        assertEquals(listOf("Other.m4a", "Walk.m4a"), names())
    }

    @Test
    fun `an unfinished track another writer is still on is left to it`() {
        // A file being added to the library and a video's sound being imported may be written at the same time.
        val first = place.begin("Talk.m4a")
        write(first, byteArrayOf(1, 2, 3))

        val second = AppMediaFolderPlace(folder) { indexed += it }.begin("Walk.m4a")
        write(second, byteArrayOf(4))
        second.publish()
        first.publish()

        assertEquals(listOf("Talk.m4a", "Walk.m4a"), names())
    }

    @Test
    fun `a name as long as a file name may be is written under it`() {
        // 251 bytes of the 255 a name may have: the unfinished file must not need more than the track itself.
        val name = "x".repeat(247) + ".m4a"

        val pending = place.begin(name)
        write(pending, byteArrayOf(1, 2, 3))
        pending.publish()

        assertEquals(listOf(name), names())
    }

    @Test
    fun `a folder that cannot be made takes no track`() {
        val blocked = File(root, "a-file").apply { writeBytes(byteArrayOf(1)) }

        assertFailsWith<IOException> { AppMediaFolderPlace(File(blocked, "LatentJam")) {}.begin("Talk.m4a") }
        assertFailsWith<IOException> { AppMediaFolderPlace(null) {}.begin("Talk.m4a") }
    }
}
