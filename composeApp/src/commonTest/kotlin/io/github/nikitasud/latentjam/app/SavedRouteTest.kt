/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertTrue

class SavedRouteTest {
    @Test
    fun aTagThatRunsOnForEverIsSavedShortAndStillTellsPagesApart() {
        val long = "genre:" + "a".repeat(300_000)
        assertTrue(savedRoute(long).length < 2 * MAX_NAME_INPUT)
        assertEquals(savedRoute(long), savedRoute("genre:" + "a".repeat(300_000)))
        assertNotEquals(savedRoute(long), savedRoute(long.dropLast(1) + "b"))
        assertEquals("genre:Jazz", savedRoute("genre:Jazz"))
    }
}
