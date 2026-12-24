/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

class CoverThumbFileTest {

    @Test
    fun aWideCoverKeepsItsShortSideAtTheSizeTheSquareIsCutFrom() {
        // 16:9, decoded for a 128 px square: cut from 72 px of height it was enlarged back to 128.
        assertNull(coverThumbSize(227, 128, 128))
        assertEquals(227 to 128, coverThumbSize(455, 256, 128))
    }

    @Test
    fun aSquareOrTallCoverIsScaledToItsWidthAndASmallOneIsLeftAlone() {
        assertEquals(100 to 100, coverThumbSize(256, 256, 100))
        assertEquals(100 to 177, coverThumbSize(256, 455, 100))
        assertNull(coverThumbSize(90, 90, 100))
        assertNull(coverThumbSize(90, 300, 100))
        assertNull(coverThumbSize(300, 90, 100))
        assertNull(coverThumbSize(300, 300, 0))
    }
}
