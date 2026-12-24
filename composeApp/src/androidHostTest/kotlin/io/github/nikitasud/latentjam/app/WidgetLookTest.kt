/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals

class WidgetLookTest {
    @Test
    fun aNewLanguageAloneIsANewLook() {
        val german = WidgetLook(1f, 420, 1, "de-DE,en-US")
        assertEquals(german, WidgetLook(1f, 420, 1, "de-DE,en-US"))
        assertNotEquals(german, WidgetLook(1f, 420, 1, "tr-TR,en-US"))
        assertNotEquals(german, WidgetLook(1.3f, 420, 1, "de-DE,en-US"))
    }
}
