/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

internal class LargeTextTest {
    @Test
    fun aNarrowWindowOrLargeTextPutsTheNoteUnderTheName() {
        assertFalse(notesGoUnderNames(360f, 1f))
        assertFalse(notesGoUnderNames(411f, 1f))
        assertFalse(notesGoUnderNames(800f, 2f))
        assertTrue(notesGoUnderNames(320f, 1f))
        assertTrue(notesGoUnderNames(360f, 1.15f))
        assertTrue(notesGoUnderNames(411f, 1.3f))
    }
}
