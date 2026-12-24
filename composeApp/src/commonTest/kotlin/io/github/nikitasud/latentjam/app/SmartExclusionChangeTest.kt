/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.history.SmartExclusionStore
import io.github.nikitasud.latentjam.history.SmartExclusions
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import kotlinx.coroutines.test.runTest

class SmartExclusionChangeTest {
    private class MemoryStore : SmartExclusionStore {
        private var lines: List<String> = emptyList()
        override suspend fun read(): List<String> = lines
        override suspend fun write(lines: List<String>) {
            this.lines = lines
        }
    }

    /** The song was put back in Settings while the Undo bar still stood: the Undo changes nothing. */
    @Test
    fun anUndoOfWhatWasAlreadyPutBackIsNoChange() = runTest {
        val exclusions = SmartExclusions(MemoryStore())
        val song = TrackId("a")
        assertTrue(exclusions.changedBy { exclusions.excludeTrack(song) })
        assertTrue(exclusions.changedBy { exclusions.includeTrack(song) })
        assertFalse(exclusions.changedBy { exclusions.includeTrack(song) })
    }
}
