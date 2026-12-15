/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.history

import kotlin.test.Test
import kotlin.test.assertEquals

class StoredLinesTest {
    @Test
    fun linesTheAppWroteReadAsBefore() {
        assertEquals(listOf("a", "b"), storedLines("a\nb\n"))
        assertEquals(listOf("a", "", "b"), storedLines("a\n\nb"))
        assertEquals(emptyList(), storedLines(""))
    }

    @Test
    fun aFileWithWindowsLineEndsReadsTheSameRecords() {
        // Android's File.readLines drops the carriage return; the iOS stores read the same records.
        assertEquals(listOf("T:7431", "b"), storedLines("T:7431\r\nb\r\n"))
        assertEquals(listOf("a", "b"), storedLines("a\r\nb"))
    }
}
