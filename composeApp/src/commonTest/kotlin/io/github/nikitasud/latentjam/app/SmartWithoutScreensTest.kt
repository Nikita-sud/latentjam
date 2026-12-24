/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import kotlinx.coroutines.test.runTest
import kotlin.test.Test
import kotlin.test.assertEquals

class SmartWithoutScreensTest {
    @Test
    fun playbackIsToldTheChosenQueueLengthWithTheLibrary() = runTest {
        // Started from a headset or a car, SMART kept 20 songs ahead whatever was chosen, until the app was opened.
        val eligible = listOf(TrackDescriptor(id = TrackId("a")))
        val longer = QueuePlayback(eligible)
        startSmartWithoutScreens(longer, queueLength = 40, eligible = eligible)
        assertEquals(listOf<Any>(eligible, 40), longer.smart, "the added rows are chosen from the whole library")
        val shorter = QueuePlayback(eligible)
        startSmartWithoutScreens(shorter, queueLength = 10, eligible = eligible)
        assertEquals(listOf<Any>(10, eligible), shorter.smart, "the library does not fill the queue past it")
    }

    @Test
    fun withoutALibraryToGiveTheChosenLengthIsStillTold() = runTest {
        // A 48 MB heap, or an index that cannot be read: SMART goes on with the list the queue came from.
        val player = QueuePlayback(listOf(TrackDescriptor(id = TrackId("a"))))
        startSmartWithoutScreens(player, queueLength = 40, eligible = null)
        assertEquals(listOf<Any>(40), player.smart)
    }
}
