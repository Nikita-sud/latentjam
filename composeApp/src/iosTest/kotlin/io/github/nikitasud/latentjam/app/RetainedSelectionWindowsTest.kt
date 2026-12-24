/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.compose.runtime.AbstractApplier
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composition
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.saveable.LocalSaveableStateRegistry
import androidx.compose.runtime.saveable.SaveableStateRegistry
import androidx.compose.runtime.snapshots.Snapshot
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest

/**
 * [rememberRetainedSelection] in real compositions, one for each window of the app. Common code, run here only: on the
 * Android host a composition calls android.os.Trace, which is not there.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class RetainedSelectionWindowsTest {

    private val songs = listOf("a", "b")

    @Test fun `a second window leaves the selection of the first alone`() = runTest(UnconfinedTestDispatcher()) {
        val first = Window(this)
        first.select(songs)

        val second = Window(this)
        assertEquals(songs, first.selection)
        assertEquals(emptyList(), second.selection)

        second.select(listOf("c"))
        assertEquals(songs, first.selection)
        second.close()
        assertEquals(songs, first.selection)
        first.close()
    }

    @Test fun `a recreated window takes back its own selection and not that of another`() = runTest(UnconfinedTestDispatcher()) {
        val first = Window(this)
        val second = Window(this)
        first.select(songs)
        second.select(listOf("c"))
        val saved = first.save()
        first.close(forGood = false)

        val again = Window(this, saved)
        assertEquals(songs, again.selection)
        assertFalse(again.lost)
        assertEquals(listOf("c"), second.selection)
    }

    @Test fun `saved state never carries the selection itself`() = runTest(UnconfinedTestDispatcher()) {
        val window = Window(this)
        window.select(List(30_000) { "song $it" })
        assertTrue(window.save().toString().length < 200)
    }

    @Test fun `after a restarted process the selection is lost`() = runTest(UnconfinedTestDispatcher()) {
        val window = Window(this)
        window.select(songs)
        val again = Window(this, window.save(), RetainedSelectionStore())
        assertTrue(again.lost)
        assertEquals(emptyList(), again.selection)
    }

    @Test fun `nothing stays once a window is gone for good`() = runTest(UnconfinedTestDispatcher()) {
        val window = Window(this)
        window.select(songs)
        window.close()
        assertEquals(0, store.size)
    }

    @Test fun `windows that never come back leave only the newest selections`() = runTest(UnconfinedTestDispatcher()) {
        val open = Window(this)
        open.select(songs)
        val saved = List(6) { n ->
            val window = Window(this)
            window.select(listOf("$n"))
            window.save().also { window.close(forGood = false) }
        }
        // One that held nothing takes no place.
        Window(this).close(forGood = false)
        assertEquals(1 + 4, store.size)
        assertEquals(songs, open.selection)
        assertTrue(Window(this, saved.first()).lost)
        assertEquals(listOf("5"), Window(this, saved.last()).selection)
    }

    private val store = RetainedSelectionStore()

    private inner class Window(
        scope: TestScope,
        saved: Map<String, List<Any?>>? = null,
        store: RetainedSelectionStore = this@RetainedSelectionWindowsTest.store,
    ) {
        private val clock = BroadcastFrameClock()
        private val recomposer = Recomposer(scope.backgroundScope.coroutineContext + clock)
        private val registry = SaveableStateRegistry(saved) { true }
        private val composition = Composition(NoNodes(), recomposer)
        private lateinit var state: MutableState<List<String>>
        private var gone = false
        var lost = false
            private set
        val selection: List<String> get() = state.value

        init {
            scope.backgroundScope.launch(clock, CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
            composition.setContent {
                CompositionLocalProvider(LocalSaveableStateRegistry provides registry) {
                    state = rememberRetainedSelection(emptyList(), store, { gone }) { lost = true }
                }
            }
            frame()
        }

        fun select(ids: List<String>) {
            state.value = ids
            frame()
        }

        fun save(): Map<String, List<Any?>> = registry.performSave()

        /** Not [forGood]: destroyed by the system, to be recreated from its saved state if at all. */
        fun close(forGood: Boolean = true) {
            gone = forGood
            composition.dispose()
        }

        private fun frame() {
            Snapshot.sendApplyNotifications()
            clock.sendFrame(0L)
        }
    }

    private class NoNodes : AbstractApplier<Unit>(Unit) {
        override fun insertTopDown(index: Int, instance: Unit) = Unit
        override fun insertBottomUp(index: Int, instance: Unit) = Unit
        override fun remove(index: Int, count: Int) = Unit
        override fun move(from: Int, to: Int, count: Int) = Unit
        override fun onClear() = Unit
    }
}
