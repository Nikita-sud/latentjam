/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import java.io.File
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertEquals

/** The Android stores read with [File.readLines]; the iOS stores with [storedLines]. Both read a file alike. */
internal class StoredLinesParityTest {
    @Test
    fun androidAndIosReadTheSameRecordsFromOneFile() {
        val file = Files.createTempFile("stored-lines", ".txt").toFile()
        try {
            for (text in listOf("a\nb\n", "a\nb", "a\n\nb\n", "a\r\nb\r\n", "T:7431\r\nA:41\r\n", "a\r\n\r\nb")) {
                file.writeText(text)
                assertEquals(file.readLines(), storedLines(text), text)
            }
        } finally {
            file.delete()
        }
    }
}
