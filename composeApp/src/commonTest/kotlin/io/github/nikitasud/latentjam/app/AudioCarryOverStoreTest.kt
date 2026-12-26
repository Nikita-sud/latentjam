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
        store().add(listOf(SavedAudio(a), SavedAudio(b)))
        assertEquals(setOf(a, b), store().pending().toSet())
    }

    @Test
    fun aSettledCarryOverIsDroppedAndAnUnsettledOneAfterThreeSyncs() = runTest {
        val store = store()
        store.add(listOf(SavedAudio(a), SavedAudio(b)))
        store.settle(listOf(a, b), AudioCarryOverResult(applied = setOf(a.trackId), settled = setOf(a.trackId)), all) { true }
        assertEquals(listOf(b), store.pending())
        repeat(2) { store.settle(listOf(b), AudioCarryOverResult(emptySet(), emptySet()), all) { true } }
        assertEquals(emptyList(), store.pending())
    }

    @Test
    fun aNewerSaveOfTheSameTrackReplacesItsCarryOver() = runTest {
        val store = store()
        store.add(listOf(SavedAudio(a)))
        val newer = a.copy(oldRevision = "rev|2", newLength = 11)
        store.add(listOf(SavedAudio(newer)))
        // The sync offered the old one; settling it must not drop the newer save's carry-over.
        store.settle(listOf(a), AudioCarryOverResult(emptySet(), setOf(a.trackId)), all) { true }
        assertEquals(listOf(newer), store.pending())
    }

    @Test
    fun aSongOutOfSightKeepsItsCarryOverUntilItIsGoneFromTheDevice() = runTest {
        val store = store()
        val nothing = AudioCarryOverResult(emptySet(), emptySet())
        store.add(listOf(SavedAudio(a), SavedAudio(b)))
        repeat(5) { store.settle(listOf(a, b), nothing, listed = emptySet()) { it == b.trackId } }
        assertEquals(listOf(a), store.pending())
        // Shown again: from now on it waits for its rescan as any other.
        repeat(2) { store.settle(listOf(a), nothing, listed = all) { true } }
        assertEquals(listOf(a), store.pending())
        store.settle(listOf(a), nothing, listed = all) { true }
        assertEquals(emptyList(), store.pending())
    }

    @Test
    fun aSecondSaveNoSyncCameBeforeGoesOnFromTheFirst() = runTest {
        val store = store()
        store.add(listOf(SavedAudio(a, startLength = 5)))
        val second = SavedAudio(AudioCarryOver(a.trackId, "rev|2", 30), startLength = a.newLength)
        val both = AudioCarryOver(a.trackId, "rev|2", 30, earlier = listOf(a.oldRevision))
        store.add(listOf(second))
        assertEquals(listOf(both), store.pending())
        // Named again as it is delivered: nothing new.
        store.add(listOf(second))
        assertEquals(listOf(both), store.pending())
        assertEquals(listOf(both), store().pending())
        // Asked for before the library had read what the second wrote.
        store.add(listOf(SavedAudio(AudioCarryOver(a.trackId, "rev|2", 35), startLength = a.newLength)))
        assertEquals(listOf(both.copy(newLength = 35)), store.pending())
        // A file that was something else by then: only what the save itself knows.
        val third = AudioCarryOver(a.trackId, "rev|3", 40)
        store.add(listOf(SavedAudio(third, startLength = 31)))
        assertEquals(listOf(third), store.pending())
    }
}
