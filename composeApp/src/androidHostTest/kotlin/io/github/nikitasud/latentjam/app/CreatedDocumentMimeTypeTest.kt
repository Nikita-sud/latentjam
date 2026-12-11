/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals

class CreatedDocumentMimeTypeTest {
    private val m3u = "audio/x-mpegurl"
    private val backup = "application/vnd.latentjam.backup"

    private fun type(requested: String, name: String, byExtension: Map<String, String>, byMime: Map<String, String>) =
        createdDocumentMimeType(requested, name, byExtension::get, byMime::get)

    @Test
    fun aNameWhoseExtensionTheDeviceFilesElsewhereIsAskedForUnderThatType() {
        val byExtension = mapOf("m3u8" to "application/x-mpegurl", "m3u" to m3u)
        assertEquals("application/x-mpegurl", type(m3u, "Mix.m3u8", byExtension, mapOf(m3u to "m3u")))
    }

    @Test
    fun aNameTheDeviceFilesUnderTheRequestedTypeKeepsIt() {
        assertEquals(m3u, type(m3u, "Mix.M3U8", mapOf("m3u8" to m3u), mapOf(m3u to "m3u")))
    }

    @Test
    fun anExtensionTheDeviceDoesNotKnowIsAskedForAsPlainBytesWhenTheTypeWouldAddItsOwn() {
        // Android 7: it knows .m3u and nothing of .m3u8.
        assertEquals("application/octet-stream", type(m3u, "Mix.m3u8", mapOf("m3u" to m3u), mapOf(m3u to "m3u")))
    }

    @Test
    fun whereNeitherTheExtensionNorTheTypeIsKnownTheRequestedTypeStays() {
        assertEquals(backup, type(backup, "latentjam-backup-1.ljbackup", emptyMap(), emptyMap()))
    }

    @Test
    fun aNameWithNoExtensionKeepsTheRequestedType() {
        assertEquals(m3u, type(m3u, "Mix", emptyMap(), mapOf(m3u to "m3u")))
    }
}
