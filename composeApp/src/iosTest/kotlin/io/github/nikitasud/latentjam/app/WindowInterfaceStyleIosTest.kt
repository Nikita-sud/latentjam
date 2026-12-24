/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import platform.UIKit.UIUserInterfaceStyle

class WindowInterfaceStyleIosTest {
    @Test
    fun aWindowThatFollowsTheSystemHasNoLookOfItsOwn() {
        for (dark in listOf(true, false)) {
            assertEquals(
                UIUserInterfaceStyle.UIUserInterfaceStyleUnspecified,
                windowInterfaceStyle(darkTheme = dark, followsSystem = true),
            )
        }
    }

    @Test
    fun aChosenLookIsTheWindows() {
        assertEquals(UIUserInterfaceStyle.UIUserInterfaceStyleDark, windowInterfaceStyle(true, followsSystem = false))
        assertEquals(UIUserInterfaceStyle.UIUserInterfaceStyleLight, windowInterfaceStyle(false, followsSystem = false))
    }
}
