/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class SmartQueueEligibilityTest {

    private val a = track("a")
    private val b = track("b")
    private val c = track("c")

    @Test
    fun `explicitly empty eligible library never falls back to the unfiltered pool`() {
        assertEquals(
            emptyList(),
            smartCandidatePool(
                eligibleLibrary = emptyList(),
                fallbackPool = listOf(a, b),
                eligibleLibrarySupplied = true,
            ),
        )
        assertEquals(
            listOf(a, b),
            smartCandidatePool(
                eligibleLibrary = emptyList(),
                fallbackPool = listOf(a, b),
                eligibleLibrarySupplied = false,
            ),
        )
    }

    @Test
    fun `eligibility refresh keeps history and current track but prunes the future tail`() {
        assertEquals(
            listOf(a, b),
            retainEligibleSmartTail(
                queue = listOf(a, b, c),
                currentIndex = 1,
                eligibleIds = setOf(a.id),
            ),
        )
    }

    @Test
    fun `eligibility refresh leaves a row SMART did not put there`() {
        // b was queued by hand and c picked by SMART; neither is in SMART's library any more. Hiding a track from
        // SMART says what SMART may pick, not what the listener may play.
        assertEquals(
            listOf(a, b),
            retainEligibleSmartTail(
                queue = listOf(a, b, c),
                currentIndex = 0,
                eligibleIds = setOf(a.id),
                smartOwned = { it == c.id },
            ),
        )
    }

    @Test
    fun `a cued seed survives before the platform publishes its current index`() {
        assertEquals(
            listOf(a),
            retainEligibleSmartTail(
                queue = listOf(a, b),
                currentIndex = -1,
                eligibleIds = emptySet(),
            ),
        )
    }

    @Test
    fun `a removal made before SMART was switched on stays out of its top-ups`() {
        // Removed while the queue played in order; the controllers book it without asking the mode.
        val removedIds = mutableSetOf<TrackId>()
        recordSmartRemoval(removedIds, b.id)
        assertEquals(
            listOf(c),
            smartTopUpCandidates(
                universe = listOf(a, b, c),
                queuedIds = setOf(a.id),
                removedIds = removedIds,
            ),
        )
    }

    @Test
    fun `a removed track stays out of the top-up candidates even though the universe holds it`() {
        assertEquals(
            listOf(c),
            smartTopUpCandidates(
                universe = listOf(a, b, c),
                queuedIds = setOf(a.id),
                removedIds = setOf(b.id),
            ),
        )
    }

    @Test
    fun `repeated removals accumulate without duplicates and all of them stay out`() {
        val removedIds = mutableSetOf<TrackId>()
        recordSmartRemoval(removedIds, a.id)
        recordSmartRemoval(removedIds, b.id)
        recordSmartRemoval(removedIds, a.id)
        assertEquals(setOf(a.id, b.id), removedIds)

        assertEquals(
            listOf(c),
            smartTopUpCandidates(
                universe = listOf(a, b, c),
                queuedIds = emptySet(),
                removedIds = removedIds,
            ),
        )
    }

    @Test
    fun `an empty removal set only filters what is queued`() {
        assertEquals(
            listOf(b, c),
            smartTopUpCandidates(
                universe = listOf(a, b, c),
                queuedIds = setOf(a.id),
                removedIds = emptySet(),
            ),
        )
    }

    @Test
    fun `a temporary track is never a SMART candidate`() {
        val opened = track("${TEMPORARY_TRACK_ID_PREFIX}0123abcd")
        assertEquals(
            listOf(a, b),
            smartTopUpCandidates(
                universe = listOf(a, opened, b),
                queuedIds = emptySet(),
                removedIds = emptySet(),
            ),
        )
    }

    @Test
    fun `SMART plans onward from a library track but not from a temporary one`() {
        assertTrue(smartMayPlanFrom(a.id))
        assertFalse(smartMayPlanFrom(temporaryTrackId("0123abcd")))
    }

    @Test
    fun `only the temporary prefix marks a track as temporary`() {
        assertTrue(temporaryTrackId("ff").isTemporary)
        assertEquals("ext:ff", temporaryTrackId("ff").value)
        assertFalse(TrackId("12345").isTemporary)
        assertFalse(TrackId("text:1").isTemporary)
    }

    private fun track(id: String) = TrackDescriptor(TrackId(id), title = id.uppercase())
}
