/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import java.io.File
import kotlin.io.path.createTempDirectory
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNull

class TagDraftDirectoryTest {
    @Test
    fun aDraftIsReplacedReadDeletedAndPrunedWhenOld() {
        val root = createTempDirectory("drafts").toFile()
        try {
            val directory = File(root, "tag-drafts")
            val files = TagDraftDirectory(directory)
            files.prune(0)
            assertNull(files.read("a"))
            files.write("a", byteArrayOf(1, 2))
            files.write("a", byteArrayOf(3))
            files.write("b", byteArrayOf(4))
            assertContentEquals(byteArrayOf(3), files.read("a"))
            assertEquals(setOf("a", "b"), directory.list()?.toSet())
            File(directory, "a").setLastModified(1_000)
            files.prune(2_000)
            assertNull(files.read("a"))
            files.delete("b")
            assertEquals(0, directory.list()?.size)
        } finally {
            root.deleteRecursively()
        }
    }
}
