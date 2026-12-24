/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.playback

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

internal class PlayRequestsTest {
    private val requests = PlayRequests()

    @Test
    fun aRestoreDoesNotTakeThePlaceOfATapStillBeingPrepared() {
        val tap = requests.start()
        assertNull(requests.restore())
        assertTrue(requests.isLatest(tap), "the song tapped still plays")
    }

    @Test
    fun aTapDuringARestoreWins() {
        val restore = assertNotNull(requests.restore())
        val tap = requests.start()
        assertFalse(requests.isLatest(restore))
        assertTrue(requests.isLatest(tap))
    }

    @Test
    fun theLatestOfTwoTapsWinsAndBothHoldTheRestoreBack() {
        val first = requests.start()
        val second = requests.start()
        assertFalse(requests.isLatest(first))
        requests.startEnded()
        assertNull(requests.restore())
        assertTrue(requests.isLatest(second))
        requests.startEnded()
        assertNotNull(requests.restore(), "a later restore, such as a held queue being settled, may run")
    }
}
