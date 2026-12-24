/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.mutableStateOf
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertSame

class RetainedSelectionTest {

    @Test fun `a new screen starts without the selection an older screen left behind`() {
        assertEquals(RetainedStart.CLEAR, retainedSelectionAtStart(heldWhenSaved = false, holdsNow = true))
        assertEquals(RetainedStart.CLEAR, retainedSelectionAtStart(heldWhenSaved = false, holdsNow = false))
    }

    @Test fun `a recreated screen takes its selection back while the process lives`() {
        assertEquals(RetainedStart.KEEP, retainedSelectionAtStart(heldWhenSaved = true, holdsNow = true))
    }

    @Test fun `after a restarted process the selection is lost and its dialog is dropped`() {
        assertEquals(RetainedStart.LOST, retainedSelectionAtStart(heldWhenSaved = true, holdsNow = false))
    }

    @Test fun `each window has its own selection until it is gone for good`() {
        val store = RetainedSelectionStore()
        val first = mutableStateOf(listOf("a", "b"))
        store.enter("first", first)
        store.enter("second", mutableStateOf(emptyList<String>()))
        store.leave("second", keep = false)
        assertSame<Any?>(first, store["first"])
        store.leave("first", keep = true)
        assertSame<Any?>(first, store["first"])
        store.enter("first", first)
        store.leave("first", keep = false)
        assertEquals(0, store.size)
    }

    @Test fun `of the windows that may come back only the newest keep a selection`() {
        val store = RetainedSelectionStore(keptWithoutWindow = 2)
        for (key in listOf("open", "1", "2", "3")) store.enter(key, mutableStateOf(listOf(key)))
        for (key in listOf("1", "2", "3")) store.leave(key, keep = true)
        assertNull(store["1"])
        assertNotNull(store["2"])
        assertNotNull(store["3"])
        assertNotNull(store["open"])
    }
}
