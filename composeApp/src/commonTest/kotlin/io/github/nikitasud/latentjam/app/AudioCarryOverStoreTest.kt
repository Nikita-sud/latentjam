/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.AudioCarryOver
import io.github.nikitasud.latentjam.smart.AudioCarryOverResult
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals

internal class AudioCarryOverStoreTest {

    private var payload: String? = null
    private fun store() = AudioCarryOverStore({ payload }, { payload = it })

    private val a = AudioCarryOver(TrackId("a|\n1"), "rev|1", 10)
    private val b = AudioCarryOver(TrackId("b"), null, 20)
    private val all = setOf(a.trackId, b.trackId)

    @Test
    fun carryOversSurviveARestart() = runTest {
        store().add(listOf(a, b))
        assertEquals(setOf(a, b), store().pending().toSet())
    }

    @Test
    fun aSettledCarryOverIsDroppedAndAnUnsettledOneAfterThreeSyncs() = runTest {
        val store = store()
        store.add(listOf(a, b))
        store.settle(listOf(a, b), AudioCarryOverResult(applied = setOf(a.trackId), settled = setOf(a.trackId)), all) { true }
        assertEquals(listOf(b), store.pending())
        repeat(2) { store.settle(listOf(b), AudioCarryOverResult(emptySet(), emptySet()), all) { true } }
        assertEquals(emptyList(), store.pending())
    }

    @Test
    fun aNewerSaveOfTheSameTrackReplacesItsCarryOver() = runTest {
        val store = store()
        store.add(listOf(a))
        val newer = a.copy(oldRevision = "rev|2", newLength = 11)
        store.add(listOf(newer))
        // The sync offered the old one; settling it must not drop the newer save's carry-over.
        store.settle(listOf(a), AudioCarryOverResult(emptySet(), setOf(a.trackId)), all) { true }
        assertEquals(listOf(newer), store.pending())
    }

    @Test
    fun aSongOutOfSightKeepsItsCarryOverUntilItIsGoneFromTheDevice() = runTest {
        val store = store()
        val nothing = AudioCarryOverResult(emptySet(), emptySet())
        store.add(listOf(a, b))
        repeat(5) { store.settle(listOf(a, b), nothing, listed = emptySet()) { it == b.trackId } }
        assertEquals(listOf(a), store.pending())
        // Shown again: from now on it waits for its rescan as any other.
        repeat(2) { store.settle(listOf(a), nothing, listed = all) { true } }
        assertEquals(listOf(a), store.pending())
        store.settle(listOf(a), nothing, listed = all) { true }
        assertEquals(emptyList(), store.pending())
    }
}
