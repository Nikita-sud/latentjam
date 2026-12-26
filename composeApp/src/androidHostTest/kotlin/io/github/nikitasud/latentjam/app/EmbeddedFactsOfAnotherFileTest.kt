/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import java.io.File
import java.io.RandomAccessFile
import kotlin.test.Test
import kotlin.test.assertNotNull
import kotlin.test.assertNull

internal class EmbeddedFactsOfAnotherFileTest {
    @Test
    fun nothingIsTakenFromAFileOfAnotherSizeThanTheRowNames() {
        val genre = byteArrayOf(0) + "Jazz".encodeToByteArray()
        val frame = "TCON".encodeToByteArray() + byteArrayOf(0, 0, 0, genre.size.toByte(), 0, 0) + genre
        val file = File.createTempFile("facts", ".mp3")
        try {
            file.writeBytes(
                "ID3".encodeToByteArray() + byteArrayOf(3, 0, 0, 0, 0, 0, frame.size.toByte()) + frame +
                    byteArrayOf(0xFF.toByte(), 0xFB.toByte(), 0x90.toByte(), 0x64) + ByteArray(500),
            )
            fun facts(size: Long) = RandomAccessFile(file, "r").use {
                embeddedFactsOf(
                    TrackDescriptor(TrackId("1"), "Song", sourceRevision = "android-mediastore-v1:$size:1700000000:-"),
                    it.channel,
                )
            }
            assertNotNull(facts(file.length()))
            assertNull(facts(file.length() + 1))
        } finally {
            file.delete()
        }
    }
}
