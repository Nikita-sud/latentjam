/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.library.LibraryScan
import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** A reboot drops queued work (no RECEIVE_BOOT_COMPLETED); the next process start must enqueue the rebuild again. */
class MapRebuildResumeTest {
    private suspend fun resume(layout: Pair<Int, Boolean>?, identityPending: Int, enabled: Boolean = true): Int {
        var scheduled = 0
        MapRebuild.resumePending(
            nowMs = 1_000L,
            enabled = enabled,
            readLayout = { layout },
            readIdentityPending = { identityPending },
            schedule = { scheduled++ },
        )
        return scheduled
    }

    @Test fun `a refreshed map owed a rebuild is enqueued again at start`() = runTest {
        assertEquals(1, resume(layout = 120 to false, identityPending = 0))
    }

    @Test fun `a song whose save stopped half-way is left out as on the screens`() {
        val songs = listOf("1", "2", "3").map { TrackDescriptor(id = TrackId(it), title = it) }
        val scan = LibraryScan(songs, complete = true, notShown = setOf(TrackId("hidden")))
        assertEquals(songs to setOf(TrackId("hidden")), MapRebuild.inputsOf(scan, emptySet()))
        assertEquals(
            listOf(songs[0], songs[2]) to setOf(TrackId("hidden"), TrackId("2")),
            MapRebuild.inputsOf(scan, setOf(TrackId("2"))),
        )
    }

    @Test fun `a stale map is enqueued again and keeps its marker`() = runTest {
        assertEquals(1, resume(layout = 0 to true, identityPending = 0))
        assertTrue(MapRebuild.stale.value)
        MapRebuild.builtInPage()
    }

    @Test fun `regions alone with pending tracks are enqueued again`() = runTest {
        assertEquals(1, resume(layout = null, identityPending = 7))
    }

    @Test fun `nothing owed or the flag off enqueues nothing`() = runTest {
        assertEquals(0, resume(layout = 0 to false, identityPending = 0))
        assertEquals(0, resume(layout = null, identityPending = 0))
        assertEquals(0, resume(layout = 120 to true, identityPending = 3, enabled = false))
    }

    @Test fun `an unreadable state is treated as nothing owed`() = runTest {
        var scheduled = 0
        val asked = MapRebuild.resumePending(
            nowMs = 1_000L,
            enabled = true,
            readLayout = { error("corrupt") },
            readIdentityPending = { error("corrupt") },
            schedule = { scheduled++ },
        )
        assertFalse(asked)
        assertEquals(0, scheduled)
    }

    @Test fun `the first request time is kept across processes and a future one restarts the day`() = runTest {
        MapRebuild.builtInPage()
        var stored = 1_000L
        var writes = 0
        // A request from an earlier process: adopted, not overwritten.
        MapRebuild.requested(stale = false, nowMs = 90_000_000L, schedule = {}, persisted = { stored }, persist = { stored = it; writes++ })
        assertEquals(1_000L, stored)
        assertEquals(0, writes)
        MapRebuild.builtInPage()
        // A stored time after now is a changed clock: today's request starts the day.
        stored = 5_000_000_000_000L
        MapRebuild.requested(stale = false, nowMs = 90_000_000L, schedule = {}, persisted = { stored }, persist = { stored = it; writes++ })
        assertEquals(90_000_000L, stored)
        assertEquals(1, writes)
        MapRebuild.builtInPage()
    }
}
