/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import io.github.nikitasud.latentjam.smart.TrackDescriptor
import io.github.nikitasud.latentjam.smart.TrackId
import io.github.nikitasud.latentjam.smart.associateById
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull

/** Songs selected in Search are taken in the order of the results, whatever tab lies behind it. */
internal class SearchSelectionOrderTest {
    private val tab = listOf("apple", "kiwi", "mango", "zebra").map { TrackDescriptor(id = TrackId(it), title = it) }
    private val library = tab.associateById()

    private fun ids(vararg ids: String) = ids.mapTo(LinkedHashSet()) { TrackId(it) }

    private fun shell(vararg results: String) = ShellSheets().apply { searchResultIds = results.map(::TrackId) }

    private fun ShellSheets.selection(selected: Set<TrackId>): List<String> = selectedInOrder(
        searchOrder(searching = true, selected = selected).orEmpty().mapNotNull(library::get),
        selected,
        rest = tab,
    ).map { it.id.value }

    @Test
    fun theSelectionFollowsTheResults() {
        val shell = shell("zebra", "mango", "apple")
        assertEquals(listOf("zebra", "mango", "apple"), shell.selection(ids("apple", "mango", "zebra")))
        assertEquals(listOf("zebra", "apple"), shell.selection(ids("apple", "zebra")))
    }

    @Test
    fun aRowOfAnEarlierQueryIsKeptAfterTheResults() {
        val shell = shell("zebra", "apple")
        assertEquals(listOf("zebra", "apple", "kiwi"), shell.selection(ids("kiwi", "apple", "zebra")))
    }

    @Test
    fun aSelectionMadeElsewhereDoesNotFollowOldResults() {
        val shell = shell("zebra", "mango", "apple")
        assertNull(shell.searchOrder(searching = false, selected = ids("apple", "zebra")))
        // Nothing selected: the shell does not follow the results while somebody types.
        assertNull(shell.searchOrder(searching = true, selected = emptySet()))
    }
}
