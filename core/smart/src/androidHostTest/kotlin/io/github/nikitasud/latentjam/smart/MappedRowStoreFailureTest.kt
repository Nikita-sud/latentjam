/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.smart

import java.io.File
import java.nio.file.Files
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFails

/**
 * The mapped stores when their new scratch file cannot be made. On the host nothing is mapped (the segments fall back to
 * the heap, as on a full disk), but the files and the order of operations are the real ones.
 */
class MappedRowStoreFailureTest {
    private val root = Files.createTempDirectory("rows").toFile()
    private val directory = File(root, "smart_rows")

    @AfterTest
    fun clean() {
        root.deleteRecursively()
    }

    private fun stores(): List<RowStore> = listOf(
        MappedRowStore(4, directory, "full"),
        MappedHalfRowStore(4, directory, "half"),
    )

    @Test
    fun aFailedCompactionChangesNothingAndLeavesNoFile() {
        for (store in stores()) {
            repeat(3) { store.append(FloatArray(4) { d -> (it * 4 + d).toFloat() }) }
            // A plain file where the directory was: no scratch file can be made there.
            directory.deleteRecursively()
            directory.writeText("")
            assertFails { store.compact(intArrayOf(2)) }
            assertEquals(3, store.rowCount)
            repeat(3) { assertContentEquals(FloatArray(4) { d -> (it * 4 + d).toFloat() }, store.row(it).toFloatArray()) }
            directory.delete()

            // Refused for a row it does not have.
            assertFails { store.compact(intArrayOf(0, 7)) }
            assertEquals(3, store.rowCount)

            store.compact(intArrayOf(2, 0))
            assertEquals(2, store.rowCount)
            assertContentEquals(floatArrayOf(8f, 9f, 10f, 11f), store.row(0).toFloatArray())
            assertContentEquals(floatArrayOf(0f, 1f, 2f, 3f), store.row(1).toFloatArray())
            assertEquals(2, store.append(FloatArray(4) { 5f }))
            assertEquals(emptyList(), directory.list().orEmpty().toList())
            store.seal()
        }
    }
}
