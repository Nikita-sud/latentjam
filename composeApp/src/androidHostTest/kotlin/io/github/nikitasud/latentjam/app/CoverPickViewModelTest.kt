/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.lifecycle.SavedStateHandle
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import kotlinx.coroutines.withTimeout
import kotlin.test.AfterTest
import kotlin.test.BeforeTest
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

@OptIn(ExperimentalCoroutinesApi::class)
internal class CoverPickViewModelTest {
    private val deleted = CopyOnWriteArrayList<String>()
    private val leftovers = TestScope(UnconfinedTestDispatcher())

    @BeforeTest
    fun setUp() = Dispatchers.setMain(UnconfinedTestDispatcher())

    @AfterTest
    fun tearDown() = Dispatchers.resetMain()

    private fun model(handle: SavedStateHandle = SavedStateHandle(), import: (String) -> String? = { "cover-of-$it" }) =
        CoverPickViewModel(handle, import, isReference = { it.startsWith("cover-of-") }, delete = { deleted += it }, leftovers = leftovers)

    private fun CoverPickViewModel.awaitResult(): CoverPickOutcome = runBlocking {
        withTimeout(5_000) { completed.first { it != null }!! }
    }

    private fun awaitDeleted(reference: String) = runBlocking {
        withTimeout(5_000) { while (reference !in deleted) kotlinx.coroutines.delay(5) }
    }

    @Test
    fun aPickIsForTheEditorThatAskedAndWaitsForNoOther() {
        // The editor of track A asks, is closed while the image decodes, and the editor of other tracks opens.
        val picks = model()
        assertTrue(picks.begin("editor of A"))
        picks.picked("photo-1")
        assertEquals(CoverPickOutcome.Picked("cover-of-photo-1"), picks.awaitResult())
        assertEquals("editor of A", picks.asker)
        // Its own pick is still the one at hand: a second tap begins nothing.
        assertFalse(picks.begin("editor of A"))
        // The next editor asks for a cover of its own: what was left is dropped, with its file.
        assertTrue(picks.begin("editor of B"))
        assertNull(picks.completed.value)
        assertEquals("editor of B", picks.asker)
        awaitDeleted("cover-of-photo-1")
        picks.picked("photo-2")
        assertEquals(CoverPickOutcome.Picked("cover-of-photo-2"), picks.awaitResult())
        assertEquals("editor of B", picks.asker)
        picks.acknowledge()
        assertNull(picks.asker)
        assertEquals(listOf("cover-of-photo-1"), deleted.toList())
    }

    @Test
    fun aDecodeThatEndsAfterItsPickWasDroppedPublishesNothing() {
        val slow = CompletableDeferred<Unit>()
        val picks = model(import = { uri -> if (uri == "slow") runBlocking { slow.await() }; "cover-of-$uri" })
        assertTrue(picks.begin("editor of A"))
        picks.picked("slow")
        assertTrue(picks.begin("editor of B"))
        slow.complete(Unit)
        awaitDeleted("cover-of-slow")
        assertNull(picks.completed.value)
        assertEquals("editor of B", picks.asker)
        picks.picked("photo-2")
        assertEquals(CoverPickOutcome.Picked("cover-of-photo-2"), picks.awaitResult())
    }

    @Test
    fun aProcessThatDiedUnderThePickerDoesNotLockThePickerForGood() {
        // The bulk editor asked, the system killed the app behind the photo picker, and that editor is not
        // restored. "Replace cover" then did nothing in any editor until the task was swiped away.
        val handle = SavedStateHandle()
        assertTrue(model(handle).begin("the editor that is gone"))
        val restored = model(handle)
        assertEquals("the editor that is gone", restored.asker)
        assertNull(restored.completed.value)
        assertTrue(restored.begin("another editor"))
        restored.picked("photo-3")
        assertEquals(CoverPickOutcome.Picked("cover-of-photo-3"), restored.awaitResult())
        // And an editor that IS restored still gets the pick it was waiting for.
        val other = SavedStateHandle()
        assertTrue(model(other).begin("a restored editor"))
        val again = model(other)
        again.picked("photo-4")
        assertEquals(CoverPickOutcome.Picked("cover-of-photo-4"), again.awaitResult())
        assertEquals("a restored editor", again.asker)
    }
}
