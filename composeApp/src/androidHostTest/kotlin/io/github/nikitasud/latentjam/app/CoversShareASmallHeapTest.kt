/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class CoversShareASmallHeapTest {
    private val mb = 1024L * 1024

    @Test
    fun beforeAndroid8ASmallHeapHoldsTheCovers() {
        for (sdk in intArrayOf(23, 24, 25)) for (heap in longArrayOf(48, 64, 96)) assertTrue(coversShareASmallHeap(sdk, heap * mb))
    }

    @Test
    fun beforeAndroid8ALargeHeapHasTheRoom() {
        for (heap in longArrayOf(128, 192, 256, 512)) assertFalse(coversShareASmallHeap(25, heap * mb))
    }

    @Test
    fun fromAndroid8TheHeapDoesNotHoldThem() {
        for (sdk in intArrayOf(26, 30, 36)) for (heap in longArrayOf(48, 96, 256)) assertFalse(coversShareASmallHeap(sdk, heap * mb))
    }
}
