/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertSame

class SearchQueryLimitTest {
    @Test
    fun aPastedBookIsCutAndAnOrdinaryQueryIsNotTouched() {
        val query = TextFieldValue("bohemian", TextRange(3))
        assertSame(query, query.withinSearchLimit())
        val cut = TextFieldValue("a".repeat(300_000), TextRange(300_000)).withinSearchLimit()
        assertEquals(MAX_SEARCH_QUERY, cut.text.length)
        assertEquals(TextRange(MAX_SEARCH_QUERY), cut.selection)
    }
}
