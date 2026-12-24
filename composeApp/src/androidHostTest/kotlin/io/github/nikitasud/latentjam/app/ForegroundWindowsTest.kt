/*
 * Copyright (c) 2026 LatentJam Project
 * SPDX-License-Identifier: Apache-2.0
 */
package io.github.nikitasud.latentjam.app

import androidx.lifecycle.Lifecycle.Event
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import kotlin.test.Test
import kotlin.test.assertEquals

/**
 * Two windows of the app (a file manager opens a playlist in its own task), in the order Android documents: the
 * window that comes up is started and resumed before the one it covers is stopped.
 */
class ForegroundWindowsTest {
    private val seen = mutableListOf<String>()

    private inner class Window(private val name: String) : LifecycleOwner {
        override val lifecycle = LifecycleRegistry.createUnsafe(this)

        fun on(vararg events: Event) = events.forEach(lifecycle::handleLifecycleEvent)

        fun opens() {
            on(Event.ON_CREATE, Event.ON_START, Event.ON_RESUME)
            lifecycle.addObserver(
                foregroundObserver(ForegroundReturns(), onLeave = { seen += "$name left" }, onReturn = { seen += "$name back" }),
            )
        }
    }

    @Test
    fun theAppLeavesWithItsLastWindowOnly() {
        val first = Window("first")
        val second = Window("second")
        first.opens()
        first.on(Event.ON_PAUSE, Event.ON_STOP)
        assertEquals(listOf("first left"), seen)
        second.opens()

        // Back to the first window through Recents.
        second.on(Event.ON_PAUSE)
        first.on(Event.ON_START, Event.ON_RESUME)
        second.on(Event.ON_STOP)
        assertEquals(listOf("first left", "first back"), seen)

        first.on(Event.ON_PAUSE, Event.ON_STOP)
        assertEquals(listOf("first left", "first back", "first left"), seen)
    }

    @Test
    fun aWindowClosedBesideAnotherDoesNotTakeTheAppAway() {
        val first = Window("first")
        val second = Window("second")
        first.opens()
        second.opens()
        second.on(Event.ON_PAUSE, Event.ON_STOP, Event.ON_DESTROY)
        assertEquals(emptyList(), seen)
        first.on(Event.ON_PAUSE, Event.ON_STOP)
        assertEquals(listOf("first left"), seen)
    }
}
