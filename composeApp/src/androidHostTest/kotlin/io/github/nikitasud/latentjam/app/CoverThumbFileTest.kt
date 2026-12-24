/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import java.io.File
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class CoverThumbFileTest {

    @Test
    fun aWideCoverKeepsItsShortSideAtTheSizeTheSquareIsCutFrom() {
        // 16:9, decoded for a 128 px square: cut from 72 px of height it was enlarged back to 128.
        assertNull(coverThumbSize(227, 128, 128))
        assertEquals(227 to 128, coverThumbSize(455, 256, 128))
    }

    @Test
    fun aSquareOrTallCoverIsScaledToItsWidthAndASmallOneIsLeftAlone() {
        assertEquals(100 to 100, coverThumbSize(256, 256, 100))
        assertEquals(100 to 177, coverThumbSize(256, 455, 100))
        assertNull(coverThumbSize(90, 90, 100))
        assertNull(coverThumbSize(90, 300, 100))
        assertNull(coverThumbSize(300, 90, 100))
        assertNull(coverThumbSize(300, 300, 0))
    }

    @Test
    fun twoWritersOfOneCoverNeverMixTheirBytes() {
        val directory = Files.createTempDirectory("cover-thumbs").toFile()
        try {
            val file = File(directory, "cover-256.jpg")
            val first = ByteArray(4_000) { 1 }
            val second = ByteArray(4_000) { 2 }
            val stored = writeCoverThumb(file) { out ->
                out.write(first, 0, 2_000)
                // The mini player asks for the cover a list row is just storing.
                assertTrue(writeCoverThumb(file) { it.write(second); true })
                out.write(first, 2_000, 2_000)
                // What is in place while the slower writer is at work is the other's whole picture.
                assertContentEquals(second, file.readBytes())
                true
            }
            assertTrue(stored)
            assertContentEquals(first, file.readBytes())
            assertEquals(listOf("cover-256.jpg"), directory.list()!!.toList())
        } finally {
            directory.deleteRecursively()
        }
    }

    @Test
    fun aHalfWrittenFileOfADeadProcessIsSweptAndOneUnderWayIsNot() {
        val directory = Files.createTempDirectory("cover-thumbs").toFile()
        val now = System.currentTimeMillis()
        try {
            File(directory, "dead-256.jpg.1.part").also { it.writeBytes(ByteArray(10)); it.setLastModified(now - 2 * 60 * 60 * 1000L) }
            File(directory, "live-256.jpg.2.part").also { it.writeBytes(ByteArray(10)); it.setLastModified(now - 1_000) }

            pruneCoverThumbs(directory, now, maxBytes = 1_000_000, markerTtlMs = 24L * 60 * 60 * 1000)

            assertEquals(listOf("live-256.jpg.2.part"), directory.list()!!.toList())
        } finally {
            directory.deleteRecursively()
        }
    }
}
