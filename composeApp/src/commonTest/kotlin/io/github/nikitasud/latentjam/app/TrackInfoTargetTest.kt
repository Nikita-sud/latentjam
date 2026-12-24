/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

class TrackInfoTargetTest {
    private val shown = TrackDescriptor(id = TrackId("shown"), title = "New title")
    private val raised = TrackDescriptor(id = TrackId("song"), title = "Song")
    private val hidden = AutomaticIndexingRequest(listOf(shown), true, notShown = setOf(raised.id))
    private val deleted = AutomaticIndexingRequest(listOf(shown), true)
    private val byId = mapOf(shown.id to shown)

    private fun target(
        id: String?,
        request: AutomaticIndexingRequest?,
        raisedOn: TrackDescriptor? = null,
        queue: List<TrackDescriptor> = emptyList(),
    ) = trackInfoTarget(id, byId, raisedOn, request) { queue }

    @Test
    fun aListedSongIsShownAsTheLibraryHasIt() {
        assertEquals(shown, target("shown", hidden, raisedOn = shown.copy(title = "Old title")))
        assertNull(target(null, hidden, raisedOn = raised))
    }

    @Test
    fun aHiddenSongIsShownAsItWasInTheQueue() {
        assertEquals(raised, target("song", hidden, raisedOn = raised))
        // Recreated: only the id was saved.
        assertEquals(raised, target("song", hidden, queue = listOf(shown, raised)))
        // Raised on another song before.
        assertNull(target("song", hidden, raisedOn = shown))
        assertFalse(trackInfoTargetGone("song", raised, hidden))
    }

    @Test
    fun aSongFoundNowhereIsGivenUpAndDoesNotOpenLater() {
        assertNull(target("song", deleted, raisedOn = raised))
        assertTrue(trackInfoTargetGone("song", null, deleted))
        assertTrue(trackInfoTargetGone("song", null, hidden))
        assertFalse(trackInfoTargetGone(null, null, deleted))
    }

    @Test
    fun aRestoredEditorWaitsForTheLibrary() {
        // Nothing read yet, a scan that cannot vouch for itself, and a scan whose list is not on the screens yet.
        assertFalse(trackInfoTargetGone("song", null, null))
        assertFalse(trackInfoTargetGone("song", null, deleted.copy(librarySnapshotAuthoritative = false)))
        assertFalse(trackInfoTargetGone("song", null, deleted.copy(tracks = listOf(shown, raised))))
    }
}
