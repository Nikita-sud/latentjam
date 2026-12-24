/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals

internal class OpenLinkTest {
    @Test
    fun aDeviceWithoutABrowserIsShownTheAddressInstead() {
        // What Compose's Android handler throws when no activity takes the link.
        val shown = ArrayList<String>()
        openLink("https://example.org", open = { throw IllegalArgumentException("Can't open $it.") }, showInstead = shown::add)
        assertEquals(listOf("https://example.org"), shown)
    }

    @Test
    fun anOpenedLinkSaysNothing() {
        val opened = ArrayList<String>()
        openLink("https://example.org", open = opened::add) { error("nothing to show") }
        assertEquals(listOf("https://example.org"), opened)
    }
}
