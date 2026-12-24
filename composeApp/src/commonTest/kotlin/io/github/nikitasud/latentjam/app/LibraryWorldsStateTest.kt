/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.cluster.LibraryVectorSource
import io.github.nikitasud.latentjam.smart.cluster.LibraryWorld
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

class LibraryWorldsStateTest {
    private val track = TrackDescriptor(TrackId("a"))

    private fun discovered() = LibraryWorldsState().apply {
        worlds = listOf(LibraryWorld("Jazz", listOf(track)))
        worldLibraryIds = listOf(track.id)
        builtWorldsKey = LibraryWorldsKey(
            LibraryWorldDiscoveryKey(listOf(track.id), LibraryVectorSource.AUDIO, 1L, emptyList(), 0),
            emptyList(),
        )
    }

    @Test
    fun `forgotten worlds are discovered again though no analysis pass follows`() {
        val state = discovered().apply {
            metadataVectorsReady = true
            audioVectorsReady = true
        }
        val before = state.discoveryTrigger
        state.forgetWorlds()

        assertTrue(state.worlds.isEmpty())
        assertTrue(state.worldLibraryIds.isEmpty())
        assertNull(state.builtWorldsKey)
        // The vectors are as ready as they were, and an open page is told to look again.
        assertTrue(state.metadataVectorsReady)
        assertTrue(state.audioVectorsReady)
        assertNotEquals(before, state.discoveryTrigger)
        assertEquals(true to true, state.discoveryTrigger.let { (metadata, audio) -> metadata to audio })
    }

    @Test
    fun `forgetting the worlds claims no vectors an unfinished analysis has not made`() {
        val state = discovered().apply { metadataVectorsReady = true }
        state.forgetWorlds()
        assertEquals(true to false, state.discoveryTrigger.let { (metadata, audio) -> metadata to audio })
        val analysed = state.discoveryTrigger
        state.audioVectorsReady = true
        assertNotEquals(analysed, state.discoveryTrigger)
    }
}
